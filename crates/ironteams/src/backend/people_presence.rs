//! People's presence for the dots on their avatars (chat plan 6.4).
//!
//! The chat list, the message list (each author's photo), the chat header and the people lists
//! ask for the people they draw ([`want`]). Someone asked for the first time is looked up soon
//! after (one batch for everyone new, so opening a chat costs one request); everyone is looked up
//! again in batches (every minute, every five once subscribed), and the presence pushes from
//! trouter apply at once. The service pushes only to people it was asked to ([`subscription_plan`]):
//! everyone wanted is subscribed on each trouter connection. A change redraws the chat list, the
//! messages and the header. Our own availability goes to the photo at the top right.

use super::Engine;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default)]
struct Cache {
    known: HashMap<String, String>,
    /// What each person is doing (`InACall`, …), as last seen; a missing entry means nothing.
    activities: HashMap<String, String>,
    /// The people who are out of office, as last seen, with the message they left (`""` for
    /// none).
    oof: HashMap<String, String>,
    wanted: HashSet<String>,
    /// Wanted since the last lookup: looked up without waiting for the next round.
    fresh: HashSet<String>,
    /// Our own MRI (`""` before the lookup loop starts), for [`refresh_mine`].
    mine: String,
    /// When each wanted person was last asked for (a counter value), to keep the most recent
    /// ones when more are wanted than the subscription holds.
    recent: HashMap<String, u64>,
    clock: u64,
    /// Who the service pushes for on the current trouter connection.
    subscribed: HashSet<String>,
    /// A subscribe went through on the current trouter connection (the next one adds only).
    synced: bool,
    /// Counts trouter connections: a subscribe that finishes after a new one began is stale.
    connection: u64,
}

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);
/// Wakes the lookup loop when someone new is wanted.
static WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();
/// Wakes the subscription loop: someone new is wanted, or trouter connected.
static SUBSCRIBE_WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();
/// The service pushes for everyone wanted: the full round can be rare.
static PUSHING: AtomicBool = AtomicBool::new(false);
/// A failed subscribe is logged at WARN once, until one goes through.
static SUBSCRIBE_WARNED: AtomicBool = AtomicBool::new(false);
/// Presence pushes applied since the last summary line.
static PUSHES: AtomicU64 = AtomicU64::new(0);
/// Everyone wanted is looked up again this often until the service pushes for them.
const REFRESH: Duration = Duration::from_secs(60);
/// The same once subscribed: the safety net for a push that never came.
const REFRESH_PUSHED: Duration = Duration::from_secs(300);
/// The most people a subscription holds (Teams web subscribes a few hundred).
const SUBSCRIBE_CAP: usize = 600;
/// How often the number of pushes is logged.
const SUMMARY_EVERY: Duration = Duration::from_secs(600);
/// After a wake, how long the loop waits for the rest of the people a screen asks for.
const GATHER: Duration = Duration::from_millis(300);

/// How often everyone is looked up again.
fn refresh() -> Duration {
    if PUSHING.load(Ordering::Relaxed) {
        REFRESH_PUSHED
    } else {
        REFRESH
    }
}

fn with<T>(f: impl FnOnce(&mut Cache) -> T) -> T {
    let mut g = CACHE.lock().unwrap();
    f(g.get_or_insert_with(Cache::default))
}

/// The person's availability as last seen (`""` when unknown), and asks for it from now on.
pub fn want(mri: &str) -> String {
    let (known, new) = with(|c| {
        c.clock += 1;
        let now = c.clock;
        match c.recent.get_mut(mri) {
            Some(at) => *at = now,
            None => {
                c.recent.insert(mri.to_string(), now);
            }
        }
        let new = c.wanted.insert(mri.to_string());
        if new {
            c.fresh.insert(mri.to_string());
        }
        (c.known.get(mri).cloned().unwrap_or_default(), new)
    });
    if new {
        WAKE.notify_one();
        SUBSCRIBE_WAKE.notify_one();
    }
    known
}

