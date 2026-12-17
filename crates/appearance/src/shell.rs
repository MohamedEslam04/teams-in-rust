//! The shell: what rarely changes about the window around the pages (which edge the app rail is
//! on, how wide it is, how tall the top bar is). Slint works out where everything goes from this
//! (the `Shell` global, `ui/stores/shell_store.slint`); Rust never says left or right, so it needs
//! no knowledge of the reading direction.

/// A side of the window by reading direction: the left in English, the right in Arabic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Start,
    End,
}

/// The shell's geometry, in pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct ShellSpec {
    /// The edge the app rail is on.
    pub rail_edge: Edge,
    /// The rail's width with labels.
    pub rail_width_full: f32,
    /// The rail's width with icons only.
    pub rail_width_icons: f32,
    /// The top bar's height.
    pub top_bar_height: f32,
}

impl ShellSpec {
    /// Today's shell.
    pub fn classic() -> ShellSpec {
        ShellSpec {
            rail_edge: Edge::Start,
            rail_width_full: 68.0,
            rail_width_icons: 52.0,
            top_bar_height: 48.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classic_is_todays_shell() {
        let s = ShellSpec::classic();
        assert_eq!(s.rail_edge, Edge::Start);
        assert_eq!(s.rail_width_full, 68.0);
        assert_eq!(s.rail_width_icons, 52.0);
        assert_eq!(s.top_bar_height, 48.0);
    }
}
