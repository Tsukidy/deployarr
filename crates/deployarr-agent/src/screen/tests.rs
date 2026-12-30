//! Tests of the views with key events. They call no console function, so they
//! run on every platform.

use deployarr_core::prompt::{Answers, PromptSpec};

use super::{
    Ask, Frame, Key, ListView, MessageKind, MessageView, ProgressView, PromptView, Size,
    StatusView, StopView, Style, View,
};

const SIZE: Size = Size {
    columns: 60,
    rows: 20,
};

fn prompt(json: &str) -> PromptView {
    PromptView::new(serde_json::from_str::<PromptSpec>(json).expect("a prompt"))
}

/// An order number of 4 to 8 characters, and a PIN that is masked.
fn two_fields() -> PromptView {
    prompt(
        r#"{
            "id": "order",
            "title": "Order",
            "field": [
                {
                    "key": "order_no",
                    "label": "Order number",
                    "pattern": "[A-Z0-9-]{4,}",
                    "max_len": 8
                },
                { "key": "pin", "label": "PIN", "max_len": 6, "secret": true }
            ]
        }"#,
    )
}

/// The keys that type `text`. A line break is Enter, as a scanner sends it.
fn keys(text: &str) -> impl Iterator<Item = Key> {
    text.chars().map(|c| match c {
        '\n' => Key::Enter,
        '\t' => Key::Tab,
        c => Key::Char(c),
    })
}

/// Gives `view` each key, and returns the answer of the last one. An earlier
/// key must not complete the view.
fn press<A: Ask>(view: &mut A, keys: impl IntoIterator<Item = Key>) -> Option<A::Answer> {
    let mut answer = None;
    for key in keys {
        assert!(answer.is_none(), "a key came after the answer");
        answer = view.key(key);
    }
    answer
}

fn text(frame: &Frame) -> String {
    let lines: Vec<&str> = frame.lines.iter().map(|line| line.text.as_str()).collect();
    lines.join("\n")
}

fn shown(view: &impl View) -> String {
    text(&view.draw(SIZE))
}

/// The text of the lines in the error style.
fn errors(view: &impl View) -> String {
    let frame = view.draw(SIZE);
    let lines = frame.lines.iter();
    lines
        .filter(|line| line.style == Style::Error)
        .map(|line| line.text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

fn answer<'a>(answers: &'a Answers, key: &str) -> Option<&'a str> {
    answers.0.get(&key.parse().ok()?).map(String::as_str)
}

#[test]
fn a_burst_of_keys_that_ends_with_enter_fills_each_field_under_its_key() {
    let mut view = two_fields();

    let answers = press(&mut view, keys("AB-1234\n9876\n")).expect("the answers");

    assert_eq!(answers.0.len(), 2);
    assert_eq!(answer(&answers, "order_no"), Some("AB-1234"));
    assert_eq!(answer(&answers, "pin"), Some("9876"));
}

#[test]
fn the_prompt_shows_its_title_and_labels_and_masks_a_secret_field() {
    let mut view = two_fields();
    assert!(press(&mut view, keys("AB-1234\n9876")).is_none());

    let text = shown(&view);

    for part in ["Order\n", "Order number\n> AB-1234\n", "PIN\n> ****\n"] {
        assert!(text.contains(part), "{part:?} is not in:\n{text}");
    }
    assert!(!text.contains("9876"), "{text}");
    let frame = view.draw(SIZE);
    let (column, row) = frame.cursor.expect("a cursor");
    assert_eq!(column, "> ****".len());
    assert_eq!(frame.lines[row].text, "> ****");
}

#[test]
fn a_value_that_matches_the_pattern_only_in_part_is_refused_and_the_screen_says_why() {
    let mut view = two_fields();
    // `ABCD` matches the pattern, and the whole value does not.
    assert!(press(&mut view, keys("ABCD x\n")).is_none());

    assert_eq!(
        errors(&view),
        "The whole value must match the pattern [A-Z0-9-]{4,}"
    );
    // The refused field keeps the keys, so the technician can correct it.
    let answers = press(
        &mut view,
        [Key::Backspace, Key::Backspace]
            .into_iter()
            .chain(keys("\n1\n")),
    )
    .expect("the answers");
    assert_eq!(answer(&answers, "order_no"), Some("ABCD"));
}

