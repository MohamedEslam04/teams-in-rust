//! Editing a group chat from the participants popover and the header: remove a person, change or
//! remove the group photo, and read the roster back after a change. Every change shows at once
//! and goes back, with a banner, when Teams refuses it (optimistic UI with a rollback).
//!
//! The wire formats are the Teams web client's and none has been run against a shared chat
//! (UNVERIFIED, `docs/protocol.md`).

use super::*;
use crate::data::{Pixels, TileData, color_for};
use teams_proto::photo::check_photo;

/// The store key of a group chat's own picture: a small PNG, hex encoded (the key-value table
/// holds text).
fn photo_key(conv: &str) -> String {
    format!("group_photo:{conv}")
}

/// The last letters and digits of a chat id, for the log (never a name).
pub(super) fn short_id(id: &str) -> String {
    let id = id.split('@').next().unwrap_or_default();
    let chars: Vec<char> = id.chars().filter(char::is_ascii_alphanumeric).collect();
    let n = chars.len().min(6);
    format!("..{}", chars[chars.len() - n..].iter().collect::<String>())
}

pub(super) fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(super) fn hex_decode(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect()
}

/// The roster Teams answered, with the change we just made forced in: the answer right after a
/// write can still be the old one, and a read-back must not undo what Teams accepted. The flag is
/// whether the answer already agreed with the change.
pub(super) fn reconciled(
    server: Vec<String>,
    added: Option<&str>,
    removed: Option<&str>,
) -> (Vec<String>, bool) {
    let mut members = server;
    let mut agreed = true;
    if let Some(a) = added
        && !members.iter().any(|m| m == a)
    {
        members.push(a.to_string());
        agreed = false;
    }
    if let Some(r) = removed
        && members.iter().any(|m| m == r)
    {
        members.retain(|m| m != r);
        agreed = false;
    }
    (members, agreed)
}

impl Engine {
    /// Draws the participants list from what is known, without a request. The count on the
    /// header's button follows.
    pub(super) fn members_ui(self: &Arc<Self>, conv: &str) {
        let members = self.members_known(conv).unwrap_or_default();
        let found = self.people.lock().unwrap().add_results.clone();
        let data = members.iter().map(|m| self.member_data(m)).collect();
        let add = found.iter().map(|f| self.person_data(f)).collect();
        self.ui.members(data, add);
        self.push_group_header(conv);
    }

    /// A presence change of somebody in the open chat redraws the dots of the participants list.
    pub(in super::super) fn presence_in_members(self: &Arc<Self>, mri: &str) {
        let Some(conv) = self.current_chat() else {
            return;
        };
        if self
            .members_known(&conv)
            .is_some_and(|m| m.iter().any(|x| x == mri))
        {
            self.members_ui(&conv);
        }
    }

    /// Reads the roster and the name back after a change and shows what Teams has. `added` and
    /// `removed` are the change just made: see [`reconciled`]. The name is left alone.
    pub(in super::super) async fn read_back_roster(
        self: &Arc<Self>,
        conv: &str,
        added: Option<&str>,
        removed: Option<&str>,
    ) {
        let (server, _topic) = match self.client.thread_members(conv).await {
            Ok(r) => r,
            Err(e) => {
                tracing::debug!(%e, chat = %short_id(conv), "roster read-back failed");
                return;
            }
        };
        let (members, agreed) = reconciled(server, added, removed);
        tracing::info!(
            op = "roster read-back",
            chat = %short_id(conv),
            members = members.len(),
            agreed,
            "done"
        );
        if !members.is_empty() {
            self.people
                .lock()
                .unwrap()
                .members
                .insert(conv.to_string(), members.clone());
        }
        self.resolve_names(&members).await;
        let open = self.current_chat().as_deref() == Some(conv);
        self.mark(|d| {
            d.chats = true;
            d.header = true;
            // The names on the read receipts come from the profiles just read.
            d.messages |= open;
        });
        if open {
            self.members_ui(conv);
        }
    }

    /// Reads the chat's name back after a rename and logs whether Teams has it. The name on the
    /// screen is not changed by the answer: right after a write it can still be the old one.
    pub(super) async fn read_back_topic(self: &Arc<Self>, conv: &str, expected: &str) {
        match self.client.thread_members(conv).await {
            Ok((_, topic)) => tracing::info!(
                op = "rename read-back",
                chat = %short_id(conv),
                agreed = topic.as_deref() == Some(expected),
                "done"
            ),
            Err(e) => tracing::debug!(%e, chat = %short_id(conv), "name read-back failed"),
        }
    }

