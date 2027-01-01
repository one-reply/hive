//! Pure projection of a checkout's title, branch route, developer summary preview, and
//! 3-step delivery status (Commit -> Push -> Pull request).
use super::*;
use crate::state::pipelines::{Delivery, PublishStep};
use crate::ui::project_badge;
use hive_core::identity::ProjectIdentity;
use hive_core::pipeline::{Lane, Report};

const PREVIEW_CHARS: usize = 180;

/// How a checkout's repository and assigned lanes are named on its delivery card.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct CheckoutTitle {
    pub(super) project: String,
    pub(super) roles: Option<String>,
    pub(super) badge: Option<(ProjectIdentity, Hsla)>,
}

/// Which stage of Commit -> Push -> Pull request a checkout has reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StepState {
    Done,
    Active,
    Pending,
}

/// Visual delivery state derived from [`Delivery`] and any cached pull request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum DeliveryTrack {
    Checking,
    Steps {
        commit: (StepState, &'static str),
        push: (StepState, &'static str),
        request: (StepState, &'static str),
    },
    Blocked(String),
    Failed(String),
}

impl DeliveryTrack {
    pub(super) fn of(state: Option<&Delivery>, pr_state: Option<&str>) -> Self {
        if let Some(pr_state) = pr_state {
            let label = if pr_state.eq_ignore_ascii_case("merged") {
                "PR merged"
            } else {
                "PR open"
            };
            return Self::Steps {
                commit: (StepState::Done, "Committed"),
                push: (StepState::Done, "Pushed"),
                request: (StepState::Done, label),
            };
        }
        match state.and_then(Delivery::next_step) {
            Some(PublishStep::Commit) => {
                return Self::Steps {
                    commit: (StepState::Active, "Ready to commit"),
                    push: (StepState::Pending, "Push branch"),
                    request: (StepState::Pending, "Open PR"),
                };
            }
            Some(PublishStep::Push) => {
                return Self::Steps {
                    commit: (StepState::Done, "Committed"),
                    push: (StepState::Active, "Ready to push"),
                    request: (StepState::Pending, "Open PR"),
                };
            }
            None => {}
        }
        match state {
            Some(Delivery::Existing(pr)) => {
                let label = if pr.state.eq_ignore_ascii_case("merged") {
                    "PR merged"
                } else {
                    "PR open"
                };
                Self::Steps {
                    commit: (StepState::Done, "Committed"),
                    push: (StepState::Done, "Pushed"),
                    request: (StepState::Done, label),
                }
            }
            Some(Delivery::Opened(_)) => Self::Steps {
                commit: (StepState::Done, "Committed"),
                push: (StepState::Done, "Pushed"),
                request: (StepState::Done, "PR open"),
            },
            Some(Delivery::Opening) => Self::Steps {
                commit: (StepState::Done, "Committed"),
                push: (StepState::Done, "Pushed"),
                request: (StepState::Active, "Opening PR…"),
            },
            Some(Delivery::Ready) => Self::Steps {
                commit: (StepState::Done, "Committed"),
                push: (StepState::Done, "Pushed"),
                request: (StepState::Active, "Ready for PR"),
            },
            Some(Delivery::Publishing) => Self::Steps {
                commit: (StepState::Active, "Committing and pushing…"),
                push: (StepState::Pending, "Push branch"),
                request: (StepState::Pending, "Open PR"),
            },
            Some(Delivery::Unpublished(reason)) => Self::Blocked(reason.clone()),
            Some(Delivery::Failed(error)) => Self::Failed(error.clone()),
            None | Some(Delivery::Checking) => Self::Checking,
        }
    }
}

pub(super) fn checkout_title(
    run: &Run,
    representative: usize,
    projects: &[Project],
) -> CheckoutTitle {
    let lane = &run.lanes()[representative];
    let folder = path_name(&lane.project);
    let listed = projects
        .iter()
        .enumerate()
        .find(|(_, p)| &p.host == run.host() && p.path == lane.project);
    let (project, badge) = match listed {
        Some((ix, p)) => (
            p.name.clone(),
            Some((p.identity.clone(), project_badge::color(&p.identity, ix))),
        ),
        None => (folder.clone(), None),
    };
    let mut roles = Vec::new();
    for member in checkout_members(run, representative) {
        let role = run.lanes()[member].name.trim();
        let redundant = role.is_empty()
            || role.eq_ignore_ascii_case("development")
            || role.eq_ignore_ascii_case(&project)
            || role.eq_ignore_ascii_case(&folder);
        if !redundant
            && !roles
                .iter()
                .any(|seen: &&str| seen.eq_ignore_ascii_case(role))
        {
            roles.push(role);
        }
    }
    CheckoutTitle {
        project,
        roles: (!roles.is_empty()).then(|| roles.join(" + ")),
        badge,
    }
}

fn checkout_members(run: &Run, representative: usize) -> impl Iterator<Item = usize> + '_ {
    let worktree = &run.lanes()[representative].worktree;
    run.lanes()
        .iter()
        .enumerate()
        .filter(move |(i, l)| {
            *i == representative
                || (l.is_assigned() && !worktree.as_os_str().is_empty() && &l.worktree == worktree)
        })
        .map(|(i, _)| i)
}

pub(super) fn checkout_preview(run: &Run, representative: usize) -> Option<String> {
    let members: Vec<_> = checkout_members(run, representative).collect();
    let named = members.len() > 1;
    let mut parts = Vec::new();
    for i in members {
        if let Some((_, Report::Developed { summary })) =
            run.stage_reports(Stage::Develop(i)).next_back()
            && let Some(preview) = clean_preview(summary, PREVIEW_CHARS)
        {
            if named {
                parts.push(format!("{}: {preview}", run.lanes()[i].name.trim()));
            } else {
                parts.push(preview);
            }
        }
    }
    (!parts.is_empty()).then(|| parts.join("  ·  "))
}

/// Strips Markdown chrome from an agent's summary into a concise 1-2 line preview.
pub(super) fn clean_preview(markdown: &str, max_chars: usize) -> Option<String> {
    let mut snippets = Vec::new();
    let mut in_fence = false;
    for raw in markdown.lines() {
        let trimmed = raw.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence || trimmed.is_empty() || trimmed.chars().all(|c| matches!(c, '-' | '*' | '_')) {
            continue;
        }
        if trimmed.starts_with('#') {
            continue;
        }
        let plain = strip_inline_markdown(strip_list_marker(trimmed));
        if !plain.is_empty() {
            snippets.push(plain);
            if snippets.len() >= 2 || snippets[0].chars().count() >= 75 {
                break;
            }
        }
    }
    if snippets.is_empty() {
        let heading = markdown
            .lines()
            .map(str::trim)
            .find(|l| l.starts_with('#'))
            .map(|l| strip_inline_markdown(l.trim_start_matches('#').trim()))?;
        if heading.is_empty() {
            return None;
        }
        snippets.push(heading);
    }
    let joined = snippets.join(" · ");
    if joined.chars().count() <= max_chars {
        Some(joined)
    } else {
        let cut: String = joined.chars().take(max_chars.saturating_sub(1)).collect();
        Some(format!("{}…", cut.trim_end()))
    }
}

fn strip_list_marker(line: &str) -> &str {
    let digits = line.trim_start_matches(|c: char| c.is_ascii_digit());
    let rest = if digits.len() < line.len() {
        digits.strip_prefix(['.', ')'])
    } else {
        line.strip_prefix(['-', '*', '+', '•'])
    };
    match rest {
        Some(after) if after.starts_with(char::is_whitespace) => after.trim_start(),
        _ => line,
    }
}

fn strip_inline_markdown(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for ch in line.chars() {
        if !matches!(ch, '`' | '*') {
            out.push(ch);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn branch_route(lane: &Lane) -> Option<(String, String)> {
    (!lane.branch.is_empty()).then(|| {
        (
            lane.branch.clone(),
            if lane.base_branch.is_empty() {
                "default branch".into()
            } else {
                lane.base_branch.clone()
            },
        )
    })
}

pub(super) fn display_worktree_path(path: &Path, local_home: Option<&Path>) -> String {
    if path.as_os_str().is_empty() {
        return String::new();
    }
    if let Some(home) = local_home
        && let Ok(relative) = path.strip_prefix(home)
    {
        return if relative.as_os_str().is_empty() {
            "~".into()
        } else {
            format!("~/{}", relative.display())
        };
    }
    path.display().to_string()
}

/// What has to be true on the remote before the request can be opened: Hive does not push.
pub(super) fn pull_request_hint(branch: &str) -> String {
    let branch = if branch.is_empty() {
        "The branch".to_owned()
    } else {
        format!("Branch {branch}")
    };
    format!(
        "{branch} must already be committed and pushed. Hive opens the request with your gh or glab sign-in and does not push for you."
    )
}

#[cfg(test)]
mod tests;
