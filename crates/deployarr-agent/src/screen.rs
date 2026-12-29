//! The console screen that a technician sees in WinPE.
//!
//! The views in this module are a model. A view draws itself into a
//! [`Frame`], and a view that waits for the technician is an [`Ask`], which
//! takes one [`Key`] at a time. No view calls a console function, so the
//! model builds and its tests run on every platform. On Windows,
//! `console::Screen` puts the frames on the console and reads the keys.
//!
//! `docs/architecture/agent.md#agent` holds the rules. A typed answer is
//! never written to a log or an error, so [`Key`], [`Line`], and [`Frame`]
//! have no `Debug`, and the `Debug` text of [`PromptView`] and [`Answers`]
//! leaves the answers out.

#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
pub mod console;

use std::collections::BTreeMap;
use std::fmt;
use std::ops::Range;

use deployarr_core::form::FieldKey;
use deployarr_core::non_empty::NonEmpty;
use deployarr_core::prompt::{PromptField, PromptSpec};

/// A key that a view takes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// A key that types this character, which is not a control character.
    Char(char),
    Enter,
    Backspace,
    Tab,
    Up,
    Down,
}

/// The size of the screen in character cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub columns: usize,
    pub rows: usize,
}

/// What a line of a [`Frame`] is, which gives it its colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Plain,
    Title,
    /// The entry of a list that Enter picks.
    Selected,
    Error,
}

/// One row of the screen.
#[derive(Clone, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    pub style: Style,
}

/// What a view draws: the rows from the top of the screen on, never more or
/// longer than the [`Size`] that the view got.
#[derive(Clone, PartialEq, Eq)]
pub struct Frame {
    pub lines: Vec<Line>,
    /// The column and the row of the text cursor, on a view with an input
    /// line.
    pub cursor: Option<(usize, usize)>,
}

/// Something that the screen can show.
pub trait View {
    fn draw(&self, size: Size) -> Frame;
}

/// A view that waits for the technician.
pub trait Ask: View {
    type Answer;

    /// Takes one key, and returns the answer when the key completes it.
    fn key(&mut self, key: Key) -> Option<Self::Answer>;
}

/// The deployment's sequence, the current step, and a progress bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgressView {
    pub sequence: String,
    pub step: String,
    /// How much of `total` is done, such as the bytes of a download.
    pub done: u64,
    pub total: u64,
}

impl View for ProgressView {
    fn draw(&self, size: Size) -> Frame {
        let mut body = wrap(&self.step, size.columns, Style::Plain);
        body.push(blank());
        body.push(plain(bar(self.done, self.total, size.columns)));
        layout(size, &self.sequence, body, 0..0, Vec::new(), None)
    }
}

/// A bar such as `[#####-----]  50%`, at most `columns` wide.
fn bar(done: u64, total: u64, columns: usize) -> String {
    /// The brackets and the text after them.
    const REST: usize = "[] 100%".len();
    let done = u128::from(done.min(total));
    let total = u128::from(total.max(1));
    let width = columns.saturating_sub(REST).min(60);
    let filled = usize::try_from(done * width as u128 / total).unwrap_or(width);
    let percent = done * 100 / total;
    format!(
        "[{}{}] {percent:>3}%",
        "#".repeat(filled),
        "-".repeat(width - filled)
    )
}

/// What a [`MessageView`] tells the technician.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageKind {
    Notice,
    Error,
}

/// An error or a notice that stays until the technician presses a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageView {
    pub kind: MessageKind,
    pub title: String,
    pub text: String,
}

impl MessageView {
    /// The message with `footer` at the bottom of the screen.
    fn draw_with(&self, size: Size, footer: &str) -> Frame {
        let style = match self.kind {
            MessageKind::Notice => Style::Plain,
            MessageKind::Error => Style::Error,
        };
        let footer = wrap(footer, size.columns, Style::Plain);
        let body = wrap(&self.text, size.columns, style);
        layout(size, &self.title, body, 0..0, footer, None)
    }
}

impl View for MessageView {
    fn draw(&self, size: Size) -> Frame {
        self.draw_with(size, "Press Enter to go on.")
    }
}

impl Ask for MessageView {
    type Answer = ();

    fn key(&mut self, _key: Key) -> Option<()> {
        Some(())
    }
}

/// The message at which the agent stops, such as a fatal error. It stays
/// until the technician asks for a restart with the R key. No other key ends
/// it, so an Enter that comes too late does not restart the PC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopView(pub MessageView);

impl View for StopView {
    fn draw(&self, size: Size) -> Frame {
        self.0.draw_with(size, "Press R to restart the PC.")
    }
}

impl Ask for StopView {
    type Answer = ();

    fn key(&mut self, key: Key) -> Option<()> {
        matches!(key, Key::Char('r' | 'R')).then_some(())
    }
}

