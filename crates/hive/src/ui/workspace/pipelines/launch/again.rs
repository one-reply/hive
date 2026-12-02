//! Starting a new run from an earlier one: the same task and repositories, a new branch;
//! for a test run, the same task and target. Also a code run that fixes what a test run
//! found.
use super::*;

impl LaunchForm {
    /// Fills the form in from `run`. Every lane still needs a branch: the earlier run's
    /// branch is open in its worktree, and Git does not open a branch twice.
    pub(in crate::ui::workspace::pipelines) fn repeat(
        &mut self,
        run: &Run,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.frozen = true;
        self.previous_recipe = AppState::get(cx)
            .store
            .read(cx)
            .state
            .pipelines
            .templates
            .iter()
            .find(|t| t.name == run.template().name && *t != run.template())
            .map(|latest| (run.template().clone(), latest.clone()));
        self.regression = run.regression().is_some();
        self.direct = run.direct_start();
        if self.direct
            && let Some(lane) = run.lanes().first()
        {
            self.criteria
                .update(cx, |c, cx| c.set_value(&lane.criteria, window, cx));
        }
        self.task
            .update(cx, |task, cx| task.set_value(run.task(), window, cx));
        // A test run's lane is its target, not a repository to bind again.
        if let Some(target) = run.test_target() {
            let context = run.context().to_vec();
            self.restore_target(Some(target.clone()), context, window, cx);
            cx.notify();
            return;
        }
        let registered = repositories(&self.host, cx);
        let (recipe, added) = repeated_repositories(&self.template.lanes, run.lanes(), &registered);
        for (binding, lane) in self.bindings.iter_mut().zip(recipe) {
            match lane {
                Some(lane) => binding.restore(lane, window, cx),
                None => binding.bind(None, window, cx),
            }
        }
        for lane in added {
            let preset = LanePreset {
                name: lane.name.clone(),
                profile: lane.profile.clone(),
                ..Default::default()
            };
            let mut binding = Binding::new(self.host.clone(), preset, None, window, cx);
            binding.restore(lane, window, cx);
            self.bindings.push(binding);
        }
        cx.notify();
    }

    /// Fills the task in with what the test run `run` found. The recipe and repositories
    /// are the user's to choose: a test run names no repository to change.
    pub(in crate::ui::workspace::pipelines) fn fix(
        &mut self,
        run: &Run,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(task) = run.fix_task() else {
            return;
        };
        self.task
            .update(cx, |input, cx| input.set_value(task, window, cx));
        cx.notify();
    }
}

/// The repository for every recipe card, then any extra repositories the earlier run added.
fn repeated_repositories<'a>(
    recipe: &[LanePreset],
    saved: &'a [Lane],
    registered: &[(PathBuf, String)],
) -> (Vec<Option<&'a Lane>>, Vec<&'a Lane>) {
    let mut available: Vec<_> = saved
        .iter()
        .filter(|lane| registered.iter().any(|(path, _)| path == &lane.project))
        .collect();
    let recipe = recipe
        .iter()
        .map(|preset| {
            let index = available.iter().position(|lane| lane.name == preset.name)?;
            Some(available.remove(index))
        })
        .collect();
    (recipe, available)
}

#[cfg(test)]
mod tests {
    use super::{Lane, LanePreset, repeated_repositories};

    #[test]
    fn run_again_only_reads_the_saved_repositories_that_are_still_registered() {
        let recipe = ["API", "Web", "Optional"].map(|name| LanePreset {
            name: name.into(),
            ..Default::default()
        });
        let saved = [
            ("Web", "/web"),
            ("API", "/gone"),
            ("Tool", "/tool"),
            ("Retired", "/retired"),
        ]
        .map(|(name, path)| Lane {
            name: name.into(),
            project: path.into(),
            ..Default::default()
        });
        let registered = [
            ("/replacement".into(), "API".into()),
            ("/web".into(), "Web".into()),
            ("/tool".into(), "Tool".into()),
        ];
        let (recipe, extra) = repeated_repositories(&recipe, &saved, &registered);
        assert!(
            recipe[0].is_none(),
            "the other registered API cannot replace the original"
        );
        assert!(
            recipe[2].is_none(),
            "the optional lane was omitted from the run"
        );
        let reads: Vec<_> = recipe
            .into_iter()
            .flatten()
            .chain(extra)
            .map(|lane| lane.project.as_path())
            .collect();
        assert_eq!(
            reads,
            [std::path::Path::new("/web"), std::path::Path::new("/tool")]
        );
    }
}
