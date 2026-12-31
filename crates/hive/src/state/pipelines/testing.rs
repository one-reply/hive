//! Starting a test run and what its results lead to. A test run has no repository to read
//! or prepare: it starts from the task, which names what to test.
use super::*;

/// The launch choices of a test run, beyond its owner, task and recipe.
pub(crate) struct TestLaunch {
    pub(crate) host: Host,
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
        let mut run = Run::new_test(id, owner, task, template, launch.context)?;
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