/// Asks for our own presence to be looked up again now, without waiting for the next round (or
/// for a push): a call starting or ending changes it on the service, and the status shown at the
/// top right must follow within moments.
pub fn refresh_mine() {
    let asked = with(|c| {
        let mine = c.mine.clone();
        if mine.is_empty() {
            return false;
        }
        c.wanted.insert(mine.clone());
        c.fresh.insert(mine);
        true
    });
    if asked {
        WAKE.notify_one();
    }
}

/// The person's availability as last seen, without asking for it.
pub fn known(mri: &str) -> String {
    with(|c| c.known.get(mri).cloned().unwrap_or_default())
}

/// The person's activity as last seen (`""` when unknown or none).
pub fn known_activity(mri: &str) -> String {
    with(|c| c.activities.get(mri).cloned().unwrap_or_default())
}

/// Whether the person is out of office as last seen: `Some` with the message they left (`""` when
/// there is none), `None` when they are not or it is unknown.
pub fn oof_of(mri: &str) -> Option<String> {
    with(|c| c.oof.get(mri).cloned())
}

/// Records whether the person is out of office (see [`oof_of`]); true when that changed.
pub fn record_oof(mri: &str, oof: Option<String>) -> bool {
    with(|c| match oof {
        Some(message) => c.oof.insert(mri.to_string(), message.clone()) != Some(message),
        None => c.oof.remove(mri).is_some(),
    })
}

/// Records an availability and activity; true when either changed. A push that carries no
/// activity keeps the one known while the availability is the same (the push may just not say).
#[cfg(test)]
pub fn set(mri: &str, availability: &str, activity: &str) -> bool {
    record(mri, availability, activity).0
}

/// [`set`] with the availability known before as well (`None` the first time the person is
/// seen).
pub fn record(mri: &str, availability: &str, activity: &str) -> (bool, Option<String>) {
    with(|c| {
        let old = c.known.insert(mri.to_string(), availability.to_string());
        let same_availability = old.as_deref() == Some(availability);
        let old_activity = c.activities.get(mri).cloned().unwrap_or_default();
        let activity = if activity.is_empty() && same_availability {
            old_activity.as_str()
        } else {
            activity
        };
        let changed = !same_availability || old_activity != activity;
        let activity = activity.to_string();
        if activity.is_empty() {
            c.activities.remove(mri);
        } else {
            c.activities.insert(mri.to_string(), activity);
        }
        (changed, old)
    })
}

/// An availability in words, as Teams shows it (`""` for unknown values).
pub fn label(availability: &str) -> &'static str {
    match availability.strip_suffix("Idle").unwrap_or(availability) {
        "Available" => "Available",
        "Busy" => "Busy",
        "DoNotDisturb" => "Do not disturb",
        "BeRightBack" => "Be right back",
        "Away" => "Away",
        "Offline" => "Offline",
        _ => "",
    }
}

/// A person's status in words as Teams shows it: their activity when it has a label ("In a
/// call"), else their availability ("" for an unknown one). The dot's colour stays the
/// availability's.
pub fn status_label(availability: &str, activity: &str) -> &'static str {
    match activity {
        "InACall" | "InAConferenceCall" => return "In a call",
        "InAMeeting" => return "In a meeting",
        "Presenting" => return "Presenting",
        "OutOfOffice" => return "Out of office",
        "OffWork" => return "Off work",
        _ => {}
    }
    match availability.strip_suffix("Idle").unwrap_or(availability) {
        // Away with the activity Away is "Appear away", which the person set; an idle one
        // (activity Inactive) is plain Away.
        "Away" if activity == "Away" => "Appear away",
        a => label(a),
    }
}

/// The activity the service reports for a status the user forced, for what is shown before the
/// next read.
pub fn forced_activity(availability: &str) -> &'static str {
    match availability {
        "Away" => "Away",
        "Offline" => "OffWork",
        _ => "",
    }
}

/// A work location pin in words.
pub fn work_location_label(pin: Option<&str>) -> &'static str {
    let Some(pin) = pin else { return "" };
    match ::calendar::WorkLocation::from_value(&serde_json::json!(pin)) {
        ::calendar::WorkLocation::Office => "In the office today",
        ::calendar::WorkLocation::Remote => "Working remotely today",
        ::calendar::WorkLocation::Unset => "",
    }
}

