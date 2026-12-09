//! Hive's item in the macOS menu bar: an icon and a menu. Picking a menu item sends its tag
//! down a channel: Cocoa callbacks never borrow GPUI entities (wiki/decisions/sparkle-updates.md).

use async_channel::Sender;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{
    AnyThread as _, DefinedClass as _, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    sel,
};
use objc2_app_kit::{
    NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem, NSVariableStatusItemLength,
};
use objc2_foundation::{NSData, NSObject, NSObjectProtocol, NSSize, NSString};

/// Menu bar icons are drawn at 18 points; the bar is 22 tall on every Mac Hive runs on.
const ICON_SIZE: f64 = 18.;
const ICON_LABEL: &str = "Hive";
/// Shown when the mark cannot be drawn, so the item never vanishes from the bar.
const FALLBACK_SYMBOL: &str = "hexagon.fill";

/// A line of the menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Entry {
    /// Picking it sends `tag`.
    Item {
        title: &'static str,
        tag: isize,
        /// A disabled item shows what is under way without offering it.
        enabled: bool,
        /// The keys shown at the right of the item.
        keys: Option<gpui_kit::Keystroke>,
    },
    Separator,
}

define_class!(
    // NSObject imposes no subclassing requirements. A menu item holds its target weakly, so
    // `StatusItem` keeps it.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = Sender<isize>]
    #[name = "HiveStatusMenuTarget"]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(choose:))]
        fn choose(&self, item: &NSMenuItem) {
            // A closed receiver means the application is exiting.
            let _ = self.ivars().try_send(item.tag());
        }
    }
);

impl Target {
    fn new(sender: Sender<isize>, main_thread: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(main_thread).set_ivars(sender);
        // NSObject's initializer returns the retained instance with our Rust ivars intact.
        unsafe { msg_send![super(this), init] }
    }
}

/// The item in the menu bar. Dropping it takes the icon out of the bar.
pub(crate) struct StatusItem {
    item: Retained<NSStatusItem>,
    target: Retained<Target>,
    main_thread: MainThreadMarker,
}

impl StatusItem {
    /// Puts Hive's mark in the menu bar; menu choices go to `choices` as their tags.
    pub(crate) fn new(mark: &[u8], choices: Sender<isize>) -> Result<Self, &'static str> {
        let main_thread =
            MainThreadMarker::new().ok_or("The menu bar item requires the main thread")?;
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        let button = item
            .button(main_thread)
            .ok_or("macOS gave the menu bar item no button")?;
        let image = template_image(mark)
            .or_else(symbol)
            .ok_or("No menu bar icon")?;
        button.setImage(Some(&image));
        Ok(Self {
            item,
            target: Target::new(choices, main_thread),
            main_thread,
        })
    }

    /// Shows `image` in the menu bar in place of the one there.
    pub(crate) fn set_image(&self, image: &NSImage) {
        if let Some(button) = self.item.button(self.main_thread) {
            button.setImage(Some(image));
        }
    }

    /// Replaces the menu with `entries`.
    pub(crate) fn set_menu(&self, entries: &[Entry]) {
        let menu = NSMenu::new(self.main_thread);
        // Items are enabled by having a tag here, not by AppKit asking the responder chain.
        menu.setAutoenablesItems(false);
        for entry in entries {
            menu.addItem(&self.menu_item(entry));
        }
        self.item.setMenu(Some(&menu));
    }

    fn menu_item(&self, entry: &Entry) -> Retained<NSMenuItem> {
        let Entry::Item {
            title,
            tag,
            enabled,
            keys,
        } = entry
        else {
            return NSMenuItem::separatorItem(self.main_thread);
        };
        let item = NSMenuItem::new(self.main_thread);
        item.setTitle(&NSString::from_str(title));
        item.setTag(*tag);
        item.setEnabled(*enabled);
        if let Some((key, modifiers)) = keys.as_ref().and_then(key_equivalent) {
            item.setKeyEquivalent(&NSString::from_str(&key));
            // SAFETY: the mask is an `NSUInteger` of `NSEventModifierFlags` bits.
            unsafe {
                let _: () = msg_send![&*item, setKeyEquivalentModifierMask: modifiers];
            }
        }
        // SAFETY: `Target` answers `choose:`, which takes the menu item, and lives as long as
        // `self`, which owns the menu through the status item.
        unsafe {
            item.setTarget(Some(&self.target as &AnyObject));
            item.setAction(Some(sel!(choose:)));
        }
        item
    }
}

