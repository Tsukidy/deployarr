//! The logic of the task sequence JSON editor, apart from the page: the save
//! check that runs in the browser, and the reading of the admin API's
//! answers into typed values.
//!
//! The functions here are pure, so the tests run them on the host.

use core::fmt;

use deployarr_core::action::ReadinessDefaults;
use deployarr_core::catalog::Catalog;
use deployarr_core::image::Images;
use deployarr_core::plan::Severity;
use deployarr_core::save::{self, Checked, SaveAnswer, SaveFinding, SequenceSummary};
use deployarr_core::sequence::{AuthoredSequence, TaskSequenceId};

/// The admin API route that lists the sequences and saves one.
pub const SEQUENCES_URL: &str = "/api/v1/admin/task-sequences";

/// The admin API route of one version of a sequence.
pub fn version_url(id: &TaskSequenceId, version: u32) -> String {
    format!("{SEQUENCES_URL}/{}/versions/{version}", id.as_str())
}

/// Runs the save check that the server runs on `json`, with the same
/// catalog, images, and readiness defaults. The server reads no catalog and
/// no images yet, so both are empty here too.
///
/// # Errors
///
/// The answer that the server gives when it refuses the same JSON.
pub fn check(json: &str) -> Result<Checked, SaveAnswer> {
    save::check(
        json,
        &Catalog::default(),
        &Images::new(),
        &ReadinessDefaults::default(),
    )
}

/// A finding as the editor lists it: the severity, the path, and the
/// message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    pub severity: Severity,
    /// The path of the node, or of the field that does not parse, such as
    /// `root.children[1]`.
    pub path: String,
    pub message: String,
}

impl Shown {
    fn from_finding(finding: &SaveFinding) -> Self {
        Self {
            severity: finding.severity,
            path: finding.path.clone(),
            message: finding.message.clone(),
        }
    }

    /// The severity as the editor writes it: `error` or `warning`.
    pub fn severity_text(&self) -> &'static str {
        match self.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
        }
    }
}

/// Each finding in a save answer, in document order. JSON that does not
/// parse gives one error, at the field that failed.
pub fn shown(answer: &SaveAnswer) -> Vec<Shown> {
    match answer {
        SaveAnswer::Saved { findings, .. } | SaveAnswer::Refused { findings } => {
            findings.iter().map(Shown::from_finding).collect()
        }
        SaveAnswer::Unreadable(error) => vec![Shown {
            severity: Severity::Error,
            path: error.path().to_owned(),
            message: error.message().to_owned(),
        }],
    }
}

/// Each finding of [`check`] on `json`, in document order. Text with
/// nothing but white space has no findings, because the editor holds no
/// sequence yet.
pub fn check_findings(json: &str) -> Vec<Shown> {
    if json.trim().is_empty() {
        return Vec::new();
    }
    match check(json) {
        Ok(checked) => checked.warnings.iter().map(Shown::from_finding).collect(),
        Err(answer) => shown(&answer),
    }
}

/// Why a call to the admin API gave no answer that the editor can use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiError(String);

impl ApiError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The error for a status that the route does not give for a request that
/// it took.
fn unexpected(status: u16, body: &str) -> ApiError {
    let body = body.trim();
    if body.is_empty() {
        ApiError::new(format!("the server answered {status}"))
    } else {
        ApiError::new(format!("the server answered {status}: {body}"))
    }
}

/// Reads the answer to `GET` [`SEQUENCES_URL`].
///
/// # Errors
///
/// A status other than 200, or a body that is not a list of
/// [`SequenceSummary`].
pub fn read_list(status: u16, body: &str) -> Result<Vec<SequenceSummary>, ApiError> {
    if status != 200 {
        return Err(unexpected(status, body));
    }
    serde_json::from_str(body)
        .map_err(|error| ApiError::new(format!("the server's list of sequences: {error}")))
}

/// Reads the answer to `GET` [`version_url`], and writes the sequence
/// indented, with its fields in the order that the server writes them.
///
/// # Errors
///
/// A status other than 200, or a body that does not parse as a task
/// sequence.
pub fn read_version(status: u16, body: &str) -> Result<String, ApiError> {
    if status != 200 {
        return Err(unexpected(status, body));
    }
    let sequence = AuthoredSequence::from_json(body).map_err(|error| {
        ApiError::new(format!(
            "the stored sequence does not parse at {}: {}",
            error.path(),
            error.message()
        ))
    })?;
    serde_json::to_string_pretty(&sequence)
        .map_err(|error| ApiError::new(format!("write the sequence: {error}")))
}

