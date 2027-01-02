use super::{Attempt, Host, Provider, PullRequests, RECHECK, Status, is_due};
use gpui_kit::{AppContext as _, Task, TestAppContext};
use std::{cell::Cell, collections::HashMap, rc::Rc, time::Instant};

#[gpui::test]
fn missing_local_tools_notify_once_for_due_cards_and_leave_remote_and_fresh_cards_alone(
    cx: &mut TestAppContext,
) {
    let changed = (Host::Local, "/changed".into());
    let fresh = (Host::Local, "/fresh".into());
    let remote = (
        Host::Ssh {
            target: "ssh".into(),
        },
        "/remote".into(),
    );
    let authentication = Status::Unavailable {
        message: "sign in".into(),
        authentication: Some(Provider::GitHub),
    };
    let cards =
        [fresh.clone(), remote.clone()].map(|key| (key, ("main".into(), authentication.clone())));
    let state = cx.new(|_| PullRequests {
        cards: cards.into(),
        _poll: Task::ready(()),
        _subscriptions: vec![],
        refresh_generations: Default::default(),
        retry: Default::default(),
        drafts: Default::default(),
        requests: Default::default(),
        feedback: Default::default(),
    });
    let now = Instant::now();
    let mut attempted = HashMap::from([
        (
            fresh.clone(),
            Attempt {
                head: "main".into(),
                at: now,
                failures: 1,
            },
        ),
        (
            changed.clone(),
            Attempt {
                head: "other".into(),
                at: now,
                failures: 5,
            },
        ),
    ]);
    let mut targets: Vec<_> = (0..128)
        .map(|i| ((Host::Local, format!("/tree-{i}").into()), "main".into()))
        .collect();
    targets
        .extend([changed.clone(), fresh.clone(), remote.clone()].map(|key| (key, "main".into())));
    let notifications = Rc::new(Cell::new(0));
    let counter = notifications.clone();
    let _observe = cx.update(|cx| cx.observe(&state, move |_, _| counter.set(counter.get() + 1)));
    state.update(cx, |state, cx| {
        state.record_missing_local_tools(&targets, &mut attempted, now, cx)
    });
    assert_eq!(notifications.get(), 1);
    state.read_with(cx, |state, _| {
        assert_eq!(state.cards.len(), 131);
        assert_eq!(state.cards[&fresh].1, authentication);
        assert_eq!(state.cards[&remote].1, authentication);
        let missing = Status::Unavailable {
            message: hive_core::git::pull_request::Error::Missing.to_string(),
            authentication: None,
        };
        assert!(
            targets
                .iter()
                .filter(|(key, _)| key != &fresh && key != &remote)
                .all(|(key, head)| state.cards[key] == (head.clone(), missing.clone()))
        );
    });
    assert!(!attempted.contains_key(&remote));
    assert_eq!(attempted[&fresh].failures, 1);
    assert_eq!(attempted[&changed].failures, 0);
    assert!(is_due(attempted.get(&changed), "main", now + RECHECK));
    // The local cards that already show the missing-tools error are still rechecked after a minute.
    let affected: Vec<_> = targets
        .into_iter()
        .filter(|(key, _)| key != &fresh && key != &remote)
        .collect();
    state.update(cx, |state, cx| {
        state.record_missing_local_tools(&affected, &mut attempted, now + RECHECK, cx)
    });
    assert_eq!(notifications.get(), 1);
    assert_eq!(attempted[&changed].at, now + RECHECK);
}
