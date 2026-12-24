use super::*;

fn ks(key: &str, key_char: Option<&str>, f: impl FnOnce(&mut Modifiers)) -> Keystroke {
    let mut modifiers = Modifiers::default();
    f(&mut modifiers);
    Keystroke {
        modifiers,
        key: key.into(),
        key_char: key_char.map(Into::into),
    }
}

/// The bytes for pressing a key.
fn press(keystroke: &Keystroke, mode: TermMode, option_as_meta: bool) -> Option<Vec<u8>> {
    to_bytes(keystroke, EventType::Press, mode, option_as_meta)
}

/// The bytes for a key with Option composing characters, as macOS does by default.
fn bytes(keystroke: &Keystroke, mode: TermMode) -> Option<Vec<u8>> {
    press(keystroke, mode, false)
}

#[test]
fn control_keys_and_named_keys_are_sent_and_app_shortcuts_are_not() {
    assert_eq!(
        bytes(&ks("c", None, |m| m.control = true), TermMode::default()),
        Some(vec![3])
    );
    assert_eq!(
        bytes(&ks("enter", Some("\n"), |_| {}), TermMode::default()),
        Some(b"\r".to_vec())
    );
    assert_eq!(
        bytes(&ks("s", None, |m| m.platform = true), TermMode::default()),
        None
    );
}

#[test]
fn a_printable_key_without_modifiers_is_left_to_the_text_input() {
    // As macOS reports them: `key_char` is the character the key types.
    for (key, key_char) in [
        ("a", "a"),
        ("space", " "),
        ("1", "1"),
        ("/", "/"),
        // A Ukrainian layout: the key is named by its Latin position.
        ("a", "ф"),
        // A dead key of a German layout: its own character is the bare accent.
        ("´", "´"),
    ] {
        for option_as_meta in [false, true] {
            assert_eq!(
                press(
                    &ks(key, Some(key_char), |_| {}),
                    TermMode::default(),
                    option_as_meta
                ),
                None,
                "{key:?} typing {key_char:?} must reach the input method"
            );
        }
    }
    // Shift picks another character; it is still text.
    assert_eq!(
        bytes(&ks("a", Some("A"), |m| m.shift = true), TermMode::default()),
        None
    );
    assert_eq!(
        bytes(&ks("!", Some("!"), |_| {}), TermMode::default()),
        None
    );
}

#[test]
fn option_composes_characters_unless_it_is_meta() {
    // Option+E on a US layout is the dead key for an acute accent; Option+3 on a British
    // one types "#"; Option+B is the Meta-b a shell uses to move back a word.
    let dead_key = ks("e", Some("´"), |m| m.alt = true);
    let hash = ks("3", Some("#"), |m| m.alt = true);
    let word_back = ks("b", Some("∫"), |m| m.alt = true);
    for key in [&dead_key, &hash, &word_back] {
        assert_eq!(
            press(key, TermMode::default(), false),
            None,
            "with Option composing, {} is text",
            key.key
        );
    }
    assert_eq!(
        press(&dead_key, TermMode::default(), true),
        Some(b"\x1be".to_vec())
    );
    assert_eq!(
        press(&hash, TermMode::default(), true),
        Some(b"\x1b3".to_vec())
    );
    assert_eq!(
        press(&word_back, TermMode::default(), true),
        Some(b"\x1bb".to_vec())
    );
}

#[test]
fn meta_sends_the_key_itself_with_shift_and_for_space() {
    let shifted = ks("f", Some("Ï"), |m| {
        m.alt = true;
        m.shift = true;
    });
    assert_eq!(
        press(&shifted, TermMode::default(), true),
        Some(b"\x1bF".to_vec())
    );
    // macOS folds Shift into a key that is not a letter.
    let punctuation = ks("<", Some("¯"), |m| m.alt = true);
    assert_eq!(
        press(&punctuation, TermMode::default(), true),
        Some(b"\x1b<".to_vec())
    );
    let space = ks("space", Some(" "), |m| m.alt = true);
    assert_eq!(
        press(&space, TermMode::default(), true),
        Some(b"\x1b ".to_vec())
    );
    assert_eq!(press(&space, TermMode::default(), false), None);
}

