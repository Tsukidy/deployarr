use deployarr_core::action::ActionKind;
use deployarr_core::sequence::NodeId;
use deployarr_core::store::{Redactor, Vars};

/// Something that happened in a run, for the log and the server.
///
/// The engine passes every event through the redactor that
/// [`Vars::redactor`](deployarr_core::store::Vars::redactor) gives before an
/// [`EventSink`] sees it, so no event holds a secret value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A step whose condition holds starts.
    ///
    /// Within one run, a `StepStart` can come with no [`Event::StepEnd`]
    /// when the run stops with [`Stop::SaveFailed`](crate::Stop::SaveFailed)
    /// or the process dies before the step's result. The next run then starts
    /// the step again, with a second `StepStart`, or, when the state file
    /// marks the step in flight, ends it as an interrupted step. A consumer,
    /// such as the UI's step list, pairs a step's events by node across runs,
    /// and treats a second `StepStart` for a node as the same step starting
    /// again.
    StepStart {
        node: NodeId,
        kind: ActionKind,
        /// The step's templates before substitution, as MDT's engine logs
        /// them, in the order the action declares them: a `RunCommand`'s
        /// command and working folder, a `RunPowerShell`'s arguments, or a
        /// `SetVariable`'s value.
        templates: Vec<String>,
    },
    /// A step ends.
    ///
    /// Within one run, a `StepEnd` can come with no [`Event::StepStart`] in
    /// two cases:
    ///
    /// - A step whose condition fails to evaluate ends without a start.
    /// - A step that a crash interrupted in an earlier run, and that does not
    ///   run again, ends with no start in this run, because the earlier run
    ///   emitted its `StepStart`. This happens when an interrupted
    ///   `RunCommand` or `RunPowerShell` without `rerun_if_interrupted`
    ///   fails, and when the folder that an interrupted step left cannot be
    ///   deleted.
    StepEnd { node: NodeId, end: StepEnd },
    /// A line of text about a step or a group.
    Log {
        node: NodeId,
        severity: Severity,
        text: String,
    },
}

/// How a step ended, as an [`Event::StepEnd`] reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepEnd {
    Succeeded,
    /// The step failed. `reason` is the failure's message.
    Failed {
        reason: String,
    },
    /// The step asked for a reboot. With `rerun` false the step succeeded.
    /// With `rerun` true it runs again after the reboot.
    Reboot {
        rerun: bool,
    },
}

/// How serious a log line is. These are CMTrace's line types 1, 2, and 3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Info,
    Warning,
    Error,
}

/// Receives a run's events, already redacted.
///
/// [`crate::CmTrace`] writes them as CMTrace log lines. A `Vec<Event>` keeps
/// them in memory.
pub trait EventSink {
    fn event(&mut self, event: &Event);
}

impl EventSink for Vec<Event> {
    fn event(&mut self, event: &Event) {
        self.push(event.clone());
    }
}

impl Event {
    /// The event with every text in it redacted.
    fn redacted(self, redactor: &Redactor) -> Self {
        let redact = |text: String| redactor.redact(&text).into_owned();
        match self {
            Self::StepStart {
                node,
                kind,
                templates,
            } => Self::StepStart {
                node,
                kind,
                templates: templates.into_iter().map(redact).collect(),
            },
            Self::StepEnd {
                node,
                end: StepEnd::Failed { reason },
            } => Self::StepEnd {
                node,
                end: StepEnd::Failed {
                    reason: redact(reason),
                },
            },
            Self::StepEnd { .. } => self,
            Self::Log {
                node,
                severity,
                text,
            } => Self::Log {
                node,
                severity,
                text: redact(text),
            },
        }
    }
}

/// Redacts `event` with the secrets that `vars` holds and has held, and hands
/// it to `sink`.
pub(crate) fn emit(sink: &mut dyn EventSink, vars: &Vars, event: Event) {
    sink.event(&event.redacted(&vars.redactor()));
}
