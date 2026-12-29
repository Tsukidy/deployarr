//! Tests of the console screen on the Windows that runs them. CI runs them
//! on its Windows job. `tests/screen.rs` runs a whole [`super::Screen`] in a
//! console of its own.

use windows::Win32::System::Console::{
    COORD, INPUT_RECORD, INPUT_RECORD_0, KEY_EVENT, KEY_EVENT_RECORD, KEY_EVENT_RECORD_0,
    ReadConsoleOutputCharacterW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VIRTUAL_KEY, VK_BACK, VK_F8, VK_PACKET, VK_RETURN, VK_SHIFT,
};

use super::{Buffer, Decoder, Press, handle};
use crate::screen::{Ask, Key, ListView, MessageKind, MessageView, ProgressView, PromptView, View};

/// The text of the buffer's window, one line for each row.
fn read_back(buffer: &Buffer) -> String {
    let window = buffer.window().expect("the window");
    let size = buffer.size().expect("the size");
    let mut text = String::new();
    for row in window.Top..=window.Bottom {
        let mut units = vec![0; size.columns];
        let mut read = 0;
        let start = COORD {
            X: window.Left,
            Y: row,
        };
        // SAFETY: the handle is open, and the buffer and the count are valid
        // for the call.
        unsafe { ReadConsoleOutputCharacterW(handle(&buffer.0), &mut units, start, &raw mut read) }
            .expect("read the screen buffer");
        units.truncate(read as usize);
        text.push_str(String::from_utf16_lossy(&units).trim_end());
        text.push('\n');
    }
    text
}

#[test]
fn a_screen_buffer_holds_each_view_after_it_is_drawn() {
    let buffer = Buffer::create().expect("a screen buffer");
    let draw = |view: &dyn View| {
        let frame = view.draw(buffer.size().expect("the size"));
        buffer.write(&frame).expect("write the frame");
        let text = read_back(&buffer);
        let drawn: Vec<&str> = frame
            .lines
            .iter()
            .map(|line| line.text.trim_end())
            .collect();
        assert_eq!(text.trim_end(), drawn.join("\n").trim_end());
        text
    };

    let progress = draw(&ProgressView {
        sequence: "Windows 11 Pro".to_owned(),
        step: "Apply the image".to_owned(),
        done: 1,
        total: 4,
    });
    assert!(progress.contains("Windows 11 Pro\n"), "{progress}");
    assert!(progress.contains("Apply the image\n"), "{progress}");
    assert!(progress.contains("]  25%\n"), "{progress}");

    // The next view leaves nothing of the one before it.
    let message = draw(&MessageView {
        kind: MessageKind::Error,
        title: "No network".to_owned(),
        text: "Check the cable.".to_owned(),
    });
    assert!(message.contains("Check the cable.\n"), "{message}");
    assert!(!message.contains("Apply the image"), "{message}");

    let list = draw(&ListView::new(
        "Pick a sequence".to_owned(),
        vec!["First".to_owned(), "Second".to_owned()]
            .try_into()
            .expect("entries"),
    ));
    assert!(list.contains("> First\n  Second\n"), "{list}");

    let spec = r#"{
        "id": "order",
        "title": "Order",
        "field": [
            { "key": "order_no", "label": "Order number", "max_len": 8 },
            { "key": "pin", "label": "PIN", "max_len": 6, "secret": true }
        ]
    }"#;
    let mut prompt = PromptView::new(serde_json::from_str(spec).expect("a prompt"));
    for key in "AB12\t77".chars() {
        let key = if key == '\t' {
            Key::Tab
        } else {
            Key::Char(key)
        };
        assert!(prompt.key(key).is_none());
    }
    let prompt = draw(&prompt);
    assert!(prompt.contains("Order number\n> AB12\n"), "{prompt}");
    assert!(prompt.contains("PIN\n> **\n"), "{prompt}");
}

/// The event of `key`, which types the UTF-16 unit `unit`.
fn event(key: VIRTUAL_KEY, unit: u16, down: bool, repeat: u16) -> INPUT_RECORD {
    INPUT_RECORD {
        EventType: u16::try_from(KEY_EVENT).expect("an event type"),
        Event: INPUT_RECORD_0 {
            KeyEvent: KEY_EVENT_RECORD {
                bKeyDown: down.into(),
                wRepeatCount: repeat,
                wVirtualKeyCode: key.0,
                uChar: KEY_EVENT_RECORD_0 { UnicodeChar: unit },
                ..KEY_EVENT_RECORD::default()
            },
        },
    }
}

/// The presses of `events` as text, with a mark for each key that is no
/// character.
fn decode(events: &[INPUT_RECORD]) -> String {
    let mut decoder = Decoder::default();
    events
        .iter()
        .flat_map(|record| decoder.decode(record))
        .map(|press| match press {
            Press::F8 => "<F8>".to_owned(),
            Press::Key(Key::Char(c)) => c.to_string(),
            Press::Key(Key::Enter) => "<Enter>".to_owned(),
            Press::Key(Key::Backspace) => "<Backspace>".to_owned(),
            Press::Key(Key::Tab | Key::Up | Key::Down) => "<other>".to_owned(),
        })
        .collect()
}

#[test]
fn console_events_become_keys() {
    let key = |c: char| VIRTUAL_KEY(u16::try_from(u32::from(c)).expect("a key code"));
    let text = decode(&[
        event(VK_SHIFT, 0, true, 1),
        event(key('A'), u16::from(b'A'), true, 1),
        event(key('A'), u16::from(b'A'), false, 1),
        event(VK_SHIFT, 0, false, 1),
        event(key('B'), u16::from(b'b'), true, 3),
        // Ctrl+J, the line feed that some scanners send after Enter.
        event(key('J'), 10, true, 1),
        event(VK_PACKET, 0xD83D, true, 1),
        event(VK_PACKET, 0xDE00, true, 1),
        event(VK_BACK, 8, true, 1),
        event(VK_F8, 0, true, 5),
        event(VK_RETURN, 13, true, 1),
    ]);
    assert_eq!(text, "Abbb\u{1F600}<Backspace><F8><Enter>");
}