/// What one subscribe request does.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Plan {
    /// Drops every earlier subscription of this endpoint first.
    purge: bool,
    add: Vec<String>,
}

/// Whom to subscribe next. `wanted` holds each person with when they were last wanted (higher is
/// later). Only the `cap` most recent are subscribed. A connection that has not subscribed yet
/// (the first, or after a reconnect: the service keeps nothing for a new trouter address) purges
/// and takes everyone; so does a subscription that would outgrow the cap, which drops the least
/// recently wanted. Otherwise only the people not subscribed yet are added.
fn subscription_plan(
    mut wanted: Vec<(String, u64)>,
    subscribed: &HashSet<String>,
    synced: bool,
    cap: usize,
) -> Plan {
    wanted.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    wanted.truncate(cap);
    let all: Vec<String> = wanted.into_iter().map(|(m, _)| m).collect();
    let missing: Vec<String> = all
        .iter()
        .filter(|m| !subscribed.contains(*m))
        .cloned()
        .collect();
    if !synced || subscribed.len() + missing.len() > cap {
        Plan {
            purge: true,
            add: all,
        }
    } else {
        Plan {
            purge: false,
            add: missing,
        }
    }
}

/// The trouter connection is up (a new address): the next subscribe starts from scratch, and
/// everyone is looked up once, since the pushes of the time between were lost.
pub fn trouter_up() {
    PUSHING.store(false, Ordering::Relaxed);
    with(|c| {
        c.connection += 1;
        c.subscribed.clear();
        c.synced = false;
        let wanted = c.wanted.clone();
        c.fresh.extend(wanted);
    });
    SUBSCRIBE_WAKE.notify_one();
    WAKE.notify_one();
}

/// The trouter connection is down: nothing is pushed until it is back and subscribed again.
pub fn trouter_down() {
    PUSHING.store(false, Ordering::Relaxed);
}

/// What woke the lookup loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Round {
    /// Someone new is wanted.
    Fresh,
    /// A minute of the window being in sight (or the window being shown).
    All,
    /// A minute of the window being out of sight.
    Hidden,
}

/// Whom a round looks up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Who {
    Nobody,
    /// The people wanted since the last lookup.
    New,
    Everyone,
    /// Only the people on the "Notify when available" list and us: while the window is out of
    /// sight the lists on screen need no dots, but a watched person turning Available still has to
    /// be seen.
    Watched,
    /// Only us: the dot on our own photo follows the service (Away after we stepped away) whether
    /// the window is in sight or not.
    Mine,
}

fn who(round: Round, window_visible: bool) -> Who {
    match (round, window_visible) {
        (Round::Hidden, false) => Who::Watched,
        // Shown again meanwhile: the round on show takes everyone.
        (Round::Hidden, true) => Who::Nobody,
        // The people wanted meanwhile stay wanted: the round on show takes them. Our own status
        // is one id, so it is read even out of sight (a refresh asked for after reporting our
        // activity would otherwise wait for the window to be shown).
        (_, false) => Who::Mine,
        (Round::All, true) => Who::Everyone,
        (Round::Fresh, true) => Who::New,
    }
}

/// Who to look up: everyone wanted on a full round, else only the people wanted since the last.
fn take(all: bool) -> Vec<String> {
    with(|c| {
        let fresh = std::mem::take(&mut c.fresh);
        if all {
            c.wanted.iter().cloned().collect()
        } else {
            fresh.into_iter().collect()
        }
    })
}