#[test]
fn a_field_takes_max_len_characters_and_refuses_one_more() {
    let mut view = two_fields();
    assert!(press(&mut view, keys("ABCD-5678\n")).is_none());
    // The long scan is refused, not cut to a value that would pass.
    assert_eq!(
        errors(&view),
        "The value has 9 characters, and at most 8 are allowed."
    );

    // The refusal goes away with the next key.
    assert!(press(&mut view, [Key::Backspace]).is_none());
    assert_eq!(errors(&view), "");
    let answers = press(&mut view, keys("\n123456\n")).expect("the answers");
    assert_eq!(answer(&answers, "order_no"), Some("ABCD-567"));
    assert_eq!(answer(&answers, "pin"), Some("123456"));
}

#[test]
fn max_len_counts_characters_and_not_bytes() {
    let mut view = two_fields();
    let answers = press(
        &mut view,
        keys("ABCD\n\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\n"),
    );
    assert!(answers.is_some());
}

#[test]
fn the_last_enter_goes_back_to_a_field_that_was_left_with_a_bad_value() {
    let mut view = two_fields();
    // Tab leaves the first field with no check.
    assert!(press(&mut view, keys("AB\t1234\n")).is_none());
    assert!(!errors(&view).is_empty());

    let answers = press(&mut view, keys("CD\n\n")).expect("the answers");

    assert_eq!(answer(&answers, "order_no"), Some("ABCD"));
    assert_eq!(answer(&answers, "pin"), Some("1234"));
}

#[test]
fn an_answer_is_in_no_text_that_a_log_line_can_hold() {
    const PLAIN: &str = "PLAIN-9";
    const MASKED: &str = "MASK9";
    let mut log = Vec::new();
    let mut view = two_fields();
    for key in keys(&format!("{PLAIN}x\n")) {
        assert!(view.key(key).is_none());
        log.push(format!("{view:?}"));
    }
    log.push(errors(&view));
    assert!(view.key(Key::Backspace).is_none());
    assert!(press(&mut view, keys(&format!("\n{MASKED}{MASKED}\n"))).is_none());
    log.push(format!("{view:?} {}", errors(&view)));
    for _ in MASKED.chars() {
        assert!(view.key(Key::Backspace).is_none());
    }
    let answers = view.key(Key::Enter).expect("the answers");
    log.push(format!("{answers:?}"));
    assert_eq!(answer(&answers, "order_no"), Some(PLAIN));
    assert_eq!(answer(&answers, "pin"), Some(MASKED));

    let log = log.join("\n");
    assert!(log.contains("order_no"), "{log}");
    assert!(!log.contains(PLAIN) && !log.contains(MASKED), "{log}");
}

#[test]
fn a_value_longer_than_the_line_shows_its_end() {
    let mut view = prompt(
        r#"{ "id": "p", "title": "P", "field": [{ "key": "a", "label": "A", "max_len": 100 }] }"#,
    );
    assert!(press(&mut view, keys("0123456789")).is_none());

    let frame = view.draw(Size {
        columns: 8,
        rows: 10,
    });

    assert!(text(&frame).contains("> 56789\n"), "{}", text(&frame));
    assert_eq!(frame.cursor.map(|(column, _)| column), Some(7));
}

#[test]
fn the_list_returns_the_entry_that_the_keys_pick_and_scrolls_to_it() {
    let names: Vec<String> = (0..40).map(|n| format!("Sequence {n}")).collect();
    let mut view = ListView::new("Pick one".to_owned(), names.try_into().expect("entries"));
    assert!(shown(&view).contains("> Sequence 0\n  Sequence 1\n"));

    // Up at the top, and Down at the end, stay in the list.
    assert!(press(&mut view, [Key::Up]).is_none());
    assert!(press(&mut view, [Key::Down; 50]).is_none());
    assert!(press(&mut view, [Key::Up; 9]).is_none());

    let frame = view.draw(SIZE);
    let selected: Vec<&str> = frame
        .lines
        .iter()
        .filter(|line| line.style == Style::Selected)
        .map(|line| line.text.as_str())
        .collect();
    assert_eq!(selected, ["> Sequence 30"]);
    assert_eq!(view.key(Key::Enter), Some(30));
}

