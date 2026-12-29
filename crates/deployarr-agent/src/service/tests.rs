//! Tests of how the service's thread ends, with a fake in place of
//! `RegisterServiceCtrlHandlerExW` and `SetServiceStatus`. No Win32 call
//! fails for real.

use std::cell::RefCell;

use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_INVALID_HANDLE, NO_ERROR};
use windows::Win32::System::Services::{
    SERVICE_RUNNING, SERVICE_STATUS_CURRENT_STATE, SERVICE_STOPPED,
};

use super::{ERROR_SERVICE_SPECIFIC_ERROR, End, RUN_FAILED, StatusReport, UNREPORTED_EXIT, serve};

/// A [`StatusReport`] that records each report, and fails the registration
/// or the stopped report on request.
#[derive(Default)]
struct FakeStatus {
    fail_register: bool,
    fail_stopped: bool,
    reports: Vec<(SERVICE_STATUS_CURRENT_STATE, u32, u32)>,
}

impl StatusReport for FakeStatus {
    fn register(&mut self) -> windows::core::Result<()> {
        if self.fail_register {
            Err(ERROR_ACCESS_DENIED.into())
        } else {
            Ok(())
        }
    }

    fn report(
        &mut self,
        state: SERVICE_STATUS_CURRENT_STATE,
        exit: u32,
        specific: u32,
    ) -> windows::core::Result<()> {
        self.reports.push((state, exit, specific));
        if self.fail_stopped && state == SERVICE_STOPPED {
            Err(ERROR_INVALID_HANDLE.into())
        } else {
            Ok(())
        }
    }
}

#[test]
fn a_handler_that_does_not_register_ends_the_process_without_a_run() {
    let mut status = FakeStatus {
        fail_register: true,
        ..FakeStatus::default()
    };
    let mut ran = false;
    let end = serve(&mut status, || {
        ran = true;
        true
    });
    assert_eq!(end, End::Exit(1));
    assert_eq!(UNREPORTED_EXIT, 1);
    assert!(!ran, "the deployment ran without a control handler");
    assert!(status.reports.is_empty());
}

/// The service reports the running state before its run starts, so the service
/// control manager sees a running service while the run waits for Windows
/// Setup.
#[test]
fn the_running_state_is_reported_before_the_run_starts() {
    struct SharedStatus<'a>(&'a RefCell<Vec<SERVICE_STATUS_CURRENT_STATE>>);

    impl StatusReport for SharedStatus<'_> {
        fn register(&mut self) -> windows::core::Result<()> {
            Ok(())
        }

        fn report(
            &mut self,
            state: SERVICE_STATUS_CURRENT_STATE,
            _exit: u32,
            _specific: u32,
        ) -> windows::core::Result<()> {
            self.0.borrow_mut().push(state);
            Ok(())
        }
    }

    let reports = RefCell::new(Vec::new());
    serve(&mut SharedStatus(&reports), || {
        assert_eq!(*reports.borrow(), [SERVICE_RUNNING]);
        true
    });
    assert_eq!(*reports.borrow(), [SERVICE_RUNNING, SERVICE_STOPPED]);
}

#[test]
fn a_failed_stopped_report_ends_the_process_after_each_kind_of_run() {
    for finished in [true, false] {
        let mut status = FakeStatus {
            fail_stopped: true,
            ..FakeStatus::default()
        };
        let end = serve(&mut status, || finished);
        assert_eq!(end, End::Exit(1), "finished: {finished}");
        assert_eq!(
            status.reports.last().map(|report| report.0),
            Some(SERVICE_STOPPED)
        );
    }
}

#[test]
fn a_finished_run_reports_stopped_with_no_error_and_returns() {
    let mut status = FakeStatus::default();
    let end = serve(&mut status, || true);
    assert_eq!(end, End::Return);
    assert_eq!(
        status.reports,
        [
            (SERVICE_RUNNING, NO_ERROR.0, 0),
            (SERVICE_STOPPED, NO_ERROR.0, 0),
        ]
    );
}

#[test]
fn a_failed_run_reports_the_specific_exit_code_and_returns() {
    let mut status = FakeStatus::default();
    let end = serve(&mut status, || false);
    assert_eq!(end, End::Return);
    assert_eq!(
        status.reports,
        [
            (SERVICE_RUNNING, NO_ERROR.0, 0),
            (SERVICE_STOPPED, ERROR_SERVICE_SPECIFIC_ERROR, RUN_FAILED),
        ]
    );
}
