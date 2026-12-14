//! Native Teams calling for IronTeams (plans/meetings.md M5, plans/calls.md K3.2).
//!
//! Layers, bottom up:
//! - [`ngc_trouter`]: a trouter connection of our own registered as `NextGenCalling`, which is
//!   where call invitations and call/conversation callbacks are pushed (the Teams web client also
//!   runs a separate trouter for its calling stack).
//! - [`signaling`]: the NGC conversation service (`epconv`): place, join, and every later step
//!   POSTed to a `link` the service handed back.
//! - [`invitation`]: parsing an incoming `callInvitation` push.
//! - [`incoming`]: answering one, with or without the caller's offer in the ring.
//! - [`relay`]: TURN credentials from `trap/tokens`.
//! - [`media`]: one WebRTC peer (webrtc-rs) speaking Opus over ICE/TURN + SRTP.
//! - [`audio`]: microphone/speaker I/O and the Opus codec.
//! - [`video`]: video we send (screen share; the camera later): frames, H.264, the portal.
//! - [`history`]: call history from the `48:calllogs` system thread.
//! - [`emergency`]: emergency short codes IronTeams refuses to dial.
//! - [`captions`]: live caption text from the media data channel.
//! - [`diag`]: short ids, roster changes and pipeline counters for the call's log and stats.
//! - [`voicemail`]: voicemails, which are Exchange mail read through Graph.
//! - [`probe`]: a measurement build's RTP, CSRC, data-channel and WAV taps (off by default).
//!
//! Protocol sources: rusty-teams `crates/calling` and eisbaw/ost `src/calling` (MIT, code may be
//! reused with attribution); mautrix-teams `pkg/msteams/calls.go` (AGPL) and teams-lite
//! `NATIVE-CALLING.md` (no licence) are read for protocol facts only. See
//! `docs/research/open-source.md` §3.15.

pub mod audio;
pub mod captions;
pub mod diag;
pub mod emergency;
pub mod error;
pub mod history;
pub mod incoming;
pub mod invitation;
pub mod media;
pub mod ngc_trouter;
pub mod probe;
pub mod pstn;
pub mod relay;
pub mod remote_control;
pub mod signaling;
pub mod types;
pub mod video;
pub mod voicemail;

pub use error::{Error, Result};
pub use types::*;
