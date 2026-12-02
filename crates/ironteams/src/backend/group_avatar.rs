//! A group chat's avatar, as Teams draws it for a group chat without a picture of its own: its
//! members' photos (or initials) in one circle. Teams picks the other members by display name,
//! alphabetically, and shows the first three: one fills the circle, two are its left and right
//! halves, three are the left half and the right quarters (top, then bottom). The UI draws the
//! tiles a thin gap apart (`GroupAvatar` in `ui/atoms/avatar.slint`).
//!
//! The photos are the people's list-size pictures from the avatar cache (`Engine::avatar_deferred`):
//! nothing new is decoded or fetched for a group, and a member whose photo changes shows the new
//! one with the next render, as their 1:1 row does. A member without a photo (or whose photo is
//! still loading) shows their initials on their colour.

use super::util::is_bot_mri;
use crate::data::{Pixels, TileData, color_for, initials};

/// The most members a group chat's avatar shows.
pub(super) const MOST: usize = 3;

/// A tile's place in the avatar: x, y, width and height, as fractions of the avatar's size.
pub(super) type Place = (f32, f32, f32, f32);

/// Where `n` tiles go: one fills the circle, two are its halves, three (or more: the first three
/// are shown) are the left half and the right quarters, top first.
pub(super) fn places(n: usize) -> &'static [Place] {
    match n {
        0 => &[],
        1 => &[(0.0, 0.0, 1.0, 1.0)],
        2 => &[(0.0, 0.0, 0.5, 1.0), (0.5, 0.0, 0.5, 1.0)],
        _ => &[
            (0.0, 0.0, 0.5, 1.0),
            (0.5, 0.0, 0.5, 0.5),
            (0.5, 0.5, 0.5, 0.5),
        ],
    }
}

/// The members a group chat's avatar shows, in Teams' order: the other people (not me, not
/// apps) whose names are known, by display name ignoring case, the first [`MOST`]. `named` is
/// (MRI, display name) of the members whose names are stored.
pub(super) fn pick<'a>(named: &'a [(String, String)], me: &str) -> Vec<&'a (String, String)> {
    let mut people: Vec<&(String, String)> = named
        .iter()
        .filter(|(mri, name)| mri != me && !is_bot_mri(mri) && !name.trim().is_empty())
        .collect();
    // The MRI breaks a tie, so two people of the same name keep their places between renders.
    people.sort_by_cached_key(|(mri, name)| (name.to_lowercase(), mri.clone()));
    people.dedup_by(|a, b| a.0 == b.0);
    people.truncate(MOST);
    people
}

