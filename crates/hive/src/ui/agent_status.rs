//! How an agent's status looks wherever Hive shows it: the sidebar's cards, a terminal tab and
//! the tiles of a split tab wear the same icon and color.

use std::time::Duration;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::motion::Transition;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::*;
use hive_core::agent::AgentStatus;

use crate::ui::entrance::entering_with;

/// The green of what is alive: a worktree with an open terminal, an agent at work (Tailwind
/// emerald-500, as in Orca).
pub(crate) const ACTIVE_COLOR: u32 = 0x10b981;
/// A new status icon grows from this scale to its own size while it fades in, never past it.
const ARRIVAL_SCALE: f32 = 0.85;
const ARRIVAL_DURATION: Duration = Duration::from_millis(220);
/// From the most pressing down; an idle agent speaks only when no other does.
const PRECEDENCE: [AgentStatus; 5] = [
    AgentStatus::Failed,
    AgentStatus::WaitingApproval,
    AgentStatus::WaitingInput,
    AgentStatus::Working,
    AgentStatus::Done,
];

/// The status that speaks for several agents at once, in a worktree's strip or a tab of
/// tiles: whoever needs the user most, then work under way, then a finished turn.
pub(crate) fn foremost(statuses: impl IntoIterator<Item = AgentStatus>) -> AgentStatus {
    let statuses: Vec<AgentStatus> = statuses.into_iter().collect();
    PRECEDENCE
        .into_iter()
        .find(|status| statuses.contains(status))
        .unwrap_or(AgentStatus::Idle)
}

pub(crate) fn color(status: AgentStatus, cx: &App) -> Hsla {
    let theme = cx.theme();
    match status {
        AgentStatus::Working => rgb(ACTIVE_COLOR).into(),
        AgentStatus::WaitingInput | AgentStatus::WaitingApproval => theme.warning,
        AgentStatus::Done => theme.success,
        AgentStatus::Failed => theme.danger,
        AgentStatus::Idle => theme.muted_foreground,
    }
}

/// The icon of `status` in `slot`, for the caller to size. A changed status replaces the old
/// icon at once and grows and fades in from nothing. An agent works for minutes, so its
/// indicator steps: a per-frame spinner would redraw the window at display rate the whole
/// time. `working` builds that indicator from the stepped spinner of whoever draws the icon,
/// one clock for all the icons it draws.
pub(crate) fn icon(
    slot: impl Into<ElementId>,
    status: AgentStatus,
    working: impl FnOnce(&App) -> Icon,
    window: &mut Window,
    cx: &mut App,
) -> Icon {
    let grow = Transition::new(ARRIVAL_DURATION).ease(ease_out_quint());
    let arrived = entering_with(slot, status, grow, window, cx);
    let scale = ARRIVAL_SCALE + (1. - ARRIVAL_SCALE) * arrived;
    let glyph = match status {
        // The spinner turns already; a scale would replace its rotation.
        AgentStatus::Working => None,
        AgentStatus::WaitingInput | AgentStatus::WaitingApproval => Some(Lucide::CircleAlert),
        AgentStatus::Done => Some(Lucide::CircleCheck),
        AgentStatus::Failed => Some(Lucide::CircleX),
        AgentStatus::Idle => Some(Lucide::Circle),
    };
    let icon = match glyph {
        Some(glyph) => Icon::new(glyph).transform(Transformation::scale(size(scale, scale))),
        None => working(cx),
    };
    icon.text_color(color(status, cx).opacity(arrived))
}

#[cfg(test)]
mod tests {
    use super::foremost;
    use hive_core::agent::AgentStatus::*;

    #[test]
    fn whoever_needs_the_user_most_speaks_for_the_group() {
        assert_eq!(foremost([]), Idle);
        assert_eq!(foremost([Idle, Idle]), Idle);
        assert_eq!(foremost([Idle, Done]), Done);
        assert_eq!(foremost([Done, Working, Idle]), Working);
        assert_eq!(foremost([Working, WaitingInput, Done]), WaitingInput);
        assert_eq!(foremost([WaitingInput, WaitingApproval]), WaitingApproval);
        assert_eq!(foremost([Working, WaitingApproval, Failed, Done]), Failed);
    }
}
