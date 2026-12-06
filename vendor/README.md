# gpui-component

Hive builds the published gpui-component 0.9.0 source with a local Cargo patch. The original crate checksum is `45bbfdba0efa392190f2fd446ec311325302eb047d5ce45dc1bcf189cb18f5eb`. Its license is in the package directory. [Upstream source](https://github.com/longbridge/gpui-kit/tree/7591a35eced761e3613c01e71ff04c10129dae1a/crates/component)

The diff changes are confined to `src/diff/{document,mod,state}.rs`. The review needs the widget's measured list for smooth scrolling, stable keys for two versions of the same path, per-file loading/error notices, and the identity of the document containing a text selection. Previously highlighted documents retain their syntax presentation when another patch arrives.

`src/input/{input,editor}.rs` add `capable_context_menu`: like `context_menu`, it replaces the built-in right-click menu, but its builder also gets the `InputContextMenuCapabilities` (selection, read-only, definition, code actions), so Hive's editor menu keeps the built-in availability rules while adding its own item and Lucide icons the crate's reduced `IconName` lacks. The built-in menu itself is unchanged.

`src/input/{input,editor}.rs` also add `text_overlay`: an element laid over a multi-line input's text area, inside the box below the search panel rather than over the whole input. Hive's sticky scroll header sits there, so an open Find bar no longer hides under it.

`src/input/popovers/{mod,hover_popover}.rs` keep the editor's hover, diagnostic and completion-doc popovers readable. Their compact code blocks get no border and no language label (empty `code_block_actions` suppress it; the label needs the block's top padding the popover removes), and the surfaces drop `.shadow_md()`, which replaced the ring `popover_style` draws as their only edge.

`src/native_menu/macos.rs` asks AppKit to keep each menu item's image (`preferredImageVisibility = .visible`). From macOS 27 `NSMenu` hides item images unless the item opts in, so the icons passed to `NativeMenu::menu_with_icon*` never appeared. The property is set only where the system has it.

Popovers and menus fade out as well as in. `src/popover.rs` hosts `Popover` on `gpui_base::Popup` + `PopoverState` + `Presence` instead of `gpui_base::Popover`, which drops its content in the frame it closes; `PopoverState` still owns the open state, focus and the deferred-popover registration. The public `popup_presence` and `popup_motion` (Hive's floating cards use them too) fade a surface in over the theme's `duration_fast` while it rises `distance_short`, play that backwards on close, and lay a pointer shield over a surface that is leaving. `src/menu/dropdown_menu.rs` keeps the dismissed `PopupMenu` in the content's element state, so it is released once the content stops rendering, and ignores a dismissal from a menu that is already closing (the press that reopens the dropdown reaches the fading menu as a press outside it). `src/menu/context_menu.rs` counts openings, draws the menu until its presence is absent, releases it then, and blurs a dismissed menu that still holds focus. The crate's own tests do not build outside the upstream repository; Hive covers this in `crates/hive/src/ui/menu_motion_tests.rs`. On a gpui-kit upgrade, re-diff the host against `gpui_base::Popover::render` and its two key-context names.

The window's focused-input registry holds a weak reference so that closing the last editor releases its buffer and undo history. A context menu acquires its own reference for the duration of its actions. The Tree-sitter folding adapter seeks to the edited byte range when updating fold candidates. Recheck these changes on a gpui-kit upgrade.

# core-text

Hive uses the source and licenses from core-text 21.0.0, crate SHA-256 `a593227b66cbd4007b2a050dfdd9e1d1318311409c8d600dc82ba1b15ca9c130`. The backport applies the Create Rule in `CTFontCollection::get_descriptors`. Three elided lifetimes in `run.rs` are made explicit for Hive's toolchain. Remove this patch when the font stack can use a published version containing the fix. [Upstream fix](https://github.com/servo/core-foundation-rs/pull/746)