impl Engine {
    /// Looks up the wanted people's presence: the new ones soon after they are wanted, everyone
    /// once a minute while the window is in sight (live only).
    pub(super) fn start_people_presence(self: &Arc<Self>) {
        let e = self.clone();
        with(|c| c.mine = e.me.clone());
        want(&e.me);
        // The people to notify when available are looked up like the ones on screen.
        for mri in e.watched_people() {
            want(&mri);
        }
        tokio::spawn(e.clone().subscription_loop());
        tokio::spawn(async move {
            loop {
                let round = tokio::select! {
                    _ = WAKE.notified() => {
                        tokio::time::sleep(GATHER).await;
                        Round::Fresh
                    }
                    // Out of sight the round waits for the window to be shown, then runs at once.
                    _ = e.visible_tick(refresh()) => Round::All,
                    _ = e.hidden_tick(refresh()) => Round::Hidden,
                };
                // A subscribe that failed is tried again with each round.
                if !PUSHING.load(Ordering::Relaxed) {
                    SUBSCRIBE_WAKE.notify_one();
                }
                let people = match who(round, e.is_visible()) {
                    Who::Nobody => continue,
                    Who::New => take(false),
                    Who::Everyone => take(true),
                    Who::Watched => {
                        let mut people = e.watched_people();
                        if !people.contains(&e.me) {
                            people.push(e.me.clone());
                        }
                        people
                    }
                    Who::Mine => vec![e.me.clone()],
                };
                if people.is_empty() {
                    continue;
                }
                match e.client.get_presence(&people).await {
                    Ok(found) => {
                        for p in found {
                            e.apply_presence(&p.mri, &p.availability, &p.activity);
                            e.apply_oof(&p.mri, p.ooo.then(|| p.ooo_note.unwrap_or_default()));
                        }
                    }
                    Err(err) => tracing::debug!(%err, "people presence not read"),
                }
                // Also after the profile menu showed an older read of our own status.
                let mine = known(&e.me);
                if !mine.is_empty() {
                    e.ui.me_presence(mine, known_activity(&e.me));
                }
            }
        });
    }

    /// Asks the service to push the wanted people's presence to the open trouter connection,
    /// whoever is newly wanted and everyone after a reconnect (see [`subscription_plan`]). Pushes
    /// are applied whether the window is in sight or not; the render loop holds the redraw.
    async fn subscription_loop(self: Arc<Self>) {
        let mut summary = tokio::time::interval(SUMMARY_EVERY);
        summary.tick().await;
        loop {
            tokio::select! {
                _ = SUBSCRIBE_WAKE.notified() => {
                    // The rest of the people a screen asks for come with it.
                    tokio::time::sleep(GATHER).await;
                }
                _ = summary.tick() => {
                    let n = PUSHES.swap(0, Ordering::Relaxed);
                    let subscribed = with(|c| c.subscribed.len());
                    tracing::info!("presence pushes n={n} subscribed={subscribed}");
                    continue;
                }
            }
            // Nothing is pushed while disconnected; `trouter_up` wakes this loop again.
            if !self.connected.load(Ordering::Relaxed) {
                continue;
            }
            let Some(surl) = teams_proto::trouter::current_surl() else {
                continue;
            };
            let (connection, plan) = with(|c| {
                let wanted = c.recent.iter().map(|(m, t)| (m.clone(), *t)).collect();
                (
                    c.connection,
                    subscription_plan(wanted, &c.subscribed, c.synced, SUBSCRIBE_CAP),
                )
            });
            if plan.add.is_empty() {
                continue;
            }
            match self
                .client
                .subscribe_presence(&surl, &plan.add, plan.purge)
                .await
            {
                Ok(()) => {
                    let applied = with(|c| {
                        // A new connection began meanwhile: its own subscribe follows.
                        if c.connection != connection {
                            return false;
                        }
                        if plan.purge {
                            c.subscribed.clear();
                        }
                        c.subscribed.extend(plan.add.iter().cloned());
                        c.synced = true;
                        // One lookup of them after subscribing: the pushes carry changes only,
                        // and any made before the subscription went through were missed.
                        c.fresh.extend(plan.add.iter().cloned());
                        true
                    });
                    tracing::info!(
                        count = plan.add.len(),
                        purge = plan.purge,
                        status = "ok",
                        "presence: subscribed"
                    );
                    if applied {
                        SUBSCRIBE_WARNED.store(false, Ordering::Relaxed);
                        PUSHING.store(true, Ordering::Relaxed);
                        WAKE.notify_one();
                    }
                }
                Err(err) => {
                    PUSHING.store(false, Ordering::Relaxed);
                    if SUBSCRIBE_WARNED.swap(true, Ordering::Relaxed) {
                        tracing::debug!(%err, "presence: subscribe failed again");
                    } else {
                        tracing::warn!(
                            %err,
                            count = plan.add.len(),
                            purge = plan.purge,
                            "presence: subscribe failed, looking up every minute instead"
                        );
                    }
                }
            }
        }
    }

