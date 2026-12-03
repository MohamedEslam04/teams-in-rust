//! The Keypad of a 1:1 call: each key goes to the call as a keypad tone (DTMF).

use super::*;

#[test]
fn the_keypad_sends_each_key_as_a_tone_and_shows_what_was_pressed() {
    let c = CallHarness::new();
    c.direct();
    click(&c.button("Keypad"));
    assert_eq!(cs(&c.h.app).get_menu(), "keypad");
    assert!(c.shows("No keys pressed yet"));
    for key in ["1", "#", "0"] {
        click(&c.button(&format!("Key {key}")));
    }
    assert!(c.shows("Keys pressed 1#0"));
    assert_eq!(c.fake.calls(), ["dtmf 1", "dtmf #", "dtmf 0"]);
    assert_eq!(c.sent(), ["dtmf 1", "dtmf #", "dtmf 0"]);
    click(&c.button("Hide keypad"));
    assert_eq!(cs(&c.h.app).get_menu(), "");
}

/// Tones go out with the audio, which stops on hold: the button says so and nothing is sent.
#[test]
fn on_hold_the_keypad_is_off_and_sends_nothing() {
    let c = CallHarness::new();
    c.direct();
    click(&c.button("Hold"));
    let keypad = c.button("Keypad");
    assert_eq!(keypad.accessible_enabled(), Some(false));
    assert_eq!(
        keypad.accessible_description().unwrap(),
        "Take the call off hold to use the keypad"
    );
    // A tone asked for anyway (a stale click) does not reach the held call.
    cs(&c.h.app).invoke_command("dtmf".into(), "5".into());
    assert!(!c.fake.calls().iter().any(|l| l.starts_with("dtmf")));
}

#[test]
fn only_keypad_keys_parse_as_tones() {
    assert_eq!(CallCmd::parse("dtmf", "5"), Some(CallCmd::Dtmf("5".into())));
    assert_eq!(
        CallCmd::parse("dtmf", "*#a"),
        Some(CallCmd::Dtmf("*#A".into()))
    );
    assert_eq!(CallCmd::parse("dtmf", ""), None);
    assert_eq!(CallCmd::parse("dtmf", "5x"), None);
    assert_eq!(CallCmd::parse("dtmf", "E"), None);
}
