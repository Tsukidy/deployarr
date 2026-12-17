//! Helpers for the tests that run steps on the Windows that runs them.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use deployarr_core::sequence::NodeId;
use serde_json::{Value as Json, json};

/// A folder that no other test run uses at the same time. Dropping it
/// deletes it.
pub struct TestDir(PathBuf);

impl TestDir {
    pub fn create(label: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.subsec_nanos());
        let path = std::env::temp_dir().join(format!(
            "deployarr-{label}-test-{}-{nanos}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).expect("create the test folder");
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    /// The path of `name` as PowerShell text in single quotes.
    pub fn quoted(&self, name: &str) -> String {
        let path = self.file(name);
        let path = path.to_str().expect("the temp folder is valid UTF-8");
        format!("'{}'", path.replace('\'', "''"))
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn id_text(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012x}")
}

pub fn id(n: u32) -> NodeId {
    serde_json::from_value(json!(id_text(n))).expect("a valid node ID")
}

fn meta(n: u32) -> Json {
    json!({
        "id": id_text(n),
        "name": format!("Node {n}"),
        "enabled": true,
        "continue_on_error": false,
    })
}

pub fn step(n: u32, action: Json) -> Json {
    json!({ "step": { "meta": meta(n), "run_in": "full_os", "action": action } })
}

pub fn set_variable(n: u32, name: &str, value: &str) -> Json {
    step(
        n,
        json!({ "set_variable": { "name": name, "value": value } }),
    )
}

pub fn command(n: u32, command: &str) -> Json {
    step(
        n,
        json!({ "run_command": { "command": command, "working_dir": null } }),
    )
}

pub fn powershell(n: u32, script: &str, args: &[&str]) -> Json {
    step(
        n,
        json!({ "run_powershell": { "script": script, "args": args } }),
    )
}

/// A `Restart` step into `into`, `installed_os` or `win_pe`.
pub fn restart(n: u32, into: &str) -> Json {
    step(n, json!({ "restart": { "into": into } }))
}

/// A task sequence document with these steps under its root.
pub fn sequence(children: Vec<Json>) -> String {
    json!({
        "schema_version": 1,
        "id": "TEST",
        "version": 1,
        "name": "Test",
        "default_vars": [],
        "root": { "meta": meta(1), "children": children },
    })
    .to_string()
}