/// What the agent does while no sequence runs, such as when WinPE starts,
/// with the problems that it met so far. The step comes first, so a long list
/// of problems cannot push it off the screen.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StatusView {
    pub title: String,
    pub step: String,
    /// More about the step, such as the network adapters.
    pub details: String,
    pub problems: Vec<String>,
}

impl View for StatusView {
    fn draw(&self, size: Size) -> Frame {
        let mut body = wrap(&self.step, size.columns, Style::Plain);
        body.push(blank());
        body.extend(wrap(&self.details, size.columns, Style::Plain));
        for problem in &self.problems {
            body.push(blank());
            body.extend(wrap(problem, size.columns, Style::Error));
        }
        layout(size, &self.title, body, 0..0, Vec::new(), None)
    }
}

/// Named entries, one of which the technician picks with Up, Down, and
/// Enter. The answer is the entry's index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListView {
    title: String,
    entries: NonEmpty<String>,
    selected: usize,
}

impl ListView {
    pub fn new(title: String, entries: NonEmpty<String>) -> Self {
        Self {
            title,
            entries,
            selected: 0,
        }
    }
}

impl View for ListView {
    fn draw(&self, size: Size) -> Frame {
        let entry = |(index, name): (usize, &String)| {
            let (mark, style) = if index == self.selected {
                ("> ", Style::Selected)
            } else {
                ("  ", Style::Plain)
            };
            Line {
                text: format!("{mark}{name}"),
                style,
            }
        };
        let body = self.entries.iter().enumerate().map(entry).collect();
        let footer = vec![plain("Up and Down select an entry. Enter picks it.")];
        let focus = self.selected..self.selected + 1;
        layout(size, &self.title, body, focus, footer, None)
    }
}

impl Ask for ListView {
    type Answer = usize;

    fn key(&mut self, key: Key) -> Option<usize> {
        match key {
            Key::Up => self.selected = self.selected.saturating_sub(1),
            Key::Down => self.selected = (self.selected + 1).min(self.entries.len() - 1),
            Key::Enter => return Some(self.selected),
            Key::Char(_) | Key::Backspace | Key::Tab => {}
        }
        None
    }
}

/// The typed answers of a prompt, each under its field's key. Its `Debug`
/// text holds the keys only.
#[derive(Clone, PartialEq, Eq)]
pub struct Answers(pub BTreeMap<FieldKey, String>);

impl fmt::Debug for Answers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Answers ")?;
        f.debug_set().entries(self.0.keys()).finish()
    }
}

/// Any [`PromptSpec`], with an input line for each field.
///
/// Enter checks the field and goes to the next one, and on the last field it
/// completes the prompt. A barcode scanner types fast and ends with Enter,
/// so one scan fills one field. Tab, Up, and Down change the field with no
/// check, and the last Enter checks every field again.
#[derive(Clone)]
pub struct PromptView {
    spec: PromptSpec,
    /// What is typed so far, one text for each field of `spec`.
    typed: Vec<String>,
    /// The field that takes the keys.
    current: usize,
    /// Why the value of `current` was refused.
    refusal: Option<String>,
}

impl PromptView {
    pub fn new(spec: PromptSpec) -> Self {
        let typed = vec![String::new(); spec.fields().len()];
        Self {
            spec,
            typed,
            current: 0,
            refusal: None,
        }
    }

    /// The answers, or the first field whose value is refused and why.
    fn finish(&self) -> Result<Answers, (usize, String)> {
        let fields = self.spec.fields().iter().zip(&self.typed);
        for (index, (field, value)) in fields.clone().enumerate() {
            check(field, value).map_err(|refusal| (index, refusal))?;
        }
        Ok(Answers(
            fields
                .map(|(field, value)| (field.key.clone(), value.clone()))
                .collect(),
        ))
    }

    fn go_to(&mut self, field: usize) {
        self.current = field;
        self.refusal = None;
    }
}

/// Why `field` refuses `value`. The text never holds the value.
fn check(field: &PromptField, value: &str) -> Result<(), String> {
    let count = value.chars().count();
    let max = field.max_len.get();
    if count > max as usize {
        return Err(format!(
            "The value has {count} characters, and at most {max} are allowed."
        ));
    }
    match &field.pattern {
        Some(pattern) if !pattern.is_match(value) => Err(format!(
            "The whole value must match the pattern {}",
            pattern.as_str()
        )),
        _ => Ok(()),
    }
}

impl fmt::Debug for PromptView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PromptView")
            .field("spec", &self.spec)
            .field("current", &self.current)
            .finish_non_exhaustive()
    }
}

