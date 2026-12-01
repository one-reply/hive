use super::{RemoteRun, Snapshot};
use crate::state::pipelines::tests::recovering;
use gpui::TestAppContext;
use gpui_kit as gpui;
use hive_core::{
    host::Host,
    pipeline::{Phase, draft::PendingLaunch},
};

#[test]
fn an_inspection_started_before_a_write_cannot_unlock_it_on_a_late_reply() {
    let mut state = RemoteRun {
        reading: true,
        ..Default::default()
    };
    let before = state.generation;
    state.begin_write().unwrap();
    assert!(state.begin_write().is_err());
    state.writing = false;
    assert!(!state.finish_read(before));
    assert!(state.finish_read(state.generation));
}

#[gpui::test]
fn only_the_matching_remote_host_can_replace_a_pending_submission_after_restart(
    cx: &mut TestAppContext,
) {
    recovering(cx).update(cx, |p, cx| {
        let local = p.run(42, cx).unwrap().clone();
        let host = Host::Ssh {
            target: "build".into(),
        };
        let remote = local.clone().on_host(host.clone());
        let waiting = remote.clone().awaiting_submission(PendingLaunch {
            regression: true,
            direct_criteria: Some(" exact criteria ".into()),
        });
        let restored = serde_json::from_slice(&serde_json::to_vec(&waiting).unwrap()).unwrap();
        p.store
            .update(cx, |s, _| s.state.pipelines.runs[0] = restored);
        assert!(p.edit(42, cx, |r| Ok(r.cancel()?)).is_err());
        let snapshot = |revision, run| {
            Ok(Snapshot {
                revision,
                run,
                error: None,
                sessions: vec![],
            })
        };
        p.apply_remote(42, snapshot(17, local), cx);
        assert_eq!(p.run(42, cx).unwrap(), &waiting);
        assert!(p.remote[&42].reconcile);
        assert!(p.error(42).is_some());
        p.apply_remote(42, snapshot(5, remote.clone()), cx);
        assert_eq!(p.run(42, cx).unwrap(), &remote);
        assert!(p.run(42, cx).unwrap().pending_launch().is_none());
        let mut cancelled = remote.clone();
        cancelled.cancel().unwrap();
        p.apply_remote(42, snapshot(6, cancelled.clone()), cx);
        p.apply_remote(42, Err("SSH disconnected".into()), cx);
        assert!(p.remote[&42].reconcile);
        p.apply_remote(42, snapshot(5, remote), cx);
        assert_eq!(p.run(42, cx).unwrap().phase(), Phase::Cancelled);
        assert!(p.remote[&42].reconcile);
        p.apply_remote(42, snapshot(6, cancelled), cx);
        assert!(!p.remote[&42].reconcile);
        assert_eq!(p.remote[&42].revision, Some(6));
    });
}
