//! Exercise disconnect handling in the actual one-shot helper.
#![cfg(feature = "remote-helper")]

#[test]
fn disconnected_search_stops_enumeration_and_silent_file_scans() {
    let output = std::process::Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/search_disconnect.py"
        ))
        .arg(env!("CARGO_BIN_EXE_hive-remote"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
