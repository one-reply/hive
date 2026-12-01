//! Exercise the packaged CLI entry points with a disposable home, repository and agent CLI.
#![cfg(feature = "remote-helper")]

use hive_core::agent::AgentKind;
use hive_core::pipeline::Template;
use std::process::Command;

#[test]
fn detached_run_survives_lost_ack_and_worker_failure_before_finishing_review() {
    let mut recipe = Template::default();
    let mut qa = recipe.reviews.remove(recipe.qa_index());
    qa.limit = 3;
    qa.profile.agent = AgentKind::Codex;
    recipe.reviews = vec![qa];
    recipe.planner.profile.agent = AgentKind::Codex;
    recipe.development.profile.agent = AgentKind::Codex;
    let output = Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/remote_pipeline.py"
        ))
        .arg(env!("CARGO_BIN_EXE_hive-remote"))
        .arg(serde_json::to_string(&recipe).unwrap())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