    /// "Remove" on a participant's row: the person goes from the list at once, and comes back
    /// with a banner when Teams refuses.
    pub(super) async fn remove_person(self: &Arc<Self>, mri: String) -> anyhow::Result<()> {
        let Some(conv) = self.current_chat() else {
            return Ok(());
        };
        if self.conv_kind(&conv) != Some(ConvKind::Group) || mri == self.me {
            return Ok(());
        }
        let name = self.name_of(&mri);
        let at = {
            let mut p = self.people.lock().unwrap();
            let Some(members) = p.members.get_mut(&conv) else {
                return Ok(());
            };
            let Some(at) = members.iter().position(|m| *m == mri) else {
                return Ok(());
            };
            members.remove(at);
            at
        };
        self.members_ui(&conv);
        match self.client.remove_member(&conv, &mri).await {
            Ok(()) => {
                tracing::info!(op = "remove member", chat = %short_id(&conv), "ok");
                self.ui.banner(format!("Removed {name}"));
                self.read_back_roster(&conv, None, Some(&mri)).await;
            }
            Err(e) => {
                tracing::warn!(op = "remove member", chat = %short_id(&conv), %e, "refused");
                {
                    let mut p = self.people.lock().unwrap();
                    let members = p.members.entry(conv.clone()).or_default();
                    if !members.contains(&mri) {
                        members.insert(at.min(members.len()), mri);
                    }
                }
                self.members_ui(&conv);
                self.ui.banner(format!("Couldn't remove {name}: {e}"));
            }
        }
        Ok(())
    }

    // ---- group photo -----------------------------------------------------------------------

    /// The group chat's own picture, when it has one (a decoded copy, read from the store once).
    pub(in super::super) fn group_photo_px(&self, conv: &str) -> Option<Pixels> {
        if let Some(known) = self.people.lock().unwrap().group_photos.get(conv) {
            return known.clone();
        }
        let px = self
            .store
            .lock()
            .unwrap()
            .get_kv(&photo_key(conv))
            .ok()
            .flatten()
            .and_then(|t| hex_decode(&t))
            .and_then(|b| decode_image(&b, AVATAR_PX, AVATAR_PX));
        self.people
            .lock()
            .unwrap()
            .group_photos
            .insert(conv.to_string(), px.clone());
        px
    }

    /// The chat list's tiles for a group chat that has its own picture: the picture alone fills
    /// the circle.
    pub(in super::super) fn group_photo_tiles(&self, conv: &str) -> Option<Vec<TileData>> {
        self.group_photo_px(conv).map(|photo| {
            vec![TileData {
                photo: Some(photo),
                initials: String::new(),
                color: color_for(conv),
                x: 0.0,
                y: 0.0,
                w: 1.0,
                h: 1.0,
            }]
        })
    }

    /// Shows `px` (kept as `png`) as the group's picture, or none.
    pub(super) fn keep_group_photo(&self, conv: &str, px: Option<Pixels>, png: Option<&[u8]>) {
        let text = png.map(hex_encode).unwrap_or_default();
        let _ = self.store.lock().unwrap().set_kv(&photo_key(conv), &text);
        self.people
            .lock()
            .unwrap()
            .group_photos
            .insert(conv.to_string(), px);
        self.ui.group_photo(self.group_photo_px(conv).is_some());
        self.mark(|d| {
            d.chats = true;
            d.header = true;
        });
    }

    /// The photo the store keeps, as bytes, for a rollback.
    fn kept_group_photo(&self, conv: &str) -> Option<Vec<u8>> {
        self.store
            .lock()
            .unwrap()
            .get_kv(&photo_key(conv))
            .ok()
            .flatten()
            .and_then(|t| hex_decode(&t))
    }

    /// "Change group photo": a picture from a file picker.
    pub(super) async fn group_photo(self: &Arc<Self>) -> anyhow::Result<()> {
        let Some(conv) = self.current_chat() else {
            return Ok(());
        };
        if self.conv_kind(&conv) != Some(ConvKind::Group) {
            return Ok(());
        }
        let Some(file) = rfd::AsyncFileDialog::new()
            .add_filter("Pictures", &["jpg", "jpeg", "png"])
            .pick_file()
            .await
        else {
            return Ok(());
        };
        let bytes = file.read().await;
        self.set_group_photo(&conv, bytes).await;
        Ok(())
    }

