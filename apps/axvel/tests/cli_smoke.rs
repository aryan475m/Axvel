//! Smoke tests for the `axvel` CLI binary using `--ephemeral` mode.

use std::process::Command;

use serde_json::Value;
use tempfile::TempDir;

#[test]
fn cli_ephemeral_doctor_and_hw_emit_valid_json() {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(&ws).expect("mkdir ws");

    let bin = env!("CARGO_BIN_EXE_axvel");

    let doctor_out = Command::new(bin)
        .args(["--ephemeral", "--json", "--home"])
        .arg(&home)
        .arg("--workspace")
        .arg(&ws)
        .arg("doctor")
        .output()
        .expect("run axvel doctor");
    assert!(
        doctor_out.status.success(),
        "doctor failed: {}",
        String::from_utf8_lossy(&doctor_out.stderr)
    );
    let doctor_json: Value = serde_json::from_slice(&doctor_out.stdout).expect("parse doctor json");
    assert_eq!(
        doctor_json.pointer("/doctor/healthy"),
        Some(&Value::Bool(true))
    );
    assert!(
        doctor_json
            .pointer("/hardware/cpu/logical_cores")
            .and_then(Value::as_u64)
            .is_some_and(|c| c >= 1)
    );

    let hw_out = Command::new(bin)
        .args(["--ephemeral", "--json", "--home"])
        .arg(&home)
        .arg("--workspace")
        .arg(&ws)
        .arg("hw")
        .output()
        .expect("run axvel hw");
    assert!(
        hw_out.status.success(),
        "hw failed: {}",
        String::from_utf8_lossy(&hw_out.stderr)
    );
    let hw_json: Value = serde_json::from_slice(&hw_out.stdout).expect("parse hw json");
    assert!(hw_json.get("recommended_backend").is_some());
}
