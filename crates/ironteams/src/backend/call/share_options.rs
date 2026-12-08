//! What the Share picker chose, as the call window's `share` command says it.

/// Which screen or window the desktop's picker offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShareSource {
    /// Screens and windows: the desktop's own dialog lets the user choose.
    #[default]
    Any,
    Screen,
    Window,
    /// One screen of the list the app shows itself (Windows), by its id.
    ThisScreen(u64),
    /// One window of the list the app shows itself (Windows), by its id.
    ThisWindow(u64),
}

/// What to share and how.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ShareOptions {
    pub source: ShareSource,
    /// "Optimize for motion and video": more frames a second at a smaller size, softer text.
    pub motion: bool,
}

impl ShareOptions {
    /// Reads the `share` command's argument: `screen`, `window`, `any`, `screen:<id>` or
    /// `window:<id>` (a row of the app's own list), and `motion`, in any order. Empty is the
    /// default (any source, sharp). `None` for a word it does not know.
    pub fn parse(arg: &str) -> Option<ShareOptions> {
        let mut options = ShareOptions::default();
        for word in arg.split_whitespace() {
            match word {
                "any" => options.source = ShareSource::Any,
                "screen" => options.source = ShareSource::Screen,
                "window" => options.source = ShareSource::Window,
                "motion" => options.motion = true,
                _ => {
                    let (kind, id) = word.split_once(':')?;
                    let id = id.parse().ok()?;
                    options.source = match kind {
                        "screen" => ShareSource::ThisScreen(id),
                        "window" => ShareSource::ThisWindow(id),
                        _ => return None,
                    };
                }
            }
        }
        Some(options)
    }

    /// The options as `parse` reads them, for a log or a test script.
    pub fn words(self) -> String {
        let source = match self.source {
            ShareSource::Any => "any".to_owned(),
            ShareSource::Screen => "screen".to_owned(),
            ShareSource::Window => "window".to_owned(),
            ShareSource::ThisScreen(id) => format!("screen:{id}"),
            ShareSource::ThisWindow(id) => format!("window:{id}"),
        };
        if self.motion {
            format!("{source} motion")
        } else {
            source
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_share_command_names_a_source_and_whether_motion_matters() {
        assert_eq!(ShareOptions::parse(""), Some(ShareOptions::default()));
        assert_eq!(ShareOptions::default().source, ShareSource::Any);
        assert!(!ShareOptions::default().motion);
        assert_eq!(
            ShareOptions::parse("screen"),
            Some(ShareOptions {
                source: ShareSource::Screen,
                motion: false
            })
        );
        assert_eq!(
            ShareOptions::parse("motion window"),
            Some(ShareOptions {
                source: ShareSource::Window,
                motion: true
            })
        );
        assert_eq!(
            ShareOptions::parse("any  motion").map(|o| o.motion),
            Some(true)
        );
        assert_eq!(ShareOptions::parse("fullscreen"), None);
    }

    #[test]
    fn a_row_of_the_app_s_own_list_is_named_by_its_id() {
        assert_eq!(
            ShareOptions::parse("window:131330 motion"),
            Some(ShareOptions {
                source: ShareSource::ThisWindow(131_330),
                motion: true
            })
        );
        assert_eq!(
            ShareOptions::parse("screen:65537").map(|o| o.source),
            Some(ShareSource::ThisScreen(65_537))
        );
        for bad in ["screen:", "window:x", "tab:3", "screen:-1", ":5"] {
            assert_eq!(ShareOptions::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_words_read_back_the_same() {
        for arg in [
            "any",
            "screen",
            "window",
            "any motion",
            "screen motion",
            "window motion",
            "screen:65537",
            "window:131330 motion",
        ] {
            assert_eq!(ShareOptions::parse(arg).unwrap().words(), arg);
        }
    }
}