#[test]
fn option_with_a_named_key_keeps_its_sequence_whatever_the_setting() {
    for option_as_meta in [false, true] {
        let send = |key: &str| {
            press(
                &ks(key, None, |m| m.alt = true),
                TermMode::default(),
                option_as_meta,
            )
        };
        assert_eq!(send("enter"), Some(b"\x1b\r".to_vec()));
        assert_eq!(send("backspace"), Some(vec![0x1b, 0x7f]));
        assert_eq!(send("left"), Some(b"\x1b[1;3D".to_vec()));
        assert_eq!(
            press(
                &ks("c", None, |m| {
                    m.alt = true;
                    m.control = true;
                }),
                TermMode::default(),
                option_as_meta,
            ),
            Some(vec![0x1b, 3])
        );
    }
}

#[test]
fn tui_shortcuts_preserve_their_terminal_sequences() {
    for (key, expected) in [
        ("tab", b"\t".as_slice()),
        ("shift-tab", b"\x1b[Z".as_slice()),
        ("ctrl-p", b"\x10".as_slice()),
        ("ctrl-x", b"\x18".as_slice()),
        ("ctrl-t", b"\x14".as_slice()),
    ] {
        let key = Keystroke::parse(key).expect("valid shortcut");
        assert_eq!(bytes(&key, TermMode::ALT_SCREEN).as_deref(), Some(expected));
    }
}

#[test]
fn arrows_follow_cursor_mode() {
    assert_eq!(
        bytes(&ks("up", None, |_| {}), TermMode::default()),
        Some(b"\x1b[A".to_vec())
    );
    assert_eq!(
        bytes(&ks("up", None, |_| {}), TermMode::APP_CURSOR),
        Some(b"\x1bOA".to_vec())
    );
    assert_eq!(
        bytes(&ks("left", None, |m| m.alt = true), TermMode::default()),
        Some(b"\x1b[1;3D".to_vec())
    );
}

/// The bytes for a key event as text, with Option composing.
fn sent(keystroke: &Keystroke, event: EventType, mode: TermMode) -> Option<String> {
    to_bytes(keystroke, event, mode, false).map(|bytes| String::from_utf8(bytes).expect("ASCII"))
}

const DISAMBIGUATE: TermMode = TermMode::DISAMBIGUATE_ESC_CODES;
/// The kitty protocol flags Claude Code 2.1 pushes: disambiguate with alternate keys.
const CLAUDE_CODE: TermMode = DISAMBIGUATE.union(TermMode::REPORT_ALTERNATE_KEYS);
/// The flags Codex 0.180 pushes: the same with event types.
const CODEX: TermMode = CLAUDE_CODE.union(TermMode::REPORT_EVENT_TYPES);

#[test]
fn shift_enter_is_a_line_feed_without_the_protocol_and_a_key_of_its_own_with_it() {
    let enter = ks("enter", Some("\n"), |_| {});
    let shift_enter = ks("enter", Some("\n"), |m| m.shift = true);
    // The protocol's other flags do not turn it on without "disambiguate".
    let other_flags = TermMode::REPORT_EVENT_TYPES | TermMode::REPORT_ALTERNATE_KEYS;
    for mode in [TermMode::default(), TermMode::ALT_SCREEN, other_flags] {
        assert_eq!(bytes(&enter, mode), Some(b"\r".to_vec()));
        assert_eq!(bytes(&shift_enter, mode), Some(b"\n".to_vec()));
    }
    for mode in [DISAMBIGUATE, CLAUDE_CODE, CODEX] {
        assert_eq!(bytes(&enter, mode), Some(b"\r".to_vec()));
        assert_eq!(bytes(&shift_enter, mode), Some(b"\x1b[13;2u".to_vec()));
    }
}

