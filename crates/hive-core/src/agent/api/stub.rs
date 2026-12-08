//! A small skill that teaches agents Hive did not launch (a `claude` or `codex` typed into a
//! pane) to run `hive --skill`. Hive launches its own agents with MCP tools and a system
//! prompt; an agent the user starts reads only the skill folders of its CLI.
//!
//! Hive writes nothing outside its own data unless the user asks: the stub is installed and
//! removed only by an explicit action, carries no socket, path or version, and is inert
//! outside a Hive pane. A file is Hive's only when it carries [`MARKER`]; anything else at the
//! same place, a symlink included, is never overwritten or removed.
use std::io;
use std::path::{Path, PathBuf};

/// The skill's folder name in every root.
pub const STUB_NAME: &str = "hive-agents";
const STUB: &str = include_str!("stub.md");
const MARKER: &str = "<!-- hive-skill-stub";
const FILE: &str = "SKILL.md";
/// A stub is a few hundred bytes; a larger file is not one Hive wrote.
const READ_LIMIT: u64 = 64 * 1024;

/// The stub in one skills folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StubState {
    /// Not there.
    Absent,
    /// The current stub.
    Installed,
    /// A stub an older Hive wrote.
    Outdated,
    /// Something else, not Hive's: left alone.
    Foreign,
}

/// What the one button for every root does next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StubAction {
    /// Some root lacks the stub.
    Install,
    /// Every root has it, some from an older Hive.
    Update,
    /// Every root that can hold it has the current one.
    Remove,
}

/// Why the stub could not be written or removed.
#[derive(Debug, thiserror::Error)]
pub enum StubError {
    /// Someone else's file or link is in the stub's place.
    #[error("{path} is not Hive's; Hive leaves it alone")]
    Foreign {
        /// What is there.
        path: PathBuf,
    },
    /// The disk refused.
    #[error("cannot change {path}: {source}")]
    Io {
        /// What was being changed.
        path: PathBuf,
        /// The cause.
        source: io::Error,
    },
}

/// The user skill folders of the agent CLIs on this Mac: `~/.agents/skills` (Codex, OpenCode),
/// Claude Code's `skills` folder and Antigravity's `~/.gemini/config/skills`, the last two only
/// when that CLI's folder exists.
pub fn roots() -> Vec<PathBuf> {
    let Some(home) = crate::state::home_dir() else {
        return Vec::new();
    };
    let claude = super::super::claude_config::locations()
        .map_or_else(|| home.join(".claude"), |locations| locations.directory);
    roots_in(&home, &claude)
}

fn roots_in(home: &Path, claude: &Path) -> Vec<PathBuf> {
    let gemini = home.join(".gemini");
    let mut roots = vec![home.join(".agents/skills")];
    roots.extend(claude.is_dir().then(|| claude.join("skills")));
    roots.extend(gemini.is_dir().then(|| gemini.join("config/skills")));
    roots
}

/// Blocking: the stub in `root`.
pub fn status(root: &Path) -> StubState {
    let folder = root.join(STUB_NAME);
    match std::fs::symlink_metadata(&folder) {
        // Also a root that is not a folder: writing there then fails with the path.
        Err(_) => return StubState::Absent,
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return StubState::Foreign,
    }
    let file = folder.join(FILE);
    match std::fs::symlink_metadata(&file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            // An empty folder is what an interrupted install or removal leaves.
            let empty =
                std::fs::read_dir(&folder).is_ok_and(|mut entries| entries.next().is_none());
            return if empty {
                StubState::Absent
            } else {
                StubState::Foreign
            };
        }
        Ok(metadata) if metadata.is_file() && metadata.len() <= READ_LIMIT => {}
        _ => return StubState::Foreign,
    }
    match std::fs::read_to_string(&file) {
        Ok(text) if text == STUB => StubState::Installed,
        Ok(text) if text.contains(MARKER) => StubState::Outdated,
        _ => StubState::Foreign,
    }
}

/// Blocking: writes the current stub, unless something not Hive's is in its place.
pub fn install(root: &Path) -> Result<(), StubError> {
    let folder = root.join(STUB_NAME);
    match status(root) {
        StubState::Installed => return Ok(()),
        StubState::Foreign => return Err(StubError::Foreign { path: folder }),
        StubState::Absent | StubState::Outdated => {}
    }
    let io = |path: &Path| {
        let path = path.to_owned();
        move |source| StubError::Io { path, source }
    };
    std::fs::create_dir_all(&folder).map_err(io(&folder))?;
    // A reader never sees half a file: the stub is written aside, then renamed over.
    let partial = folder.join(".SKILL.md.partial");
    std::fs::write(&partial, STUB).map_err(io(&partial))?;
    let file = folder.join(FILE);
    std::fs::rename(&partial, &file).map_err(io(&file))
}

/// Blocking: removes Hive's stub and its folder once empty; anything else stays.
pub fn uninstall(root: &Path) -> Result<(), StubError> {
    let folder = root.join(STUB_NAME);
    match status(root) {
        StubState::Absent => return Ok(()),
        StubState::Foreign => return Err(StubError::Foreign { path: folder }),
        StubState::Installed | StubState::Outdated => {}
    }
    let file = folder.join(FILE);
    std::fs::remove_file(&file).map_err(|source| StubError::Io { path: file, source })?;
    // Not recursive: a file the user added next to it keeps the folder.
    if let Err(error) = std::fs::remove_dir(&folder) {
        tracing::debug!(path = %folder.display(), %error, "kept the skill folder");
    }
    Ok(())
}