    /// A presence push from trouter.
    pub(super) fn on_presence(self: &Arc<Self>, mri: &str, availability: &str, activity: &str) {
        PUSHES.fetch_add(1, Ordering::Relaxed);
        self.apply_presence(mri, availability, activity);
    }

    /// Records whether the person is out of office; a change redraws the header, whose notice
    /// shows it (`HeaderData::oof`).
    pub(super) fn apply_oof(self: &Arc<Self>, mri: &str, oof: Option<String>) {
        if record_oof(mri, oof) {
            self.mark(|d| d.header = true);
        }
    }

    /// Records an availability and activity; a change redraws the dots that show it.
    pub(super) fn apply_presence(self: &Arc<Self>, mri: &str, availability: &str, activity: &str) {
        let (changed, previous) = record(mri, availability, activity);
        if !changed {
            return;
        }
        if mri == self.me {
            tracing::info!(
                availability,
                activity,
                "presence: mine as the service shows it"
            );
            self.ui
                .me_presence(availability.to_string(), known_activity(mri));
            if !super::away_reads::holds_reads(availability) {
                self.send_held_reads();
            }
            self.mcp_reset_seen(previous.as_deref());
        }
        self.mark(|d| {
            d.chats = true;
            d.messages = true;
            d.header = true;
        });
        // The dots of the participants list.
        self.presence_in_members(mri);
        self.availability_changed(mri, previous.as_deref(), availability);
    }
}

#[cfg(test)]
impl Engine {
    /// Records an availability as if it had been read (no network in tests).
    pub(crate) fn test_set_presence(self: &Arc<Self>, mri: &str, availability: &str) {
        self.apply_presence(mri, availability, "");
    }

