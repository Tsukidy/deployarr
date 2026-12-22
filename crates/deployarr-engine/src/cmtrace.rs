use std::borrow::Cow;
use std::fmt::Write as _;
use std::io;

use time::OffsetDateTime;

use crate::event::{Event, EventSink, Severity, StepEnd};

/// An [`EventSink`] that writes each event as one line in the CMTrace line
/// format, so admins can read the log with CMTrace.
///
/// A line looks like this, with `\r\n` at its end:
///
/// ```text
/// <![LOG[Step 0000… succeeded]LOG]!><time="05:06:07.089+480" date="03-04-2026" component="deployarr" context="" type="1" thread="42" file="">
/// ```
///
/// `time` is the clock's time of day with milliseconds, then the bias in
/// minutes that turns it into UTC, as Windows gives a time zone's bias: `+480`
/// for UTC-08:00 and `-120` for UTC+02:00. `type` is 1 for information, 2 for
/// a warning, and 3 for an error.
///
/// CMTrace ends a line's message at the first `]LOG]!>`, and the format has
/// no escape. So the writer puts a space inside each `]LOG]!>` in the text,
/// as `]LOG] !>`, and the message ends only where the writer ends it.
///
/// The events reach the writer already redacted. It writes each line with one
/// `write_all` call. After a write fails, it writes nothing more and keeps the
/// error for [`CmTrace::error`].
pub struct CmTrace<W, C> {
    out: W,
    component: String,
    thread: u32,
    clock: C,
    error: Option<io::Error>,
}

impl<W, C> CmTrace<W, C>
where
    W: io::Write,
    C: FnMut() -> OffsetDateTime,
{
    /// A writer to `out`. Each line names `component` and `thread`, and takes
    /// its time from `clock`.
    pub fn new(out: W, component: impl Into<String>, thread: u32, clock: C) -> Self {
        Self {
            out,
            component: component.into(),
            thread,
            clock,
            error: None,
        }
    }

    /// The error of the write that failed, if one did.
    pub fn error(&self) -> Option<&io::Error> {
        self.error.as_ref()
    }

    /// The writer that the lines went to.
    pub fn into_inner(self) -> W {
        self.out
    }

    /// Writes a line that no event carries, such as the agent's own message
    /// that a run stopped. The writer does not redact `text`, so the caller
    /// passes text that holds no secret.
    pub fn note(&mut self, severity: Severity, text: &str) {
        self.write_line(severity, text);
    }

    /// Writes one line, unless a write already failed.
    fn write_line(&mut self, severity: Severity, text: &str) {
        if self.error.is_some() {
            return;
        }
        let line = self.line(severity, text);
        if let Err(error) = self.out.write_all(line.as_bytes()) {
            self.error = Some(error);
        }
    }

    fn line(&mut self, severity: Severity, text: &str) -> String {
        let at = (self.clock)();
        let bias = -i32::from(at.offset().whole_minutes());
        let sign = if bias < 0 { '-' } else { '+' };
        let kind = match severity {
            Severity::Info => 1,
            Severity::Warning => 2,
            Severity::Error => 3,
        };
        let text = neutralize(text);
        let mut line = String::new();
        // Writing to a `String` cannot fail.
        let _ = write!(
            line,
            "<![LOG[{text}]LOG]!><time=\"{:02}:{:02}:{:02}.{:03}{sign}{:03}\" date=\"{:02}-{:02}-{:04}\" component=\"{}\" context=\"\" type=\"{kind}\" thread=\"{}\" file=\"\">\r\n",
            at.hour(),
            at.minute(),
            at.second(),
            at.millisecond(),
            bias.unsigned_abs(),
            u8::from(at.month()),
            at.day(),
            at.year(),
            self.component,
            self.thread,
        );
        line
    }
}

impl<W, C> EventSink for CmTrace<W, C>
where
    W: io::Write,
    C: FnMut() -> OffsetDateTime,
{
    fn event(&mut self, event: &Event) {
        if self.error.is_some() {
            return;
        }
        let (severity, text) = describe(event);
        self.write_line(severity, &text);
    }
}

/// The end of a line's message in the CMTrace format.
const END: &str = "]LOG]!>";

/// `text` with a space inside each [`END`], so that no `END` remains.
///
/// No proper prefix of `END` is also its suffix, so two `END`s never overlap,
/// and `replace` finds every one. The space splits each, and the text between
/// two spaces holds no `END`, so the result holds none.
fn neutralize(text: &str) -> Cow<'_, str> {
    if text.contains(END) {
        Cow::Owned(text.replace(END, "]LOG] !>"))
    } else {
        Cow::Borrowed(text)
    }
}

/// The severity and message of an event's line.
fn describe(event: &Event) -> (Severity, String) {
    match event {
        Event::StepStart {
            node,
            kind,
            templates,
        } => {
            let mut text = format!("Step {} starts {kind:?}", node.0);
            for (i, template) in templates.iter().enumerate() {
                text.push_str(if i == 0 { ": " } else { ", " });
                let _ = write!(text, "`{template}`");
            }
            (Severity::Info, text)
        }
        Event::StepEnd { node, end } => {
            let node = node.0;
            match end {
                StepEnd::Succeeded => (Severity::Info, format!("Step {node} succeeded")),
                StepEnd::Failed { reason } => {
                    (Severity::Error, format!("Step {node} failed: {reason}"))
                }
                StepEnd::Reboot { rerun: false } => (
                    Severity::Info,
                    format!("Step {node} succeeded and asks for a reboot"),
                ),
                StepEnd::Reboot { rerun: true } => (
                    Severity::Info,
                    format!("Step {node} asks for a reboot and runs again after it"),
                ),
            }
        }
        Event::Log {
            node,
            severity,
            text,
        } => (*severity, format!("Node {}: {text}", node.0)),
    }
}
