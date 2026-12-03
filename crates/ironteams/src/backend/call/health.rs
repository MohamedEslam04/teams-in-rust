//! The Call health panel's rows (Teams' More > Call health) and its unstable-network banner,
//! from the latest sample of the call's media (`calling::media::stats::Health`, every 2 s).
//!
//! Pure: the 1 s call timer (`sink.rs`) reads the sample and the window draws the rows
//! (`ui/call_health.rs`). A value the call has not measured yet reads `-`.

use calling::media::stats::{Health, UNSTABLE_LOSS_PCT, UNSTABLE_RTT_MS};

/// One line of the panel: a section heading (`heading`, no value) or a label and its value;
/// `warn` marks a value past the unstable thresholds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthRow {
    pub label: String,
    pub value: String,
    pub heading: bool,
    pub warn: bool,
}

/// What the panel and the banner show.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HealthView {
    /// The network has been unstable long enough to warn (`stats::Unstable`).
    pub unstable: bool,
    /// Empty while nothing was measured yet (the panel says it is waiting).
    pub rows: Vec<HealthRow>,
}

fn heading(label: &str) -> HealthRow {
    HealthRow {
        label: label.to_owned(),
        value: String::new(),
        heading: true,
        warn: false,
    }
}

fn row(label: &str, value: String) -> HealthRow {
    HealthRow {
        label: label.to_owned(),
        value,
        heading: false,
        warn: false,
    }
}

fn warn_row(label: &str, value: String, warn: bool) -> HealthRow {
    HealthRow {
        warn,
        ..row(label, value)
    }
}

/// `38 kbps`, `1.2 Mbps`.
pub fn bitrate(kbps: f64) -> String {
    if kbps >= 1000.0 {
        format!("{:.1} Mbps", kbps / 1000.0)
    } else {
        format!("{kbps:.0} kbps")
    }
}

fn percent(p: f64) -> String {
    format!("{p:.1}%")
}

fn millis(ms: f64) -> String {
    format!("{ms:.0} ms")
}

/// `1280 x 720, 30 fps`.
fn picture(width: impl std::fmt::Display, height: impl std::fmt::Display, fps: f64) -> String {
    format!("{width} x {height}, {fps:.0} fps")
}

