//! The PC's clock in the text of a TLS error. A PC whose clock is wrong
//! refuses a good server certificate, and nothing else in the error says so.

use std::error::Error;
use std::io;

use rustls::CertificateError;
use time::OffsetDateTime;

use crate::deployment::local_now;

/// The text of `error`. When the server's certificate is not valid yet, or no
/// longer valid, the text also gives the time that the PC's clock shows.
pub(crate) fn explain(error: &ureq::Error) -> String {
    match tls_error(error) {
        Some(rustls::Error::InvalidCertificate(
            CertificateError::NotValidYet
            | CertificateError::NotValidYetContext { .. }
            | CertificateError::Expired
            | CertificateError::ExpiredContext { .. },
        )) => format!(
            "{error}. The PC's clock shows {}. If that time is wrong, set the clock and try again.",
            clock_text(local_now())
        ),
        _ => error.to_string(),
    }
}

/// The TLS library's error in `error`, which can be inside I/O errors.
fn tls_error(error: &ureq::Error) -> Option<&rustls::Error> {
    let mut inner: &(dyn Error + 'static) = match error {
        ureq::Error::Rustls(error) => return Some(error),
        ureq::Error::Io(error) => error.get_ref()?,
        _ => return None,
    };
    loop {
        if let Some(error) = inner.downcast_ref() {
            return Some(error);
        }
        inner = inner.downcast_ref::<io::Error>()?.get_ref()?;
    }
}

/// `at` as `2026-12-29 06:05:04 (UTC-08:00)`.
fn clock_text(at: OffsetDateTime) -> String {
    let offset = at.offset().whole_minutes();
    let sign = if offset < 0 { '-' } else { '+' };
    let offset = offset.unsigned_abs();
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} (UTC{sign}{:02}:{:02})",
        at.year(),
        u8::from(at.month()),
        at.day(),
        at.hour(),
        at.minute(),
        at.second(),
        offset / 60,
        offset % 60
    )
}

#[cfg(test)]
mod tests {
    use time::{OffsetDateTime, UtcOffset};

    use super::clock_text;

    #[test]
    fn the_clock_shows_local_time_with_its_offset() {
        let at = OffsetDateTime::from_unix_timestamp(1_798_553_104).expect("a time");
        assert_eq!(clock_text(at), "2026-12-29 14:05:04 (UTC+00:00)");
        for (hours, minutes, text) in [
            (-8, 0, "2026-12-29 06:05:04 (UTC-08:00)"),
            (5, 30, "2026-12-29 19:35:04 (UTC+05:30)"),
        ] {
            let offset = UtcOffset::from_hms(hours, minutes, 0).expect("an offset");
            assert_eq!(clock_text(at.to_offset(offset)), text);
        }
    }
}