const SHIFT_MASK: usize = 1 << 17;
const CONTROL_MASK: usize = 1 << 18;
const OPTION_MASK: usize = 1 << 19;
const COMMAND_MASK: usize = 1 << 20;
/// `NSF1FunctionKey`; F2 to F19 follow it.
const F1_KEY: u32 = 0xF704;

/// The key and modifier mask AppKit draws for `keys`, when it has a character for the key.
fn key_equivalent(keys: &gpui_kit::Keystroke) -> Option<(String, usize)> {
    let key = match keys.key.as_str() {
        "space" => " ".to_owned(),
        single if single.chars().count() == 1 => single.to_owned(),
        other => {
            let number: u32 = other.strip_prefix('f')?.parse().ok()?;
            char::from_u32(F1_KEY + number.checked_sub(1)?)?.to_string()
        }
    };
    let held = &keys.modifiers;
    let modifiers = [
        (held.shift, SHIFT_MASK),
        (held.control, CONTROL_MASK),
        (held.alt, OPTION_MASK),
        (held.platform, COMMAND_MASK),
    ]
    .into_iter()
    .filter(|(on, _)| *on)
    .fold(0, |mask, (_, bit)| mask | bit);
    Some((key, modifiers))
}

/// An SVG drawing as a template image, which macOS tints to suit a light or dark menu bar.
pub(crate) fn template_image(svg: &[u8]) -> Option<Retained<NSImage>> {
    let image = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(svg))?;
    Some(sized(image))
}

fn symbol() -> Option<Retained<NSImage>> {
    NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(FALLBACK_SYMBOL),
        Some(&NSString::from_str(ICON_LABEL)),
    )
    .map(sized)
}

fn sized(image: Retained<NSImage>) -> Retained<NSImage> {
    image.setSize(NSSize::new(ICON_SIZE, ICON_SIZE));
    image.setTemplate(true);
    image.setAccessibilityDescription(Some(&NSString::from_str(ICON_LABEL)));
    image
}

#[cfg(test)]
mod tests {
    use super::{COMMAND_MASK, CONTROL_MASK, OPTION_MASK, SHIFT_MASK, key_equivalent};
    use gpui_kit::{Keystroke, OperatingSystem};

    fn keys(text: &str) -> Keystroke {
        Keystroke::parse_with_os(text, OperatingSystem::Mac).expect("valid keystroke")
    }

    #[test]
    fn a_menu_item_shows_the_key_and_every_held_modifier() {
        assert_eq!(
            key_equivalent(&keys("cmd-q")),
            Some(("q".into(), COMMAND_MASK))
        );
        assert_eq!(
            key_equivalent(&keys("cmd-,")),
            Some((",".into(), COMMAND_MASK))
        );
        assert_eq!(
            key_equivalent(&keys("ctrl-alt-shift-space")),
            Some((" ".into(), SHIFT_MASK | CONTROL_MASK | OPTION_MASK))
        );
        assert_eq!(key_equivalent(&keys("f5")), Some(("\u{F708}".into(), 0)));
    }

    #[test]
    fn a_key_appkit_has_no_character_for_shows_nothing() {
        assert_eq!(key_equivalent(&keys("cmd-enter")), None);
        assert_eq!(key_equivalent(&keys("f0")), None);
    }
}