#[test]
fn the_protocol_encodes_every_combination_of_modifiers() {
    // 1 + Shift (1) + Option (2) + Control (4).
    for (shift, alt, control, parameter) in [
        (true, false, false, 2),
        (false, true, false, 3),
        (true, true, false, 4),
        (false, false, true, 5),
        (true, false, true, 6),
        (false, true, true, 7),
        (true, true, true, 8),
    ] {
        let with = |key: &str| {
            let key = ks(key, None, |m| {
                m.shift = shift;
                m.alt = alt;
                m.control = control;
            });
            sent(&key, EventType::Press, DISAMBIGUATE)
        };
        for (key, number, terminator) in [
            ("enter", 13, 'u'),
            ("tab", 9, 'u'),
            ("backspace", 127, 'u'),
            ("escape", 27, 'u'),
            ("up", 1, 'A'),
            ("end", 1, 'F'),
            ("delete", 3, '~'),
            ("f1", 1, 'P'),
            ("f3", 13, '~'),
            ("f5", 15, '~'),
        ] {
            assert_eq!(
                with(key),
                Some(format!("\x1b[{number};{parameter}{terminator}")),
                "{key} with modifiers {parameter}"
            );
        }
    }
}

#[test]
fn the_protocol_names_keys_that_type_nothing_and_leaves_enter_tab_and_backspace_alone() {
    // The cursor keys no longer follow the application cursor mode.
    let mode = DISAMBIGUATE | TermMode::APP_CURSOR;
    let plain = |key: &str| sent(&ks(key, None, |_| {}), EventType::Press, mode);
    for (key, expected) in [
        ("enter", "\r"),
        ("tab", "\t"),
        ("backspace", "\x7f"),
        ("escape", "\x1b[27u"),
        ("up", "\x1b[A"),
        ("home", "\x1b[H"),
        ("pageup", "\x1b[5~"),
        ("f1", "\x1b[P"),
        ("f3", "\x1b[13~"),
        ("f12", "\x1b[24~"),
        ("f13", "\x1b[57376u"),
        ("f35", "\x1b[57398u"),
    ] {
        assert_eq!(plain(key).as_deref(), Some(expected), "{key}");
    }
    // The letter F is text, and there is no thirty-sixth function key.
    assert_eq!(plain("f"), None);
    assert_eq!(plain("f36"), None);
}

#[test]
fn the_protocol_sends_a_text_key_only_when_a_modifier_keeps_it_from_typing() {
    // Alone, with Shift or with an Option that composes, the key is still text.
    for key in [
        ks("a", Some("a"), |_| {}),
        ks("a", Some("A"), |m| m.shift = true),
        ks("!", Some("!"), |_| {}),
        ks("space", Some(" "), |m| m.shift = true),
        ks("b", Some("∫"), |m| m.alt = true),
    ] {
        for event in [EventType::Press, EventType::Repeat] {
            assert_eq!(sent(&key, event, CODEX), None, "{key:?} {event:?}");
        }
        // Without event types the key is never heard of.
        assert_eq!(sent(&key, EventType::Release, CLAUDE_CODE), None);
    }
    // With them, the key that typed the text is named when it goes up.
    let released = |key: &str, shift: bool| {
        let key = ks(key, None, |m| m.shift = shift);
        sent(&key, EventType::Release, CODEX)
    };
    assert_eq!(released("a", false).as_deref(), Some("\x1b[97;1:3u"));
    assert_eq!(released("a", true).as_deref(), Some("\x1b[97:65;2:3u"));
    assert_eq!(released("space", false).as_deref(), Some("\x1b[32;1:3u"));
    // An Option that composed is not a modifier of the key.
    let composed = ks("b", None, |m| m.alt = true);
    assert_eq!(
        sent(&composed, EventType::Release, CODEX).as_deref(),
        Some("\x1b[98;1:3u")
    );
    let control = |key: &str| {
        sent(
            &ks(key, None, |m| m.control = true),
            EventType::Press,
            DISAMBIGUATE,
        )
    };
    assert_eq!(control("c").as_deref(), Some("\x1b[99;5u"));
    // No longer the bytes of Tab, of Escape and of NUL.
    assert_eq!(control("i").as_deref(), Some("\x1b[105;5u"));
    assert_eq!(control("[").as_deref(), Some("\x1b[91;5u"));
    assert_eq!(control("space").as_deref(), Some("\x1b[32;5u"));

    // Option is a modifier when it is Meta, and whenever Control keeps it from composing.
    let word_back = ks("b", Some("∫"), |m| m.alt = true);
    assert_eq!(
        to_bytes(&word_back, EventType::Press, DISAMBIGUATE, true),
        Some(b"\x1b[98;3u".to_vec())
    );
    let both = ks("c", None, |m| {
        m.alt = true;
        m.control = true;
    });
    assert_eq!(
        sent(&both, EventType::Press, DISAMBIGUATE).as_deref(),
        Some("\x1b[99;7u")
    );
    // The app's own shortcuts stay with the app.
    let save = ks("s", None, |m| m.platform = true);
    assert_eq!(sent(&save, EventType::Press, DISAMBIGUATE), None);
}

