//! "Waiting on me": the conversations whose last message I read and have not answered, after two
//! working hours (`docs/designs/waiting-on-me.md`).
//!
//! One pure rule ([`check`], [`waiting`]) and one clock ([`Clock`]), shared by the desktop app's
//! "Waiting on me" chip and the MCP server's `waiting_on_me` tool. Each side feeds it its own data
//! (the app its sync and cache, the server Teams' conversation list and messages), so the two
//! lists can differ a little; neither does any I/O here.

mod clock;
mod rule;

pub use clock::{
    Clock, DEFAULT_END_MIN, DEFAULT_START_MIN, Quiet, Source, default_hours, local_zone,
};
pub use rule::{
    Candidate, Item, Kind, LOOKBACK_MS, WAIT_MS, Why, check, is_person, may_wait, mentions_me,
    waiting,
};
