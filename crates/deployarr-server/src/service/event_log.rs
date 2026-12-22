//! Writes the service's log to the Windows Event Log.
//!
//! A process that the service control manager starts has no standard error,
//! so the `service` command sends its log here. Each log line becomes one
//! entry in the Application log under the source [`SOURCE`], with the event
//! ID [`EVENT_ID`]. An `ERROR` line becomes an error entry, a `WARN` line a
//! warning entry, and every lower level an information entry.
//!
//! No install step registers the source with a message file yet. That comes
//! with the M9 installers. Until then Event Viewer shows a "description
//! cannot be found" note on each entry, and the entry still holds the log
//! line's text. A failure to open or write the Event Log drops the line and
//! never stops the server.

use std::io;
use std::ptr;

use tracing::{Level, Metadata};
use tracing_subscriber::fmt::MakeWriter;
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::EventLog::{
    DeregisterEventSource, EVENTLOG_ERROR_TYPE, EVENTLOG_INFORMATION_TYPE, EVENTLOG_WARNING_TYPE,
    REPORT_EVENT_TYPE, RegisterEventSourceW, ReportEventW,
};

/// The event source that the service's entries carry. It is the service's
/// name.
pub const SOURCE: &str = super::NAME;

/// The event ID of every entry.
pub const EVENT_ID: u32 = 1;

/// The most UTF-16 code units that `ReportEventW` takes in one string.
const MAX_TEXT: usize = 31_839;

/// The Event Log as a `tracing_subscriber` writer. Each log line that the
/// `fmt` layer writes becomes one entry.
pub struct EventLog {
    /// The handle that `RegisterEventSourceW` returned, or null when it
    /// failed.
    handle: HANDLE,
}

// SAFETY: the handle is an event log handle, which any thread may pass to
// `ReportEventW`. The struct never hands out the handle.
unsafe impl Send for EventLog {}
// SAFETY: as for `Send`. `ReportEventW` takes the handle by value and does
// not change it.
unsafe impl Sync for EventLog {}

impl EventLog {
    /// Opens the Event Log under [`SOURCE`]. It works when no install step
    /// registered the source, and then writes to the Application log. When
    /// the open fails, the writer drops every line.
    pub fn open() -> Self {
        let source: Vec<u16> = SOURCE.encode_utf16().chain([0]).collect();
        // SAFETY: a null server name means the local computer, and `source`
        // is a NUL-terminated UTF-16 string that outlives the call.
        let handle = unsafe { RegisterEventSourceW(ptr::null(), source.as_ptr()) };
        Self { handle }
    }

    /// An entry of type `kind`, which the log line fills.
    fn make_entry(&self, kind: REPORT_EVENT_TYPE) -> Entry<'_> {
        Entry {
            log: self,
            kind,
            line: Vec::new(),
        }
    }

    /// Writes one entry of type `kind` that holds `line`. A failure drops
    /// the entry.
    fn report(&self, kind: REPORT_EVENT_TYPE, line: &[u8]) {
        if self.handle.is_null() {
            return;
        }
        let text = entry_text(line);
        let strings = [text.as_ptr()];
        // SAFETY: the handle is open, `strings` holds one NUL-terminated
        // UTF-16 string, and both outlive the call. A null SID and no raw
        // data are allowed.
        unsafe {
            ReportEventW(
                self.handle,
                kind,
                0,
                EVENT_ID,
                ptr::null_mut(),
                1,
                0,
                strings.as_ptr(),
                ptr::null(),
            );
        }
    }
}

impl Drop for EventLog {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: the handle is open, and nothing uses it after this.
            unsafe { DeregisterEventSource(self.handle) };
        }
    }
}

impl<'a> MakeWriter<'a> for EventLog {
    type Writer = Entry<'a>;

    fn make_writer(&'a self) -> Self::Writer {
        self.make_entry(EVENTLOG_INFORMATION_TYPE)
    }

    fn make_writer_for(&'a self, meta: &Metadata<'_>) -> Self::Writer {
        self.make_entry(entry_type(*meta.level()))
    }
}

/// One entry. It collects what the `fmt` layer writes, and writes it to the
/// Event Log when it is dropped.
pub struct Entry<'a> {
    log: &'a EventLog,
    kind: REPORT_EVENT_TYPE,
    line: Vec<u8>,
}

impl io::Write for Entry<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.line.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for Entry<'_> {
    fn drop(&mut self) {
        self.log.report(self.kind, &self.line);
    }
}

/// The entry type for a line at `level`.
fn entry_type(level: Level) -> REPORT_EVENT_TYPE {
    match level {
        Level::ERROR => EVENTLOG_ERROR_TYPE,
        Level::WARN => EVENTLOG_WARNING_TYPE,
        _ => EVENTLOG_INFORMATION_TYPE,
    }
}

/// The entry's text for `line`, as a NUL-terminated UTF-16 string. It drops
/// the surrounding white space and the line's final newline, replaces each
/// NUL, which would end the string early, and cuts the text to the length
/// that `ReportEventW` takes.
fn entry_text(line: &[u8]) -> Vec<u16> {
    let line = String::from_utf8_lossy(line);
    let mut text: Vec<u16> = line
        .trim()
        .replace('\0', "\u{FFFD}")
        .encode_utf16()
        .collect();
    if text.len() > MAX_TEXT {
        text.truncate(MAX_TEXT);
        // Keep no half of a surrogate pair.
        if text
            .last()
            .is_some_and(|unit| (0xD800..0xDC00).contains(unit))
        {
            text.pop();
        }
    }
    text.push(0);
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_map_to_entry_types() {
        assert_eq!(entry_type(Level::ERROR), EVENTLOG_ERROR_TYPE);
        assert_eq!(entry_type(Level::WARN), EVENTLOG_WARNING_TYPE);
        assert_eq!(entry_type(Level::INFO), EVENTLOG_INFORMATION_TYPE);
        assert_eq!(entry_type(Level::DEBUG), EVENTLOG_INFORMATION_TYPE);
        assert_eq!(entry_type(Level::TRACE), EVENTLOG_INFORMATION_TYPE);
    }

    #[test]
    fn the_text_drops_the_newline_and_ends_with_nul() {
        let expected: Vec<u16> = "INFO deployarr_server: stopped"
            .encode_utf16()
            .chain([0])
            .collect();
        assert_eq!(entry_text(b" INFO deployarr_server: stopped\n"), expected);
    }

    #[test]
    fn a_nul_in_the_line_does_not_end_the_text() {
        let text = entry_text(b"a\0b");
        assert_eq!(text, [u16::from(b'a'), 0xFFFD, u16::from(b'b'), 0]);
    }

    #[test]
    fn a_long_line_is_cut_to_the_limit() {
        let text = entry_text("x".repeat(MAX_TEXT + 10).as_bytes());
        assert_eq!(text.len(), MAX_TEXT + 1);
        assert_eq!(text.last(), Some(&0));
    }

    #[test]
    fn a_cut_keeps_no_half_of_a_surrogate_pair() {
        // U+1F600 is two UTF-16 code units, so the limit falls between them.
        let line = format!("{}\u{1F600}", "x".repeat(MAX_TEXT - 1));
        let text = entry_text(line.as_bytes());
        assert_eq!(text.len(), MAX_TEXT);
        assert_eq!(text[MAX_TEXT - 2], u16::from(b'x'));
        assert_eq!(text.last(), Some(&0));
    }
}
