//! The Hive menu in the macOS menu bar. It stays while every window is closed, so each
//! command that shows a window brings Hive forward first. While dictation anywhere is under
//! way the icon shows it: the loudness while recording, moving dots while the text comes.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::*;
use objc2::rc::Retained;
use objc2_app_kit::NSImage;

use crate::state::global_dictation::{GlobalDictation, Stage};
use crate::status_item::{Entry, StatusItem, template_image};
use crate::ui::app_menu::CheckForUpdates;

/// Hive's mark, the same drawing as the app icon's.
const MARK: &[u8] = include_bytes!("../../assets/icons/Hive.icon/Assets/mark.svg");
/// Steps of the loudness meter above silence; a finer meter would redraw the bar for nothing.
const LEVEL_STEPS: u8 = 4;
const BUSY_FRAMES: u8 = 3;
const BUSY_FRAME_TIME: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    ToggleDictation,
    RetryDictation,
    OpenHive,
    Settings,
    DictationSettings,
    CheckForUpdates,
    Quit,
}

impl Command {
    /// Every command; a menu item's tag is its command's place here.
    const ALL: [Command; 7] = [
        Command::ToggleDictation,
        Command::RetryDictation,
        Command::OpenHive,
        Command::Settings,
        Command::DictationSettings,
        Command::CheckForUpdates,
        Command::Quit,
    ];

    fn tag(self) -> isize {
        Self::ALL
            .iter()
            .position(|command| *command == self)
            .expect("every command is in ALL") as isize
    }

    fn from_tag(tag: isize) -> Option<Command> {
        usize::try_from(tag)
            .ok()
            .and_then(|ix| Self::ALL.get(ix).copied())
    }

    fn entry(self, title: &'static str) -> Entry {
        Entry::Item {
            title,
            tag: self.tag(),
            enabled: true,
        }
    }
}

/// What the menu shows of dictation anywhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Dictating {
    stage: Stage,
    can_retry: bool,
}

/// The menu, top to bottom.
fn entries(dictating: Dictating) -> Vec<Entry> {
    let toggle = match dictating.stage {
        Stage::Rest => Command::ToggleDictation.entry("Start Dictation"),
        Stage::Opening | Stage::Recording => Command::ToggleDictation.entry("Stop Dictation"),
        Stage::Transcribing => Entry::Item {
            title: "Transcribing…",
            tag: Command::ToggleDictation.tag(),
            enabled: false,
        },
    };
    let mut entries = vec![toggle];
    if dictating.can_retry {
        entries.push(Command::RetryDictation.entry("Retry Last Dictation"));
    }
    entries.extend([
        Entry::Separator,
        Command::OpenHive.entry("Open Hive"),
        Command::Settings.entry("Settings…"),
        Command::DictationSettings.entry("Dictation Settings…"),
        Command::CheckForUpdates.entry("Check for Updates…"),
        Entry::Separator,
        Command::Quit.entry("Quit Hive"),
    ]);
    entries
}

/// The picture in the menu bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Look {
    Mark,
    /// Recording, at this step of loudness from 0 to [`LEVEL_STEPS`].
    Level(u8),
    /// Waiting for the microphone or the text, at this frame of the dots.
    Busy(u8),
}

fn level_step(level: f32) -> u8 {
    (level.clamp(0., 1.) * f32::from(LEVEL_STEPS)).round() as u8
}