    /// Records an out-of-office state as if it had been read (no network in tests).
    pub(crate) fn test_set_oof(self: &Arc<Self>, mri: &str, oof: Option<String>) {
        self.apply_oof(mri, oof);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn availability_and_location_in_words() {
        assert_eq!(label("DoNotDisturb"), "Do not disturb");
        assert_eq!(label("BusyIdle"), "Busy");
        assert_eq!(label("PresenceUnknown"), "");
        assert_eq!(work_location_label(Some("office")), "In the office today");
        assert_eq!(work_location_label(Some("2")), "Working remotely today");
        assert_eq!(work_location_label(None), "");
    }

    #[test]
    fn wanted_people_are_remembered_and_changes_reported() {
        assert_eq!(want("8:orgid:pp-test-a"), "");
        assert!(with(|c| c.wanted.contains("8:orgid:pp-test-a")));
        assert!(set("8:orgid:pp-test-a", "Busy", ""));
        assert!(!set("8:orgid:pp-test-a", "Busy", ""));
        assert_eq!(want("8:orgid:pp-test-a"), "Busy");
        assert!(set("8:orgid:pp-test-a", "Available", ""));
    }

    #[test]
    fn our_own_presence_can_be_looked_up_again_at_once() {
        let me = "8:orgid:pp-test-me";
        with(|c| c.mine = me.to_string());
        // Wanted for a while and already looked up: nothing is waiting for a lookup of it. (Not
        // `take`: other tests share the cache and their people would be drained.)
        want(me);
        with(|c| c.fresh.remove(me));
        // A call ended: the next lookup (not only the full round a minute later) includes us.
        refresh_mine();
        assert!(with(|c| c.fresh.contains(me)));
        with(|c| c.mine.clear());
    }

    #[test]
    fn a_call_shows_as_in_a_call_and_ending_it_goes_back_to_the_availability() {
        let m = "8:orgid:pp-test-call";
        assert!(set(m, "Busy", "InACall"));
        assert_eq!(known_activity(m), "InACall");
        assert_eq!(status_label("Busy", &known_activity(m)), "In a call");
        // A push without an activity, same availability: nothing known is lost.
        assert!(!set(m, "Busy", ""));
        assert_eq!(known_activity(m), "InACall");
        // The availability changing without an activity clears it.
        assert!(set(m, "Available", ""));
        assert_eq!(known_activity(m), "");
        assert_eq!(status_label("Available", &known_activity(m)), "Available");
        // Only the activity changing is a change too.
        assert!(set(m, "Busy", "InAMeeting"));
        assert!(set(m, "Busy", "Presenting"));
    }

    #[test]
    fn the_status_in_words_prefers_the_activity() {
        for (availability, activity, words) in [
            ("Busy", "InACall", "In a call"),
            ("Busy", "InAConferenceCall", "In a call"),
            ("Busy", "InAMeeting", "In a meeting"),
            ("DoNotDisturb", "Presenting", "Presenting"),
            ("Busy", "OutOfOffice", "Out of office"),
            ("Offline", "OffWork", "Off work"),
            ("DoNotDisturb", "DoNotDisturb", "Do not disturb"),
            ("BeRightBack", "BeRightBack", "Be right back"),
            // Set by the person, and what an idle computer reports.
            ("Away", "Away", "Appear away"),
            ("Away", "Inactive", "Away"),
            ("Away", "", "Away"),
            // No activity, or one without a label: the availability's words.
            ("Available", "", "Available"),
            ("Available", "Available", "Available"),
            ("BusyIdle", "Busy", "Busy"),
            ("Busy", "", "Busy"),
            ("Offline", "", "Offline"),
            ("PresenceUnknown", "PresenceUnknown", ""),
            ("", "", ""),
        ] {
            assert_eq!(
                status_label(availability, activity),
                words,
                "{availability} / {activity}"
            );
        }
        assert_eq!(forced_activity("Away"), "Away");
        assert_eq!(forced_activity("Offline"), "OffWork");
        assert_eq!(forced_activity("Busy"), "");
    }

    #[test]
    fn an_out_of_office_person_is_remembered_with_their_message_and_changes_reported() {
        let m = "8:orgid:pp-test-oof";
        assert_eq!(oof_of(m), None);
        assert!(
            record_oof(m, Some(String::new())),
            "out of office, no message"
        );
        assert!(!record_oof(m, Some(String::new())));
        assert_eq!(oof_of(m), Some(String::new()));
        assert!(record_oof(m, Some("Back Monday".into())));
        assert_eq!(oof_of(m).as_deref(), Some("Back Monday"));
        assert!(record_oof(m, None), "back in the office");
        assert!(!record_oof(m, None));
        assert_eq!(oof_of(m), None);
    }

    #[test]
    fn the_first_sight_has_no_previous_availability_and_a_change_has() {
        let m = "8:orgid:pp-test-record";
        assert_eq!(record(m, "Busy", ""), (true, None));
        assert_eq!(record(m, "Busy", ""), (false, Some("Busy".to_string())));
        assert_eq!(record(m, "Available", ""), (true, Some("Busy".to_string())));
    }

    #[test]
    fn out_of_sight_only_the_watched_people_and_we_are_looked_up() {
        // In sight: the rounds are as they were.
        assert_eq!(who(Round::Fresh, true), Who::New);
        assert_eq!(who(Round::All, true), Who::Everyone);
        // Out of sight: the dots on screen can wait, a person to notify cannot, and neither can
        // our own status (the dot on our photo while we are away, and a refresh asked for after
        // reporting our activity).
        assert_eq!(who(Round::Hidden, false), Who::Watched);
        assert_eq!(who(Round::Fresh, false), Who::Mine);
        assert_eq!(who(Round::All, false), Who::Mine);
        // The window came back while the hidden minute ended.
        assert_eq!(who(Round::Hidden, true), Who::Nobody);
    }

    fn people(ids: &[(&str, u64)]) -> Vec<(String, u64)> {
        ids.iter().map(|(m, t)| (m.to_string(), *t)).collect()
    }

    fn set_of(ids: &[&str]) -> HashSet<String> {
        ids.iter().map(|m| m.to_string()).collect()
    }

    #[test]
    fn the_first_subscribe_on_a_connection_purges_and_takes_everyone() {
        let plan = subscription_plan(people(&[("a", 1), ("b", 2)]), &set_of(&[]), false, 600);
        assert!(plan.purge);
        assert_eq!(plan.add, ["b", "a"], "the most recently wanted first");
    }

    #[test]
    fn after_a_reconnect_everyone_is_subscribed_again_even_if_they_were_before() {
        // `trouter_up` empties the subscribed set and clears `synced`.
        let plan = subscription_plan(people(&[("a", 1), ("b", 2)]), &set_of(&[]), false, 600);
        assert!(plan.purge);
        assert_eq!(plan.add.len(), 2);
        // Even a stale set does not matter while not synced.
        let plan = subscription_plan(people(&[("a", 1)]), &set_of(&["a"]), false, 600);
        assert!(plan.purge);
        assert_eq!(plan.add, ["a"]);
    }

    #[test]
    fn once_synced_only_the_newly_wanted_are_added_without_a_purge() {
        let plan = subscription_plan(
            people(&[("a", 1), ("b", 2), ("c", 3)]),
            &set_of(&["a", "b"]),
            true,
            600,
        );
        assert_eq!(
            plan,
            Plan {
                purge: false,
                add: vec!["c".into()]
            }
        );
        // Nobody new: nothing to send.
        let plan = subscription_plan(people(&[("a", 1)]), &set_of(&["a"]), true, 600);
        assert!(!plan.purge);
        assert!(plan.add.is_empty());
    }

    #[test]
    fn past_the_cap_the_least_recently_wanted_are_dropped_by_a_purge() {
        // Cap 3, three subscribed (a, b, c), d and e wanted since: purge, keep the 3 latest.
        let plan = subscription_plan(
            people(&[("a", 1), ("b", 2), ("c", 3), ("d", 4), ("e", 5)]),
            &set_of(&["a", "b", "c"]),
            true,
            3,
        );
        assert!(plan.purge);
        assert_eq!(plan.add, ["e", "d", "c"]);
        // Within the cap nothing is purged.
        let plan = subscription_plan(
            people(&[("a", 1), ("b", 2), ("c", 3)]),
            &set_of(&["a", "b"]),
            true,
            3,
        );
        assert!(!plan.purge);
        assert_eq!(plan.add, ["c"]);
    }

    #[test]
    fn the_full_round_is_rare_only_while_the_service_pushes() {
        PUSHING.store(false, Ordering::Relaxed);
        assert_eq!(refresh(), Duration::from_secs(60));
        PUSHING.store(true, Ordering::Relaxed);
        assert_eq!(refresh(), Duration::from_secs(300));
        trouter_down();
        assert_eq!(refresh(), Duration::from_secs(60));
    }

    #[test]
    fn people_wanted_for_the_first_time_are_looked_up_in_one_batch() {
        want("8:orgid:pp-test-fresh-1");
        want("8:orgid:pp-test-fresh-2");
        want("8:orgid:pp-test-fresh-1");
        // Other tests share the cache: only this test's people count.
        let mine = |v: Vec<String>| {
            let mut v: Vec<String> = v
                .into_iter()
                .filter(|m| m.starts_with("8:orgid:pp-test-fresh"))
                .collect();
            v.sort();
            v
        };
        assert_eq!(
            mine(take(false)),
            ["8:orgid:pp-test-fresh-1", "8:orgid:pp-test-fresh-2"]
        );
        assert!(mine(take(false)).is_empty(), "asked once");
        assert_eq!(mine(take(true)).len(), 2, "but kept for the rounds");
    }
}
