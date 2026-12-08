//! `hive skill …` on a home folder in a per-test temporary directory.
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn scratch(name: &str) -> PathBuf {
    let home = std::env::temp_dir().join(format!("hive-skill-stub-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    home
}

fn skill(home: &Path, action: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_hive"))
        .args(["skill", action])
        .env("HOME", home)
        .env("CLAUDE_CONFIG_DIR", home.join(".claude"))
        .output()
        .unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn install_status_and_uninstall_touch_only_the_stub_in_each_skills_folder() {
    let home = scratch("cycle");
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    let agents = home.join(".agents/skills/hive-agents");
    let claude = home.join(".claude/skills/hive-agents");

    let status = skill(&home, "status");
    assert!(status.status.success());
    assert_eq!(
        stdout(&status),
        format!("absent {}\nabsent {}\n", agents.display(), claude.display())
    );

    let install = skill(&home, "install");
    assert!(install.status.success(), "{install:?}");
    assert!(stdout(&install).starts_with(&format!("installed {}", agents.display())));
    assert!(claude.join("SKILL.md").is_file());
    let neighbour = home.join(".agents/skills/other");
    std::fs::create_dir_all(&neighbour).unwrap();

    let uninstall = skill(&home, "uninstall");
    assert!(uninstall.status.success(), "{uninstall:?}");
    assert!(!agents.exists() && !claude.exists());
    assert!(neighbour.is_dir(), "another skill stays");
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn a_foreign_skill_of_the_same_name_is_reported_and_kept() {
    let home = scratch("foreign");
    let mine = home.join(".agents/skills/hive-agents/SKILL.md");
    std::fs::create_dir_all(mine.parent().unwrap()).unwrap();
    std::fs::write(&mine, "my own skill").unwrap();

    let install = skill(&home, "install");
    assert_eq!(install.status.code(), Some(1));
    assert!(stdout(&install).starts_with("foreign "));
    assert!(!String::from_utf8_lossy(&install.stderr).is_empty());
    assert_eq!(skill(&home, "uninstall").status.code(), Some(1));
    assert_eq!(std::fs::read_to_string(&mine).unwrap(), "my own skill");
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn an_unknown_action_is_a_usage_error() {
    let home = scratch("usage");
    assert_eq!(skill(&home, "add").status.code(), Some(2));
    assert!(!home.join(".agents").exists());
    std::fs::remove_dir_all(&home).unwrap();
}