/// Reads the answer to `POST` [`SEQUENCES_URL`]: 201 with
/// [`SaveAnswer::Saved`], or 422 with [`SaveAnswer::Refused`] or
/// [`SaveAnswer::Unreadable`].
///
/// # Errors
///
/// Any other status, or a body that does not fit its status.
pub fn read_save(status: u16, body: &str) -> Result<SaveAnswer, ApiError> {
    if status != 201 && status != 422 {
        return Err(unexpected(status, body));
    }
    let answer: SaveAnswer = serde_json::from_str(body)
        .map_err(|error| ApiError::new(format!("the server's answer to the save: {error}")))?;
    let fits = matches!(
        (status, &answer),
        (201, SaveAnswer::Saved { .. })
            | (422, SaveAnswer::Refused { .. } | SaveAnswer::Unreadable(_))
    );
    if fits {
        Ok(answer)
    } else {
        Err(unexpected(status, body))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A valid sequence, as a user writes it.
    pub(crate) const SEQUENCE: &str = r#"{
  "schema_version": 1,
  "id": "W11",
  "version": 1,
  "name": "Windows 11",
  "default_vars": [],
  "root": {
    "meta": { "id": "00000000-0000-4000-8000-000000000001", "name": "Windows 11", "enabled": true, "continue_on_error": false },
    "children": [
      { "step": {
        "meta": { "id": "00000000-0000-4000-8000-000000000002", "name": "Partition", "enabled": true, "continue_on_error": false },
        "run_in": "win_pe",
        "action": { "partition_disk": { "layout": "uefi-gpt" } }
      } }
    ]
  }
}"#;

    #[test]
    fn a_valid_sequence_has_no_findings() {
        assert_eq!(check_findings(SEQUENCE), []);
        assert_eq!(check_findings("  \n"), []);
    }

    #[test]
    fn json_that_does_not_parse_shows_one_error_at_its_path() {
        let findings = check_findings(&SEQUENCE.replace("\"win_pe\"", "\"nowhere\""));

        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].path, "root.children[0].step.run_in");
        assert_eq!(findings[0].severity_text(), "error");
    }

    #[test]
    fn an_image_that_the_server_lacks_is_an_error_at_its_step() {
        let document = SEQUENCE.replace(
            r#"{ "partition_disk": { "layout": "uefi-gpt" } }"#,
            r#"{ "apply_os_image": { "image": "win11-24h2-pro-x64" } }"#,
        );

        let findings = check_findings(&document);

        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].path, "root.children[0]");
        assert_eq!(findings[0].severity, Severity::Error);
        assert!(
            findings[0].message.contains("win11-24h2-pro-x64"),
            "{findings:?}"
        );
    }

    #[test]
    fn a_version_opens_indented_in_the_server_s_field_order() {
        let compact =
            serde_json::to_string(&AuthoredSequence::from_json(SEQUENCE).unwrap()).unwrap();

        let text = read_version(200, &compact).unwrap();

        assert!(
            text.starts_with("{\n  \"schema_version\": 1,\n  \"id\": \"W11\""),
            "{text}"
        );
        assert_eq!(check_findings(&text), []);
        assert_eq!(
            read_version(404, ""),
            Err(ApiError::new("the server answered 404"))
        );
        assert!(read_version(200, "{}").is_err());
    }

    #[test]
    fn the_list_reads_each_sequence_with_its_latest_version() {
        let list = read_list(
            200,
            r#"[{ "id": "W11", "name": "Windows 11", "latest_version": 2 }]"#,
        )
        .unwrap();

        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id.as_str(), "W11");
        assert_eq!(list[0].latest_version, 2);
        assert_eq!(
            version_url(&list[0].id, 2),
            "/api/v1/admin/task-sequences/W11/versions/2"
        );
        assert_eq!(
            read_list(
                403,
                "the admin API and the web UI answer only 127.0.0.1 and ::1\n"
            ),
            Err(ApiError::new(
                "the server answered 403: the admin API and the web UI answer only 127.0.0.1 and ::1"
            ))
        );
        assert!(read_list(200, r#"[{ "id": "W11" }]"#).is_err());
    }

    #[test]
    fn a_refused_save_shows_the_server_s_findings() {
        let body = r#"{"refused": {"findings": [{
            "node": "00000000-0000-4000-8000-000000000003",
            "path": "root.children[1]",
            "severity": "error",
            "message": "the server holds no such image"
        }]}}"#;

        let answer = read_save(422, body).unwrap();

        assert_eq!(
            shown(&answer),
            [Shown {
                severity: Severity::Error,
                path: "root.children[1]".to_owned(),
                message: "the server holds no such image".to_owned(),
            }]
        );
    }

    #[test]
    fn a_save_answer_must_fit_its_status() {
        let saved = r#"{"saved": {"id": "W11", "version": 3, "findings": []}}"#;
        let refused = r#"{"refused": {"findings": []}}"#;

        assert!(matches!(
            read_save(201, saved),
            Ok(SaveAnswer::Saved { version: 3, .. })
        ));
        assert!(read_save(422, saved).is_err());
        assert!(read_save(201, refused).is_err());
        assert_eq!(
            read_save(
                415,
                "a task sequence is saved with `Content-Type: application/json`"
            ),
            Err(ApiError::new(
                "the server answered 415: a task sequence is saved with `Content-Type: application/json`"
            ))
        );
        assert!(read_save(500, "").is_err());
        assert!(read_save(201, "not json").is_err());
    }
}