#[test]
fn the_shifted_key_is_reported_to_a_program_that_asked_for_alternate_keys() {
    let shifted = ks("a", None, |m| {
        m.control = true;
        m.shift = true;
    });
    let press = |key: &Keystroke, mode| sent(key, EventType::Press, mode);
    assert_eq!(press(&shifted, DISAMBIGUATE).as_deref(), Some("\x1b[97;6u"));
    assert_eq!(
        press(&shifted, CLAUDE_CODE).as_deref(),
        Some("\x1b[97:65;6u")
    );
    // Without Shift there is no shifted key to report.
    let plain = ks("a", None, |m| m.control = true);
    assert_eq!(press(&plain, CLAUDE_CODE).as_deref(), Some("\x1b[97;5u"));
    // macOS folds Shift into a capital outside ASCII: the key is still the small letter.
    let umlaut = ks("Ö", None, |m| m.control = true);
    assert_eq!(press(&umlaut, DISAMBIGUATE).as_deref(), Some("\x1b[246;6u"));
    assert_eq!(
        press(&umlaut, CLAUDE_CODE).as_deref(),
        Some("\x1b[246:214;6u")
    );
    // And into punctuation, where the key under it is not known.
    let bang = ks("!", None, |m| m.control = true);
    assert_eq!(press(&bang, CLAUDE_CODE).as_deref(), Some("\x1b[33;5u"));
}

#[test]
fn repeats_and_releases_are_reported_to_a_program_that_asked_for_event_types() {
    use EventType::{Press, Release, Repeat};
    let up = ks("up", None, |_| {});
    let interrupt = ks("c", None, |m| m.control = true);
    assert_eq!(sent(&up, Press, CODEX).as_deref(), Some("\x1b[A"));
    assert_eq!(sent(&up, Repeat, CODEX).as_deref(), Some("\x1b[1;1:2A"));
    assert_eq!(sent(&up, Release, CODEX).as_deref(), Some("\x1b[1;1:3A"));
    assert_eq!(
        sent(&interrupt, Repeat, CODEX).as_deref(),
        Some("\x1b[99;5:2u")
    );
    assert_eq!(
        sent(&interrupt, Release, CODEX).as_deref(),
        Some("\x1b[99;5:3u")
    );

    // Enter, Tab and Backspace repeat as what they sent and never report a release.
    let enter = ks("enter", Some("\n"), |_| {});
    let shift_enter = ks("enter", Some("\n"), |m| m.shift = true);
    assert_eq!(sent(&enter, Repeat, CODEX).as_deref(), Some("\r"));
    assert_eq!(
        sent(&shift_enter, Repeat, CODEX).as_deref(),
        Some("\x1b[13;2:2u")
    );
    let shift_tab = ks("tab", None, |m| m.shift = true);
    let backspace = ks("backspace", None, |m| m.control = true);
    for key in [&enter, &shift_enter, &shift_tab, &backspace] {
        assert_eq!(sent(key, Release, CODEX), None, "{key:?}");
    }

    // Without event types, and without the protocol, a repeat is one more press and a
    // release is silent.
    for mode in [TermMode::default(), CLAUDE_CODE] {
        for key in [&up, &interrupt, &shift_enter] {
            assert_eq!(sent(key, Repeat, mode), sent(key, Press, mode), "{key:?}");
            assert_eq!(sent(key, Release, mode), None, "{key:?}");
        }
    }
}
