//! What the Share picker chose, as the call window's `share` command says it.

/// Which screen or window the desktop's picker offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShareSource {
    /// Screens and windows: the desktop's own dialog lets the user choose.
    #[default]
    Any,
    Screen,
    Window,
}

/// What to share and how.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ShareOptions {
    pub source: ShareSource,
    /// "Optimize for motion and video": more frames a second at a smaller size, softer text.
    pub motion: bool,
}

impl ShareOptions {
    /// Reads the `share` command's argument: `screen`, `window` or `any`, and `motion`, in any
    /// order. Empty is the default (any source, sharp). `None` for a word it does not know.
    pub fn parse(arg: &str) -> Option<ShareOptions> {
        let mut options = ShareOptions::default();
        for word in arg.split_whitespace() {
            match word {
                "any" => options.source = ShareSource::Any,
                "screen" => options.source = ShareSource::Screen,
                "window" => options.source = ShareSource::Window,
                "motion" => options.motion = true,
                _ => return None,
            }
        }
        Some(options)
    }

    /// The options as `parse` reads them, for a log or a test script.
    pub fn words(self) -> String {
        let source = match self.source {
            ShareSource::Any => "any",
            ShareSource::Screen => "screen",
            ShareSource::Window => "window",
        };
        if self.motion {
            format!("{source} motion")
        } else {
            source.into()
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
    fn the_words_read_back_the_same() {
        for arg in [
            "any",
            "screen",
            "window",
            "any motion",
            "screen motion",
            "window motion",
        ] {
            assert_eq!(ShareOptions::parse(arg).unwrap().words(), arg);
        }
    }
}