    /// Makes `bytes` the group's picture: shown at once, sent to Teams, taken back with a banner
    /// when Teams refuses. Teams' own picture is not read back (no read request is known).
    pub(super) async fn set_group_photo(self: &Arc<Self>, conv: &str, bytes: Vec<u8>) {
        let kind = match check_photo(&bytes) {
            Ok(kind) => kind,
            Err(why) => {
                self.ui.banner(why);
                return;
            }
        };
        let Some(small) = super::super::photo::thumbnail_png(&bytes) else {
            self.ui.banner("That picture could not be read.".into());
            return;
        };
        let px = decode_image(&small, AVATAR_PX, AVATAR_PX);
        let (before_px, before_png) = (self.group_photo_px(conv), self.kept_group_photo(conv));
        self.keep_group_photo(conv, px, Some(&small));
        let _upload = super::super::inflight::UploadGuard::start();
        match self.client.set_group_photo(conv, kind, bytes).await {
            Ok(()) => {
                tracing::info!(op = "group photo", chat = %short_id(conv), "set");
                self.ui.banner("Group photo changed".into());
            }
            Err(e) => {
                tracing::warn!(op = "group photo", chat = %short_id(conv), %e, "refused");
                self.keep_group_photo(conv, before_px, before_png.as_deref());
                self.ui
                    .banner(format!("Couldn't change the group photo: {e}"));
            }
        }
    }

    /// "Remove photo": the members' photos show again.
    pub(super) async fn remove_group_photo(self: &Arc<Self>) -> anyhow::Result<()> {
        let Some(conv) = self.current_chat() else {
            return Ok(());
        };
        if self.conv_kind(&conv) != Some(ConvKind::Group) {
            return Ok(());
        }
        let (before_px, before_png) = (self.group_photo_px(&conv), self.kept_group_photo(&conv));
        self.keep_group_photo(&conv, None, None);
        match self.client.remove_group_photo(&conv).await {
            Ok(()) => {
                tracing::info!(op = "group photo", chat = %short_id(&conv), "removed");
                self.ui.banner("Group photo removed".into());
            }
            Err(e) => {
                tracing::warn!(op = "group photo", chat = %short_id(&conv), %e, "removal refused");
                self.keep_group_photo(&conv, before_px, before_png.as_deref());
                self.ui
                    .banner(format!("Couldn't remove the group photo: {e}"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn hex_round_trips_bytes_and_refuses_odd_or_bad_text() {
        let bytes = vec![0u8, 1, 0x7f, 0x80, 0xff];
        assert_eq!(hex_encode(&bytes), "00017f80ff");
        assert_eq!(hex_decode("00017f80ff"), Some(bytes));
        assert_eq!(hex_decode(""), Some(vec![]));
        assert_eq!(hex_decode("abc"), None);
        assert_eq!(hex_decode("zz"), None);
    }

    #[test]
    fn a_read_back_that_lags_does_not_undo_the_change() {
        // The answer still lacks the person just added.
        let (members, agreed) = reconciled(m(&["a", "b"]), Some("c"), None);
        assert_eq!(members, m(&["a", "b", "c"]));
        assert!(!agreed);
        // The answer still has the person just removed.
        let (members, agreed) = reconciled(m(&["a", "b"]), None, Some("b"));
        assert_eq!(members, m(&["a"]));
        assert!(!agreed);
    }

    #[test]
    fn a_read_back_that_agrees_is_taken_as_it_is() {
        let (members, agreed) = reconciled(m(&["a", "b", "c"]), Some("c"), None);
        assert_eq!(members, m(&["a", "b", "c"]));
        assert!(agreed);
        // Somebody else's change shows up too.
        let (members, agreed) = reconciled(m(&["a", "d"]), None, Some("b"));
        assert_eq!(members, m(&["a", "d"]));
        assert!(agreed);
    }

    #[test]
    fn the_log_id_is_short_and_has_no_names() {
        assert_eq!(short_id("19:abcdefgh1234567890@thread.v2"), "..567890");
        assert_eq!(short_id("19:ab@thread.v2"), "..19ab");
    }
}