impl View for PromptView {
    fn draw(&self, size: Size) -> Frame {
        /// What starts an input line.
        const MARK: &str = "> ";
        let mut body = Vec::new();
        let mut focus = 0..0;
        let mut cursor = None;
        for (index, (field, value)) in self.spec.fields().iter().zip(&self.typed).enumerate() {
            let start = body.len();
            body.extend(wrap(&field.label, size.columns, Style::Plain));
            // The end of a value that is longer than the line stays in view,
            // with a free cell for the cursor.
            let count = value.chars().count();
            let shown = count.min(size.columns.saturating_sub(MARK.len() + 1));
            let text: String = if field.secret {
                "*".repeat(shown)
            } else {
                value.chars().skip(count - shown).collect()
            };
            if index == self.current {
                cursor = Some((MARK.len() + shown, body.len()));
            }
            body.push(plain(format!("{MARK}{text}")));
            if index == self.current {
                if let Some(refusal) = &self.refusal {
                    body.extend(wrap(refusal, size.columns, Style::Error));
                }
                focus = start..body.len();
            }
            body.push(blank());
        }
        let hint = if self.typed.len() > 1 {
            "Enter goes to the next field, and ends the prompt on the last one. \
             Up and Down change the field."
        } else {
            "Enter ends the prompt."
        };
        let footer = wrap(hint, size.columns, Style::Plain);
        layout(size, self.spec.title(), body, focus, footer, cursor)
    }
}

impl Ask for PromptView {
    type Answer = Answers;

    fn key(&mut self, key: Key) -> Option<Answers> {
        let last = self.typed.len() - 1;
        match key {
            Key::Char(typed) => {
                self.typed[self.current].push(typed);
                self.refusal = None;
            }
            Key::Backspace => {
                self.typed[self.current].pop();
                self.refusal = None;
            }
            Key::Tab | Key::Down => self.go_to((self.current + 1).min(last)),
            Key::Up => self.go_to(self.current.saturating_sub(1)),
            Key::Enter if self.current < last => {
                let field = &self.spec.fields()[self.current];
                match check(field, &self.typed[self.current]) {
                    Ok(()) => self.go_to(self.current + 1),
                    Err(refusal) => self.refusal = Some(refusal),
                }
            }
            Key::Enter => match self.finish() {
                Ok(answers) => return Some(answers),
                Err((field, refusal)) => {
                    self.current = field;
                    self.refusal = Some(refusal);
                }
            },
        }
        None
    }
}

fn plain(text: impl Into<String>) -> Line {
    Line {
        text: text.into(),
        style: Style::Plain,
    }
}

fn blank() -> Line {
    plain("")
}

/// `text` as lines of at most `columns` characters, broken at spaces where
/// it can be.
fn wrap(text: &str, columns: usize, style: Style) -> Vec<Line> {
    let columns = columns.max(1);
    let mut lines = Vec::new();
    for paragraph in text.lines() {
        let mut line = String::new();
        let mut length = 0;
        for word in paragraph.split(' ') {
            let mut word: Vec<char> = word.chars().collect();
            if length > 0 && length + 1 + word.len() > columns {
                lines.push(std::mem::take(&mut line));
                length = 0;
            } else if length > 0 {
                line.push(' ');
                length += 1;
            }
            while word.len() > columns {
                lines.push(word.drain(..columns).collect());
            }
            length += word.len();
            line.extend(word);
        }
        lines.push(line);
    }
    lines.into_iter().map(|text| Line { text, style }).collect()
}

/// The frame with `title` at the top, `footer` at the bottom, and `body`
/// between them. A body that is too long scrolls, so that the lines of
/// `focus` are in view. `cursor` is a column and a line of the body.
fn layout(
    size: Size,
    title: &str,
    body: Vec<Line>,
    focus: Range<usize>,
    footer: Vec<Line>,
    cursor: Option<(usize, usize)>,
) -> Frame {
    let mut lines = vec![
        Line {
            text: title.to_owned(),
            style: Style::Title,
        },
        blank(),
    ];
    let top = lines.len();
    // One more line keeps the footer apart from the body.
    let height = size.rows.saturating_sub(top + footer.len() + 1);
    let first = focus.end.saturating_sub(height).min(focus.start);
    lines.extend(body.into_iter().skip(first).take(height));
    lines.resize(top + height + 1, blank());
    lines.extend(footer);
    lines.truncate(size.rows);
    for line in &mut lines {
        // A control character in a text from the server would move the
        // cursor or draw a symbol of the font.
        line.text = line
            .text
            .chars()
            .take(size.columns)
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
    }
    Frame {
        lines,
        cursor: cursor
            .and_then(|(column, line)| Some((column, line.checked_sub(first)? + top)))
            .filter(|(column, row)| *column < size.columns && *row < size.rows),
    }
}

#[cfg(test)]
mod tests;