/// The tiles of the `picked` members, placed (`places`), each with its photo when `photo` has
/// one. A tile of a split circle has room for one letter, as in Teams; a lone member keeps both
/// initials, as their own avatar does.
pub(super) fn tiles(
    picked: &[&(String, String)],
    mut photo: impl FnMut(&str) -> Option<Pixels>,
) -> Vec<TileData> {
    let split = picked.len() > 1;
    picked
        .iter()
        .zip(places(picked.len()))
        .map(|((mri, name), &(x, y, w, h))| {
            let ini = initials(name);
            TileData {
                photo: photo(mri.as_str()),
                initials: if split {
                    ini.chars().take(1).collect()
                } else {
                    ini
                },
                color: color_for(mri),
                x,
                y,
                w,
                h,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "8:orgid:me";

    fn named(people: &[(&str, &str)]) -> Vec<(String, String)> {
        people
            .iter()
            .map(|(m, n)| (m.to_string(), n.to_string()))
            .collect()
    }

    fn names(picked: &[&(String, String)]) -> Vec<String> {
        picked.iter().map(|(_, n)| n.clone()).collect()
    }

    #[test]
    fn members_are_picked_alphabetically_ignoring_case_without_me_or_apps() {
        let all = named(&[
            ("8:orgid:z", "Zeinab Fouad"),
            (ME, "Aaron Me"),
            ("8:orgid:b", "bassem Nabil"),
            ("28:app", "Ai Bot"),
            ("8:orgid:a2", "Abdullah Ali"),
            ("8:orgid:c", "Carla"),
            ("8:orgid:a1", "abdelrahman Saad"),
        ]);
        assert_eq!(
            names(&pick(&all, ME)),
            ["abdelrahman Saad", "Abdullah Ali", "bassem Nabil"],
            "Teams' order: by name, case ignored, the first three, never me or an app"
        );
    }

    #[test]
    fn one_two_or_three_others_are_picked_as_they_are() {
        let one = named(&[(ME, "Me"), ("8:orgid:s", "Sara")]);
        assert_eq!(names(&pick(&one, ME)), ["Sara"]);
        let two = named(&[(ME, "Me"), ("8:orgid:s", "Sara"), ("8:orgid:a", "Ahmed")]);
        assert_eq!(names(&pick(&two, ME)), ["Ahmed", "Sara"]);
        let three = named(&[
            ("8:orgid:s", "Sara"),
            ("8:orgid:o", "Omar"),
            ("8:orgid:a", "Ahmed"),
        ]);
        assert_eq!(names(&pick(&three, ME)), ["Ahmed", "Omar", "Sara"]);
    }

    #[test]
    fn nothing_is_picked_when_no_other_member_is_named() {
        assert!(pick(&[], ME).is_empty());
        let me_only = named(&[(ME, "Me"), ("8:orgid:x", "  ")]);
        assert!(pick(&me_only, ME).is_empty(), "a blank name is unknown");
    }

    #[test]
    fn a_repeated_member_takes_one_tile() {
        let all = named(&[("8:orgid:a", "Ann"), ("8:orgid:a", "Ann")]);
        assert_eq!(names(&pick(&all, ME)), ["Ann"]);
    }

    #[test]
    fn the_tiles_cover_the_circle_without_overlapping() {
        assert!(places(0).is_empty());
        assert_eq!(places(1), &[(0.0, 0.0, 1.0, 1.0)]);
        // Two: left and right halves.
        assert_eq!(places(2), &[(0.0, 0.0, 0.5, 1.0), (0.5, 0.0, 0.5, 1.0)]);
        // Three: the left half, then the right quarters, top first.
        assert_eq!(
            places(3),
            &[
                (0.0, 0.0, 0.5, 1.0),
                (0.5, 0.0, 0.5, 0.5),
                (0.5, 0.5, 0.5, 0.5)
            ]
        );
        assert_eq!(places(7), places(3), "more members still show three");
        for n in 1..=3 {
            let area: f32 = places(n).iter().map(|(_, _, w, h)| w * h).sum();
            assert!(
                (area - 1.0).abs() < f32::EPSILON,
                "{n} tiles fill the square"
            );
            for (x, y, w, h) in places(n) {
                assert!(*x >= 0.0 && *y >= 0.0 && x + w <= 1.0 && y + h <= 1.0);
            }
        }
    }

    #[test]
    fn a_tile_shows_the_photo_or_the_initials() {
        let all = named(&[
            ("8:orgid:a", "Abdullah Ali"),
            ("8:orgid:m", "Mona Adel"),
            ("8:orgid:o", "Omar Khaled"),
        ]);
        let picked = pick(&all, ME);
        let photo = Pixels::new(4, 4);
        let t = tiles(&picked, |m| (m == "8:orgid:m").then(|| photo.clone()));
        assert_eq!(t.len(), 3);
        assert!(t[0].photo.is_none() && t[2].photo.is_none());
        assert!(t[1].photo.is_some(), "Mona's photo, in her tile");
        // Split tiles have room for one letter.
        assert_eq!(t[0].initials, "A");
        assert_eq!(t[2].initials, "O");
        assert_eq!(t[0].color, color_for("8:orgid:a"));
        let placed: Vec<Place> = t.iter().map(|t| (t.x, t.y, t.w, t.h)).collect();
        assert_eq!(placed, places(3));

        // A lone other member fills the circle with both initials, as their own avatar does.
        let one = named(&[("8:orgid:a", "Abdullah Ali")]);
        let t = tiles(&pick(&one, ME), |_| None);
        assert_eq!(t[0].initials, "AA");
        assert_eq!((t[0].x, t[0].y, t[0].w, t[0].h), (0.0, 0.0, 1.0, 1.0));
    }

    #[test]
    fn a_changed_photo_changes_the_rows_fingerprint() {
        use crate::ui::row_fingerprint::of_chat;
        let all = named(&[("8:orgid:a", "Ann"), ("8:orgid:b", "Bo")]);
        let picked = pick(&all, ME);
        let (old, new) = (Pixels::new(4, 4), Pixels::new(4, 4));
        let row = |photo: &Pixels| crate::data::ChatData {
            id: "19:g@thread.v2".into(),
            kind: "group",
            group: true,
            tiles: tiles(&picked, |m| (m == "8:orgid:a").then(|| photo.clone())),
            ..Default::default()
        };
        let none = crate::data::ChatData {
            tiles: tiles(&picked, |_| None),
            ..row(&old)
        };
        assert_eq!(
            of_chat(&row(&old)),
            of_chat(&row(&old)),
            "same photo, same row"
        );
        assert_ne!(
            of_chat(&row(&old)),
            of_chat(&row(&new)),
            "a new photo redraws"
        );
        assert_ne!(
            of_chat(&none),
            of_chat(&row(&old)),
            "a photo arriving redraws"
        );
        let other = named(&[("8:orgid:a", "Ann"), ("8:orgid:c", "Cy")]);
        let moved = crate::data::ChatData {
            tiles: tiles(&pick(&other, ME), |_| None),
            ..row(&old)
        };
        assert_ne!(of_chat(&none), of_chat(&moved), "other members redraw");
    }
}
