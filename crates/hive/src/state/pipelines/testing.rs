//! Starting a test run and what its results lead to. A test run has no repository to read
//! or prepare: it starts from the target the user named.
use super::*;
use hive_core::pipeline::TestTarget;

/// The launch choices of a test run, beyond its owner, task and recipe.
pub(crate) struct TestLaunch {
    pub(crate) host: Host,
    pub(crate) target: TestTarget,
    /// Registered repositories the testers may read.
    pub(crate) context: Vec<PathBuf>,
    pub(crate) frozen: bool,
    /// Start testing with the user's scenarios instead of a planner when present.
    pub(crate) direct_criteria: Option<String>,
}

impl Pipelines {
    pub(crate) fn start_test(
        &mut self,
        owner: PathBuf,
        task: String,
        template: Template,
        launch: TestLaunch,
        cx: &mut Context<Self>,
    ) -> Result<u64, String> {
        // The browser and the simulators the testers drive are on this Mac.
        if !launch.host.is_local() {
            return Err("Test runs work in projects on this Mac only.".into());
        }
        self.check_can_start(&launch.host, &owner, cx)?;
        if let Some(path) = launch.context.iter().find(|p| !self.registered(p, cx)) {
            return Err(format!("{} is not a registered project.", path.display()));
        }
        let id = self.new_run_id(&owner, &task, cx)?;
        let template = self.launch_recipe(template, launch.frozen, cx);
        let mut run = Run::new_test(id, owner, task, template, launch.target, launch.context)?;
        if let Some(criteria) = launch.direct_criteria {
            run.start_direct(&criteria)?;
        }
        run.record_stage(None, now_ms());
        let saved = self.save_new_run(run, cx);
        self.schedule(id, saved, cx);
        Ok(id)
    }

    /// Runs every tester again with the approved scenarios.
    pub(crate) fn test_again(&mut self, id: u64, cx: &mut Context<Self>) -> Result<(), String> {
        self.edit(id, cx, |run| Ok(run.test_again()?))
    }
}

/// Blocking: removes a deleted test run's working folder with the evidence in it. A folder
/// already gone is what removal wanted.
pub(super) fn remove_test_folder(folder: &Path) {
    match std::fs::remove_dir_all(folder) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            tracing::warn!(%error, folder = %folder.display(), "could not remove a test run folder");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::remove_test_folder;

    #[test]
    fn removing_a_test_folder_takes_its_evidence_and_tolerates_a_missing_one() {
        let folder =
            std::env::temp_dir().join(format!("hive-test-run-folder-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("pay.png"), b"png").unwrap();
        remove_test_folder(&folder);
        assert!(!folder.exists());
        remove_test_folder(&folder);
    }
}