/// Five bars, the middle one tallest, all as loud as the latest reading.
fn level_svg(step: u8) -> String {
    let loudness = 0.25 + 0.75 * f32::from(step.min(LEVEL_STEPS)) / f32::from(LEVEL_STEPS);
    let bars: String = [0.45, 0.75, 1.0, 0.75, 0.45]
        .iter()
        .enumerate()
        .map(|(ix, shape)| {
            let height = (14. * shape * loudness).max(2.);
            let x = 1.5 + 3.25 * ix as f32;
            let y = 9. - height / 2.;
            format!(r#"<rect x="{x}" y="{y}" width="2" height="{height}" rx="1"/>"#)
        })
        .collect();
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18">{bars}</svg>"#)
}

/// Three dots, the one at `frame` solid.
fn busy_svg(frame: u8) -> String {
    let dots: String = (0..BUSY_FRAMES)
        .map(|ix| {
            let opacity = if ix == frame % BUSY_FRAMES { 1.0 } else { 0.35 };
            let x = 4 + 5 * u32::from(ix);
            format!(r#"<circle cx="{x}" cy="9" r="2" fill-opacity="{opacity}"/>"#)
        })
        .collect();
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18">{dots}</svg>"#)
}

/// The menu bar item and what it shows now.
struct Bar {
    item: StatusItem,
    entries: Vec<Entry>,
    look: Look,
    images: HashMap<Look, Retained<NSImage>>,
    /// Moves the dots while busy; dropping it stops them.
    busy: Option<Task<()>>,
}

impl Bar {
    fn show(&mut self, look: Look) {
        if look == self.look {
            return;
        }
        let image = match self.images.entry(look) {
            std::collections::hash_map::Entry::Occupied(drawn) => drawn.into_mut(),
            std::collections::hash_map::Entry::Vacant(slot) => {
                let svg = match look {
                    Look::Mark => MARK.to_vec(),
                    Look::Level(step) => level_svg(step).into_bytes(),
                    Look::Busy(frame) => busy_svg(frame).into_bytes(),
                };
                let Some(image) = template_image(&svg) else {
                    tracing::warn!(?look, "macOS could not draw the menu bar icon");
                    return;
                };
                slot.insert(image)
            }
        };
        self.item.set_image(image);
        self.look = look;
    }

    fn set_menu(&mut self, entries: Vec<Entry>) {
        if entries != self.entries {
            self.item.set_menu(&entries);
            self.entries = entries;
        }
    }
}

/// Puts Hive in the menu bar. The task runs the commands picked there and the subscription
/// keeps the menu and the icon in step with dictation; dropping both takes the item out.
pub(crate) fn init(
    global: &Entity<GlobalDictation>,
    cx: &mut App,
) -> Result<(Task<()>, Subscription), &'static str> {
    let (sender, choices) = async_channel::unbounded();
    let item = StatusItem::new(MARK, sender)?;
    let rest = Dictating {
        stage: Stage::Rest,
        can_retry: false,
    };
    item.set_menu(&entries(rest));
    let bar = Rc::new(RefCell::new(Bar {
        item,
        entries: entries(rest),
        look: Look::Mark,
        images: HashMap::new(),
        busy: None,
    }));
    let follow = {
        let bar = bar.clone();
        cx.observe(global, move |global, cx| follow(&bar, &global, cx))
    };
    let commands = cx.spawn(async move |cx| {
        let _bar = bar;
        while let Ok(tag) = choices.recv().await {
            match Command::from_tag(tag) {
                Some(command) => cx.update(|cx| run(command, cx)),
                None => tracing::warn!(tag, "menu bar item sent an unknown command"),
            }
        }
    });
    Ok((commands, follow))
}

fn follow(bar: &Rc<RefCell<Bar>>, global: &Entity<GlobalDictation>, cx: &mut App) {
    let state = global.read(cx);
    let dictating = Dictating {
        stage: state.stage(),
        can_retry: state.can_retry(cx),
    };
    let level = state.level(cx);
    let mut shown = bar.borrow_mut();
    shown.set_menu(entries(dictating));
    match dictating.stage {
        Stage::Rest => {
            shown.busy = None;
            shown.show(Look::Mark);
        }
        Stage::Recording => {
            shown.busy = None;
            shown.show(Look::Level(level_step(level.unwrap_or(0.))));
        }
        Stage::Opening | Stage::Transcribing if shown.busy.is_none() => {
            shown.show(Look::Busy(0));
            let bar = bar.clone();
            shown.busy = Some(cx.spawn(async move |cx| {
                for frame in (1..).map(|tick: u32| (tick % u32::from(BUSY_FRAMES)) as u8) {
                    cx.background_executor().timer(BUSY_FRAME_TIME).await;
                    bar.borrow_mut().show(Look::Busy(frame));
                }
            }));
        }
        Stage::Opening | Stage::Transcribing => {}
    }
}

fn run(command: Command, cx: &mut App) {
    let global = crate::app::AppState::get(cx).global_dictation.clone();
    match command {
        // Dictation is for the app in front, so it leaves that app active.
        Command::ToggleDictation => return global.update(cx, GlobalDictation::toggle),
        Command::RetryDictation => return global.update(cx, GlobalDictation::retry),
        _ => {}
    }
    // A menu bar click leaves another app active; whatever opens now must come to the front.
    cx.activate(true);
    match command {
        Command::OpenHive => crate::show_main_window(cx),
        Command::Settings => crate::ui::settings::open(cx),
        Command::DictationSettings => crate::ui::settings::open_dictation(cx),
        Command::CheckForUpdates => cx.dispatch_action(&CheckForUpdates),
        Command::Quit => cx.quit(),
        Command::ToggleDictation | Command::RetryDictation => {}
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BUSY_FRAMES, Command, Dictating, Entry, LEVEL_STEPS, busy_svg, entries, level_step,
        level_svg,
    };
    use crate::state::global_dictation::Stage;

    fn at(stage: Stage, can_retry: bool) -> Vec<Entry> {
        entries(Dictating { stage, can_retry })
    }

    fn titles(entries: &[Entry]) -> Vec<&'static str> {
        entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Item { title, .. } => Some(*title),
                Entry::Separator => None,
            })
            .collect()
    }

    #[test]
    fn every_menu_item_sends_back_a_command_and_no_command_is_offered_twice() {
        let entries = at(Stage::Rest, true);
        let mut tags: Vec<isize> = entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Item { tag, .. } => Some(*tag),
                Entry::Separator => None,
            })
            .collect();
        for tag in &tags {
            assert!(Command::from_tag(*tag).is_some());
        }
        let listed = tags.len();
        tags.dedup();
        assert_eq!(tags.len(), listed);
        assert_eq!(tags.len(), Command::ALL.len());
        assert_eq!(Command::from_tag(-1), None);
        assert_eq!(Command::from_tag(Command::ALL.len() as isize), None);
    }

    #[test]
    fn dictation_starts_at_rest_stops_while_recording_and_waits_for_the_text() {
        assert_eq!(titles(&at(Stage::Rest, false))[0], "Start Dictation");
        assert_eq!(titles(&at(Stage::Opening, false))[0], "Stop Dictation");
        assert_eq!(titles(&at(Stage::Recording, false))[0], "Stop Dictation");
        let busy = at(Stage::Transcribing, false);
        assert!(matches!(
            busy[0],
            Entry::Item {
                title: "Transcribing…",
                enabled: false,
                ..
            }
        ));
    }

    #[test]
    fn retry_is_offered_only_for_a_kept_recording_and_quit_is_set_apart_last() {
        assert!(!titles(&at(Stage::Rest, false)).contains(&"Retry Last Dictation"));
        assert_eq!(titles(&at(Stage::Rest, true))[1], "Retry Last Dictation");
        let entries = at(Stage::Rest, false);
        assert_eq!(titles(&entries).last(), Some(&"Quit Hive"));
        assert_eq!(entries[entries.len() - 2], Entry::Separator);
    }

    #[test]
    fn the_meter_has_a_step_for_silence_and_each_loudness() {
        assert_eq!(level_step(0.), 0);
        assert_eq!(level_step(-1.), 0);
        assert_eq!(level_step(0.5), LEVEL_STEPS / 2);
        assert_eq!(level_step(7.), LEVEL_STEPS);
        assert_ne!(level_svg(0), level_svg(LEVEL_STEPS));
        assert_eq!(level_svg(LEVEL_STEPS + 3), level_svg(LEVEL_STEPS));
    }

    #[test]
    fn each_busy_frame_lights_its_own_dot() {
        let frames: Vec<String> = (0..BUSY_FRAMES).map(busy_svg).collect();
        for (ix, frame) in frames.iter().enumerate() {
            assert_eq!(frame.matches(r#"fill-opacity="1""#).count(), 1);
            assert!(!frames[..ix].contains(frame));
        }
        assert_eq!(busy_svg(BUSY_FRAMES), frames[0]);
    }
}
