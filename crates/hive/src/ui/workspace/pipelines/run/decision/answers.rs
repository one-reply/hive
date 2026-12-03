//! What the user answers about each open issue at a repair decision: fix it, fix it with a
//! note, or, for a finding, accept it as it is.
use super::*;
use crate::ui::segmented::tinted_segmented;
use gpui_kit::base::motion::{MotionReveal, Transition, transition};
use hive_core::pipeline::{Resolution, Verdict};
use std::time::Duration;

/// How long a note takes to unfold under its choice.
const NOTE_UNFOLD: Duration = Duration::from_millis(220);
/// Room around a note for its focus ring, which the reveal would otherwise clip.
const RING_ROOM: Pixels = px(4.);

/// What happens to one open issue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Choice {
    Fix,
    /// Fix, with a note the developer reads right under the issue.
    Note,
    /// Accept as it is. Only a finding can be: a failed check is always repaired.
    Dismiss,
}

impl Choice {
    /// A color apiece, so the three read apart at a glance: green fixes, blue adds a word,
    /// red lets the finding go.
    fn tint(self, cx: &App) -> Hsla {
        match self {
            Self::Fix => cx.theme().success,
            Self::Note => cx.theme().info,
            Self::Dismiss => cx.theme().danger,
        }
    }
}

const FINDING_CHOICES: [(Choice, Lucide, &str); 3] = [
    (Choice::Fix, Lucide::Wrench, "Fix"),
    (Choice::Note, Lucide::MessageSquareText, "Fix with note"),
    (Choice::Dismiss, Lucide::Ban, "Dismiss"),
];

/// One choice and one note per open finding, then per failed check, in the run's order.
pub(super) struct Answers {
    findings: usize,
    choices: Vec<Choice>,
    /// The choice that last asked for each note, so a field folding away keeps its label.
    asked: Vec<Choice>,
    notes: Vec<Entity<TextareaState>>,
}

impl Answers {
    /// Every issue starts as one to fix: that is what the review asked for.
    pub(super) fn new(findings: usize, checks: usize, window: &mut Window, cx: &mut App) -> Self {
        let issues = findings + checks;
        Self {
            findings,
            choices: vec![Choice::Fix; issues],
            asked: vec![Choice::Note; issues],
            notes: (0..issues)
                .map(|_| cx.new(|cx| TextareaState::new(window, cx).rows(2)))
                .collect(),
        }
    }

    /// The resolution the answers make, or the first finding dismissed without a reason.
    pub(super) fn resolution(&self, cx: &App) -> Result<Resolution, usize> {
        let notes: Vec<String> = self
            .notes
            .iter()
            .map(|note| note.read(cx).value().to_string())
            .collect();
        resolve(&self.choices, &notes, self.findings)
    }

    #[cfg(test)]
    pub(super) fn choose(&mut self, ix: usize, choice: Choice) {
        self.choices[ix] = choice;
    }

    #[cfg(test)]
    pub(super) fn note(&self, ix: usize) -> &Entity<TextareaState> {
        &self.notes[ix]
    }
}

/// The resolution of `choices` with their `notes`, of which the first `findings` are about
/// findings and the rest about failed checks; or the first dismissal without a reason. A
/// note typed and then switched back to a plain fix is not sent.
pub(super) fn resolve(
    choices: &[Choice],
    notes: &[String],
    findings: usize,
) -> Result<Resolution, usize> {
    let mut resolution = Resolution::default();
    for (ix, (choice, note)) in choices.iter().zip(notes).enumerate() {
        let note = match choice {
            Choice::Fix => String::new(),
            Choice::Note | Choice::Dismiss => note.trim().to_owned(),
        };
        if ix >= findings {
            resolution.checks.push(note);
            continue;
        }
        resolution.findings.push(match choice {
            Choice::Dismiss if note.is_empty() => return Err(ix),
            Choice::Dismiss => Verdict::Dismiss(note),
            Choice::Fix | Choice::Note => Verdict::Fix(note),
        });
    }
    Ok(resolution)
}

/// How many issues `resolution` sends back to be fixed.
fn fixes(resolution: &Resolution) -> usize {
    let findings = resolution.findings.iter();
    let fixed = findings.filter(|verdict| matches!(verdict, Verdict::Fix(_)));
    fixed.count() + resolution.checks.len()
}

/// The apply button's words: what applying `resolution` sets off.
pub(super) fn apply_label(resolution: &Resolution) -> String {
    match fixes(resolution) {
        0 => "Dismiss and continue".into(),
        n => format!("Send {} back for repair", count(n, "issue", "issues")),
    }
}

/// What follows the apply button, said under it.
pub(super) fn consequence(resolution: &Resolution) -> &'static str {
    if fixes(resolution) == 0 {
        "The run moves past this review. The review that raised a dismissed finding is asked \
         not to raise it again."
    } else {
        "The developer gets the issues to fix with your notes, then the checks and the reviews \
         run again. This round is not counted against the review."
    }
}

/// The choice for open issue `ix` and, once that choice takes one, its note, which unfolds
/// under it.
pub(super) fn controls(answers: &Entity<Answers>, ix: usize, w: &mut Window, cx: &mut App) -> Div {
    let state = answers.read(cx);
    let finding = ix < state.findings;
    let current = state.choices[ix];
    let asked = state.asked[ix];
    let note = state.notes[ix].clone();
    let offered = if finding {
        &FINDING_CHOICES[..]
    } else {
        &FINDING_CHOICES[..2]
    };
    let tinted: Vec<_> = offered
        .iter()
        .map(|&(choice, icon, label)| (choice, icon, label, choice.tint(cx)))
        .collect();
    let set = {
        let (answers, note) = (answers.clone(), note.clone());
        move |choice, window: &mut Window, cx: &mut App| {
            answers.update(cx, |answers, cx| {
                answers.choices[ix] = choice;
                if choice != Choice::Fix {
                    answers.asked[ix] = choice;
                }
                cx.notify();
            });
            if choice != Choice::Fix {
                note.focus_handle(cx).focus(window, cx);
            }
        }
    };
    let unfolded = transition(
        ElementId::from(("decision-note-unfolded", ix)),
        if current == Choice::Fix { 0. } else { 1.0_f32 },
        Transition::new(NOTE_UNFOLD).ease(ease_in_out),
        w,
        cx,
    );
    let controls = v_flex().child(div().flex().child(tinted_segmented(
        format!("decision-verdict-{ix}"),
        tinted,
        current,
        set,
        w,
        cx,
    )));
    // Once folded the field leaves the tree, so Tab never lands on something invisible.
    if unfolded == 0. {
        return controls;
    }
    let label = match asked {
        Choice::Dismiss => h_flex()
            .gap_0p5()
            .child(subtle("Why it can stay as it is", cx))
            .child(required_mark(cx)),
        Choice::Fix | Choice::Note => h_flex().child(subtle("Note for the developer", cx)),
    };
    // The reveal lays its child out as its own root and clips it: the full width keeps the
    // field from shrinking to its text, and the padding leaves room for the focus ring.
    let field = v_flex()
        .w_full()
        .px(RING_ROOM)
        .pt_2()
        .pb(RING_ROOM)
        .gap_1()
        .opacity(unfolded)
        .child(label)
        .child(TextField::textarea(Textarea::new(&note), &note, cx));
    controls.child(div().mx(-RING_ROOM).child(MotionReveal::new(
        ("decision-note", ix),
        unfolded,
        field.into_any_element(),
    )))
}
