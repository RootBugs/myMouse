//! F1/F2 regression: emergency stop survives a backend respawn (F2).
//!
//! Spawns a real `mymouse-backend --ipc` process with an isolated config dir,
//! calls `stopInput`, kills the process, respawns a fresh one, and asserts the
//! persisted stopped state is re-applied BEFORE anything + re-emitted as
//! `inputState`, with NO auto-resume. `resumeInput` clears it; a later respawn
//! starts running again. On the pre-fix backend nothing is persisted and no
//! `inputState` is emitted on startup, so this test fails.

use serde_json::{json, Value};
use std::path::Path;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{ChildStdout, Command};
use tokio::time::{timeout, Duration};

const WAIT: Duration = Duration::from_secs(15);
const STOPPED_FILE: &str = "input-stopped.json";

/// Collect lines until a matching notification/result predicate or timeout.
async fn wait_for(
    lines: &mut Lines<BufReader<ChildStdout>>,
    mut pred: impl FnMut(&Value) -> bool,
) -> Value {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            panic!("timed out waiting for matching backend message");
        }
        match timeout(remaining, lines.next_line()).await {
            Ok(Ok(Some(line))) => {
                let value: Value = serde_json::from_str(&line).unwrap_or(json!({ "raw": line }));
                if pred(&value) {
                    return value;
                }
            }
            Ok(Ok(None)) => panic!("backend stdout closed"),
            Ok(Err(error)) => panic!("read error: {error}"),
            Err(_) => panic!("timed out waiting for matching backend message"),
        }
    }
}

fn stopped_path(config: &Path) -> std::path::PathBuf {
    config.join(STOPPED_FILE)
}

#[tokio::test]
async fn emergency_stop_persists_across_respawn_and_never_auto_resumes() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().to_path_buf();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();

    // ---- First process: call stopInput ----
    let mut first = Command::new(env!("CARGO_BIN_EXE_mymouse-backend"));
    first.arg("--ipc");
    first.env("MYMOUSE_CONFIG_DIR", &config);
    first.env("MYMOUSE_PORT", port.to_string());
    let mut child1 = first
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin1 = child1.stdin.take().unwrap();
    let mut lines1 = BufReader::new(child1.stdout.take().unwrap()).lines();

    // Startup inputState (re-emitted).
    let startup_state = wait_for(&mut lines1, |v| {
        v.get("notification").and_then(Value::as_str) == Some("inputState")
    })
    .await;
    assert_eq!(
        startup_state.get("enabled").and_then(Value::as_bool),
        Some(true),
        "fresh install starts with input running"
    );
    assert!(
        !stopped_path(&config).exists(),
        "no stopped file on a fresh install"
    );

    // stopInput
    stdin1
        .write_all(b"{\"id\":1,\"method\":\"stopInput\"}\n")
        .await
        .unwrap();
    let stopped_notify = wait_for(&mut lines1, |v| {
        v.get("notification").and_then(Value::as_str) == Some("inputState")
            && v.get("enabled").and_then(Value::as_bool) == Some(false)
    })
    .await;
    assert_eq!(
        stopped_notify.get("enabled").and_then(Value::as_bool),
        Some(false)
    );
    // Persisted file next to existing config/state.
    assert!(
        stopped_path(&config).exists(),
        "stopped state must be persisted to disk"
    );
    let persisted = std::fs::read_to_string(stopped_path(&config)).unwrap();
    assert!(
        persisted.trim() == "true",
        "persisted stopped=true, got {persisted}"
    );

    // Kill (simulate Electron shell respawning the backend).
    child1.kill().await.unwrap();

    // ---- Respawned process: persisted stopped re-applied before peers ----
    let mut second = Command::new(env!("CARGO_BIN_EXE_mymouse-backend"));
    second.arg("--ipc");
    second.env("MYMOUSE_CONFIG_DIR", &config);
    second.env("MYMOUSE_PORT", port.to_string());
    let mut child2 = second
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin2 = child2.stdin.take().unwrap();
    let mut lines2 = BufReader::new(child2.stdout.take().unwrap()).lines();

    let restarted = wait_for(&mut lines2, |v| {
        v.get("notification").and_then(Value::as_str) == Some("inputState")
    })
    .await;
    assert_eq!(
        restarted.get("enabled").and_then(Value::as_bool),
        Some(false),
        "respawned backend must re-apply persisted stopped + NOT auto-resume"
    );
    // File still says stopped.
    assert_eq!(
        std::fs::read_to_string(stopped_path(&config))
            .unwrap()
            .trim(),
        "true"
    );

    // ---- resumeInput clears persisted state ----
    stdin2
        .write_all(b"{\"id\":2,\"method\":\"resumeInput\"}\n")
        .await
        .unwrap();
    let resumed = wait_for(&mut lines2, |v| {
        v.get("notification").and_then(Value::as_str) == Some("inputState")
            && v.get("enabled").and_then(Value::as_bool) == Some(true)
    })
    .await;
    assert_eq!(resumed.get("enabled").and_then(Value::as_bool), Some(true));
    assert_eq!(
        std::fs::read_to_string(stopped_path(&config))
            .unwrap()
            .trim(),
        "false"
    );

    child2.kill().await.unwrap();
}
