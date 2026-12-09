//! The Hive menu in the macOS menu bar. It stays while every window is closed, so each
//! command brings Hive forward before it shows anything.

use gpui_kit::*;

use crate::status_item::{Entry, StatusItem};
use crate::ui::app_menu::CheckForUpdates;

/// Hive's mark, the same drawing as the app icon's.
const MARK: &[u8] = include_bytes!("../../assets/icons/Hive.icon/Assets/mark.svg");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    OpenHive,
    Settings,
    CheckForUpdates,
    Quit,
}

impl Command {
    /// Every command; a menu item's tag is its command's place here.
    const ALL: [Command; 4] = [
        Command::OpenHive,
        Command::Settings,
        Command::CheckForUpdates,
        Command::Quit,
    ];

    fn title(self) -> &'static str {
        match self {
            Command::OpenHive => "Open Hive",
            Command::Settings => "Settings…",
            Command::CheckForUpdates => "Check for Updates…",
            Command::Quit => "Quit Hive",
        }
    }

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

    fn entry(self) -> Entry {
        Entry::Item {
            title: self.title(),
            tag: self.tag(),
        }
    }
}

/// The menu, top to bottom.
fn entries() -> Vec<Entry> {
    vec![
        Command::OpenHive.entry(),
        Command::Settings.entry(),
        Command::CheckForUpdates.entry(),
        Entry::Separator,
        Command::Quit.entry(),
    ]
}

/// Puts Hive in the menu bar. The task runs the commands picked there; dropping it takes
/// the item out of the bar.
pub(crate) fn init(cx: &mut App) -> Result<Task<()>, &'static str> {
    let (sender, choices) = async_channel::unbounded();
    let item = StatusItem::new(MARK, sender)?;
    item.set_menu(&entries());
    Ok(cx.spawn(async move |cx| {
        let _item = item;
        while let Ok(tag) = choices.recv().await {
            match Command::from_tag(tag) {
                Some(command) => cx.update(|cx| run(command, cx)),
                None => tracing::warn!(tag, "menu bar item sent an unknown command"),
            }
        }
    }))
}

fn run(command: Command, cx: &mut App) {
    // A menu bar click leaves another app active; whatever opens now must come to the front.
    cx.activate(true);
    match command {
        Command::OpenHive => crate::show_main_window(cx),
        Command::Settings => crate::ui::settings::open(cx),
        Command::CheckForUpdates => cx.dispatch_action(&CheckForUpdates),
        Command::Quit => cx.quit(),
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, Entry, entries};

    #[test]
    fn every_menu_item_sends_back_its_own_command() {
        for entry in entries() {
            if let Entry::Item { title, tag } = entry {
                let command = Command::from_tag(tag).expect("tag of a listed command");
                assert_eq!(command.title(), title);
            }
        }
        assert_eq!(Command::from_tag(-1), None);
        assert_eq!(Command::from_tag(Command::ALL.len() as isize), None);
    }

    #[test]
    fn the_menu_offers_every_command_once_with_quit_set_apart_last() {
        let entries = entries();
        for command in Command::ALL {
            let times = entries
                .iter()
                .filter(|entry| **entry == command.entry())
                .count();
            assert_eq!(times, 1, "{command:?}");
        }
        assert_eq!(entries.last(), Some(&Command::Quit.entry()));
        assert_eq!(entries[entries.len() - 2], Entry::Separator);
    }
}