/// The panel's rows for `health` (none yet: no rows).
pub fn view(health: Option<&Health>) -> HealthView {
    let Some(h) = health else {
        return HealthView::default();
    };
    let w = &h.window;
    let connection = h.route.as_ref().map_or_else(
        || "-".to_owned(),
        |r| {
            let how = if r.relayed() { "Relay" } else { "Direct" };
            format!("{how}, {}", r.transport().to_ascii_uppercase())
        },
    );
    let mut rows = vec![
        heading("Network"),
        row("Sent", bitrate(w.send_kbps())),
        row("Received", bitrate(w.receive_kbps())),
        warn_row(
            "Round-trip time",
            w.rtt_ms.map_or_else(|| "-".to_owned(), millis),
            w.rtt_ms.is_some_and(|r| r > UNSTABLE_RTT_MS),
        ),
        warn_row(
            "Packet loss received",
            percent(w.loss_in_pct()),
            w.loss_in_pct() > UNSTABLE_LOSS_PCT,
        ),
        warn_row(
            "Packet loss sent",
            percent(w.loss_out_pct()),
            w.loss_out_pct() > UNSTABLE_LOSS_PCT,
        ),
        row("Jitter", millis(w.jitter_ms())),
        row("Connection", connection),
    ];

    rows.push(heading("Audio"));
    rows.push(row(
        "Codec",
        h.codec.clone().unwrap_or_else(|| "-".to_owned()),
    ));
    rows.push(row(
        "Packet length",
        if w.packet_ms == 0 {
            "-".to_owned()
        } else {
            format!("{} ms", w.packet_ms)
        },
    ));
    rows.push(row("Sent", bitrate(w.audio_out.kbps)));
    rows.push(row("Received", bitrate(w.audio_in.kbps)));
    rows.push(warn_row(
        "Playout underruns",
        w.underruns.to_string(),
        w.underruns > 0,
    ));
    rows.push(row("Packets not decoded", w.decode_errors.to_string()));

    let sending = w.camera_fps > 0.0 || w.share_fps > 0.0;
    if sending || !h.video_in.is_empty() {
        rows.push(heading("Video and screen sharing"));
    }
    if w.camera_fps > 0.0 {
        rows.push(row(
            "Your camera",
            picture(w.camera_size.0, w.camera_size.1, w.camera_fps),
        ));
    }
    if w.share_fps > 0.0 {
        rows.push(row(
            "Your screen",
            picture(w.share_size.0, w.share_size.1, w.share_fps),
        ));
    }
    if sending {
        rows.push(row("Video sent", bitrate(w.video_out.kbps)));
    }
    for line in &h.video_in {
        rows.push(warn_row(
            &format!("Incoming, line {}", line.mid),
            format!(
                "{}, {}",
                picture(line.width, line.height, f64::from(line.fps)),
                bitrate(f64::from(line.kbit_s))
            ),
            line.lost > 0 || line.au_dropped > 0,
        ));
    }
    HealthView {
        unstable: h.unstable,
        rows,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use calling::diag::VideoIn;
    use calling::media::stats::{Rate, Route, Window};

    fn rows(v: &HealthView) -> Vec<(String, String)> {
        v.rows
            .iter()
            .map(|r| (r.label.clone(), r.value.clone()))
            .collect()
    }

    fn pair(label: &str, value: &str) -> (String, String) {
        (label.to_owned(), value.to_owned())
    }

    #[test]
    fn nothing_measured_yet_shows_no_rows() {
        assert_eq!(view(None), HealthView::default());
    }

    #[test]
    fn bitrates_switch_to_mbps_at_a_thousand_kbps() {
        assert_eq!(bitrate(38.4), "38 kbps");
        assert_eq!(bitrate(1250.0), "1.2 Mbps");
    }

    #[test]
    fn an_audio_call_shows_network_and_audio() {
        let health = Health {
            window: Window {
                audio_in: Rate {
                    packets: 98,
                    lost: 2,
                    kbps: 38.0,
                    jitter_ms: 12.0,
                    ..Rate::default()
                },
                audio_out: Rate {
                    packets: 100,
                    kbps: 36.0,
                    ..Rate::default()
                },
                rtt_ms: Some(45.0),
                packet_ms: 20,
                ..Window::default()
            },
            route: Some(Route {
                local: "relay".into(),
                remote: "host".into(),
                protocol: "udp".into(),
                relay_protocol: Some("tcp".into()),
            }),
            codec: Some("Opus 111".into()),
            video_in: Vec::new(),
            unstable: false,
        };
        let v = view(Some(&health));
        assert!(!v.unstable);
        assert_eq!(
            rows(&v),
            vec![
                pair("Network", ""),
                pair("Sent", "36 kbps"),
                pair("Received", "38 kbps"),
                pair("Round-trip time", "45 ms"),
                pair("Packet loss received", "2.0%"),
                pair("Packet loss sent", "0.0%"),
                pair("Jitter", "12 ms"),
                pair("Connection", "Relay, TCP"),
                pair("Audio", ""),
                pair("Codec", "Opus 111"),
                pair("Packet length", "20 ms"),
                pair("Sent", "36 kbps"),
                pair("Received", "38 kbps"),
                pair("Playout underruns", "0"),
                pair("Packets not decoded", "0"),
            ]
        );
        assert!(v.rows.iter().all(|r| !r.warn));
        assert!(v.rows[0].heading && v.rows[8].heading);
    }

    #[test]
    fn bad_values_are_marked_and_video_lines_listed() {
        let health = Health {
            window: Window {
                audio_in: Rate {
                    packets: 90,
                    lost: 10,
                    ..Rate::default()
                },
                rtt_ms: Some(650.0),
                share_fps: 15.0,
                share_size: (1280, 720),
                video_out: Rate {
                    kbps: 1200.0,
                    ..Rate::default()
                },
                ..Window::default()
            },
            route: None,
            codec: None,
            video_in: vec![VideoIn {
                mid: "3".into(),
                width: 640,
                height: 360,
                fps: 30,
                kbit_s: 450,
                lost: 0,
                au_dropped: 0,
                plis: 0,
            }],
            unstable: true,
        };
        let v = view(Some(&health));
        assert!(v.unstable);
        let warned: Vec<&str> = v
            .rows
            .iter()
            .filter(|r| r.warn)
            .map(|r| r.label.as_str())
            .collect();
        assert_eq!(warned, ["Round-trip time", "Packet loss received"]);
        let all = rows(&v);
        assert!(all.contains(&pair("Connection", "-")));
        assert!(all.contains(&pair("Codec", "-")));
        assert!(all.contains(&pair("Packet length", "-")));
        assert!(all.ends_with(&[
            pair("Video and screen sharing", ""),
            pair("Your screen", "1280 x 720, 15 fps"),
            pair("Video sent", "1.2 Mbps"),
            pair("Incoming, line 3", "640 x 360, 30 fps, 450 kbps"),
        ]));
    }
}