#[test]
fn the_message_shows_its_text_and_ends_on_a_key() {
    let mut view = MessageView {
        kind: MessageKind::Error,
        title: "No network".to_owned(),
        text: "No adapter has an address.\nCheck the cable, and the port of the switch that \
               it goes to."
            .to_owned(),
    };

    assert_eq!(
        errors(&view),
        "No adapter has an address. Check the cable, and the port of the switch that it goes to."
    );
    assert!(shown(&view).starts_with("No network\n"));
    assert_eq!(view.key(Key::Enter), Some(()));
}

#[test]
fn the_progress_view_shows_the_sequence_the_step_and_the_bar() {
    let mut view = ProgressView {
        sequence: "Windows 11 Pro".to_owned(),
        step: "Apply the image".to_owned(),
        done: 1,
        total: 2,
    };
    let text = shown(&view);
    assert!(text.starts_with("Windows 11 Pro\n"), "{text}");
    assert!(text.contains("Apply the image\n"), "{text}");
    let half = format!("[{}{}]  50%", "#".repeat(26), "-".repeat(27));
    assert!(text.contains(&half), "{text}");

    for (done, total, percent) in [(0, 0, "  0%"), (5, 2, "100%"), (u64::MAX, u64::MAX, "100%")] {
        (view.done, view.total) = (done, total);
        let text = shown(&view);
        assert!(text.contains(&format!("] {percent}")), "{text}");
    }
}

#[test]
fn every_view_stays_inside_a_screen_of_any_size() {
    let mut prompt = two_fields();
    assert!(press(&mut prompt, keys("a value that is too long\n")).is_none());
    let views: [&dyn View; 5] = [
        &prompt,
        &ListView::new(
            "Pick one of these".to_owned(),
            vec!["One".to_owned(), "Two".to_owned()]
                .try_into()
                .expect("entries"),
        ),
        &MessageView {
            kind: MessageKind::Notice,
            title: "Title\twith a control character".to_owned(),
            text: "A text with averyveryverylongword in it. ".repeat(20),
        },
        &ProgressView {
            sequence: "Windows 11 Pro".to_owned(),
            step: "Apply the image".to_owned(),
            done: 7,
            total: 9,
        },
        &StatusView {
            title: "Start".to_owned(),
            step: "Waiting for something".to_owned(),
            details: "One\r\nTwo".to_owned(),
            problems: vec!["A long problem. ".repeat(20)],
        },
    ];
    for columns in 0..30 {
        for rows in 0..15 {
            for view in views {
                let frame = view.draw(Size { columns, rows });
                assert!(frame.lines.len() <= rows);
                for line in &frame.lines {
                    assert!(line.text.chars().count() <= columns);
                    assert!(!line.text.contains(char::is_control));
                }
                if let Some((column, row)) = frame.cursor {
                    assert!(column < columns && row < frame.lines.len());
                }
            }
        }
    }
}

#[test]
fn a_stop_message_ends_only_on_r() {
    let message = MessageView {
        kind: MessageKind::Error,
        title: "Stopped".to_owned(),
        text: "It failed.".to_owned(),
    };
    for restart in ['r', 'R'] {
        let mut view = StopView(message.clone());
        assert!(text(&view.draw(SIZE)).contains("Press R to restart the PC."));
        let ignored = [Key::Enter, Key::Char('x'), Key::Tab, Key::Up];
        assert_eq!(press(&mut view, ignored), None);
        assert_eq!(press(&mut view, [Key::Char(restart)]), Some(()));
    }
}

#[test]
fn the_status_keeps_its_step_in_view_above_many_problems() {
    let view = StatusView {
        title: "Start".to_owned(),
        step: "Waiting".to_owned(),
        details: "Adapter one\nAdapter two".to_owned(),
        problems: (0..30).map(|n| format!("Problem {n}")).collect(),
    };
    let frame = view.draw(SIZE);
    let shown = text(&frame);
    for part in ["Start", "Waiting", "Adapter one", "Adapter two"] {
        assert!(shown.contains(part), "{shown}");
    }
    let problem = frame.lines.iter().find(|line| line.text == "Problem 0");
    assert!(problem.is_some_and(|line| line.style == Style::Error));
    assert!(frame.lines.len() <= SIZE.rows);
}
