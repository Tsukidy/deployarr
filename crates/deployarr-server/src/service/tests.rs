//! Tests of how the service's thread ends after it stores the outcome, with
//! a closure in place of the stopped report. No Win32 call fails for real.

use super::{End, UNREPORTED_EXIT, report_stopped};

#[test]
fn the_unreported_exit_code_is_1() {
    assert_eq!(UNREPORTED_EXIT, 1);
}

#[test]
fn no_status_handle_ends_the_process_without_a_report() {
    let mut reported = false;
    let end = report_stopped(None::<()>, |()| {
        reported = true;
        Ok(())
    });
    assert_eq!(end, End::Exit(1));
    assert!(!reported, "the thread reported without a status handle");
}

#[test]
fn a_failed_stopped_report_ends_the_process() {
    let end = report_stopped(Some(()), |()| {
        Err(anyhow::anyhow!("report the service state Stopped"))
    });
    assert_eq!(end, End::Exit(1));
}

#[test]
fn a_stopped_report_that_succeeds_returns() {
    let mut reported = false;
    let end = report_stopped(Some(()), |()| {
        reported = true;
        Ok(())
    });
    assert_eq!(end, End::Return);
    assert!(reported);
}