/// The next action over the states of every root; foreign roots do not count.
pub fn next_action(states: &[StubState]) -> StubAction {
    let ours = || states.iter().filter(|state| **state != StubState::Foreign);
    if ours().any(|state| *state == StubState::Absent) {
        StubAction::Install
    } else if ours().any(|state| *state == StubState::Outdated) {
        StubAction::Update
    } else {
        StubAction::Remove
    }
}

/// Blocking: does `action` in every root and says what failed; a foreign root is skipped, as
/// [`next_action`] ignores it.
pub fn apply(action: StubAction, roots: &[PathBuf]) -> Vec<StubError> {
    let change = match action {
        StubAction::Install | StubAction::Update => install,
        StubAction::Remove => uninstall,
    };
    roots
        .iter()
        .filter(|root| status(root) != StubState::Foreign)
        .filter_map(|root| change(root).err())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let directory =
            std::env::temp_dir().join(format!("hive-stub-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[test]
    fn the_stub_is_a_skill_that_points_at_hive_skill() {
        assert!(STUB.starts_with("---\nname: hive-agents\ndescription: "));
        assert!(STUB.contains(MARKER) && STUB.contains("--skill") && STUB.contains("HIVE_SOCKET"));
    }

    #[test]
    fn install_is_idempotent_and_uninstall_removes_only_hives_file() {
        let root = scratch("install");
        assert_eq!(status(&root), StubState::Absent);
        install(&root).unwrap();
        install(&root).unwrap();
        assert_eq!(status(&root), StubState::Installed);
        let folder = root.join(STUB_NAME);
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
        uninstall(&root).unwrap();
        assert!(!folder.exists());
        uninstall(&root).unwrap();

        install(&root).unwrap();
        std::fs::write(folder.join("notes.md"), "mine").unwrap();
        uninstall(&root).unwrap();
        assert!(folder.join("notes.md").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_older_stub_is_updated_and_someone_elses_skill_is_never_touched() {
        let root = scratch("foreign");
        let folder = root.join(STUB_NAME);
        std::fs::create_dir_all(&folder).unwrap();
        let older = STUB.replace("Hive agents", "Hive agents v0");
        std::fs::write(folder.join(FILE), &older).unwrap();
        assert_eq!(status(&root), StubState::Outdated);
        install(&root).unwrap();
        assert_eq!(status(&root), StubState::Installed);

        std::fs::write(folder.join(FILE), "---\nname: hive-agents\n---\nmine").unwrap();
        assert_eq!(status(&root), StubState::Foreign);
        assert!(matches!(install(&root), Err(StubError::Foreign { .. })));
        assert!(matches!(uninstall(&root), Err(StubError::Foreign { .. })));
        assert_eq!(
            std::fs::read_to_string(folder.join(FILE)).unwrap(),
            "---\nname: hive-agents\n---\nmine"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_symlinked_skill_is_foreign_even_when_it_points_at_a_stub() {
        let root = scratch("symlink");
        let elsewhere = root.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join(FILE), STUB).unwrap();
        std::os::unix::fs::symlink(&elsewhere, root.join(STUB_NAME)).unwrap();
        assert_eq!(status(&root), StubState::Foreign);
        assert!(uninstall(&root).is_err());
        assert!(elsewhere.join(FILE).exists());

        std::fs::remove_file(root.join(STUB_NAME)).unwrap();
        std::fs::create_dir(root.join(STUB_NAME)).unwrap();
        std::os::unix::fs::symlink(elsewhere.join(FILE), root.join(STUB_NAME).join(FILE)).unwrap();
        assert_eq!(status(&root), StubState::Foreign);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_unwritable_root_reports_the_path() {
        let root = scratch("unwritable");
        let blocked = root.join("file-not-folder");
        std::fs::write(&blocked, "x").unwrap();
        let error = install(&blocked).unwrap_err();
        assert!(matches!(&error, StubError::Io { path, .. } if path.starts_with(&blocked)));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn one_action_changes_every_root_but_a_foreign_one() {
        let base = scratch("apply");
        let (free, taken) = (base.join("free"), base.join("taken"));
        std::fs::create_dir_all(taken.join(STUB_NAME)).unwrap();
        std::fs::write(taken.join(STUB_NAME).join(FILE), "mine").unwrap();
        let roots = [free.clone(), taken.clone()];

        assert!(apply(StubAction::Install, &roots).is_empty());
        assert_eq!(status(&free), StubState::Installed);
        assert!(apply(StubAction::Remove, &roots).is_empty());
        assert_eq!(status(&free), StubState::Absent);
        assert_eq!(status(&taken), StubState::Foreign);
    }

    #[test]
    fn roots_include_claude_and_antigravity_only_when_installed() {
        let home = scratch("roots");
        let claude = home.join(".claude");
        assert_eq!(roots_in(&home, &claude), [home.join(".agents/skills")]);
        std::fs::create_dir_all(&claude).unwrap();
        std::fs::create_dir_all(home.join(".gemini")).unwrap();
        assert_eq!(
            roots_in(&home, &claude),
            [
                home.join(".agents/skills"),
                claude.join("skills"),
                home.join(".gemini/config/skills")
            ]
        );
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn the_button_installs_until_every_root_has_the_current_stub() {
        use StubState::*;
        assert_eq!(next_action(&[Absent, Installed]), StubAction::Install);
        assert_eq!(next_action(&[Outdated, Installed]), StubAction::Update);
        assert_eq!(next_action(&[Installed, Foreign]), StubAction::Remove);
        assert_eq!(next_action(&[Foreign]), StubAction::Remove);
    }
}
