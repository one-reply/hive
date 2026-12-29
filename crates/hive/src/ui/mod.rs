//! GPUI views. Each view observes only the state entity it renders.

pub(crate) mod agent_logo;
pub(crate) mod agent_status;
pub mod app_menu;
pub(crate) mod code_reference;
pub(crate) mod conflict_panel;
#[cfg(test)]
mod control_motion_tests;
pub(crate) mod copied;
pub(crate) mod count;
pub(crate) mod destructive;
mod dialog;
pub(crate) mod dictation;
pub(crate) mod dictation_overlay;
pub(crate) mod diff_panel;
mod diff_view;
mod disclosure;
pub(crate) mod editor_panel;
pub(crate) mod entrance;
pub(crate) mod excerpts;
pub(crate) mod files_panel;
pub(crate) mod floating_card;
mod git_controls;
pub(crate) mod git_panel;
pub(crate) mod hover;
pub(crate) mod hover_card;
pub(crate) mod key_hint;
pub mod keymap;
mod list_motion;
pub(crate) mod list_scroll;
mod loading;
#[cfg(test)]
mod menu_motion_tests;
mod merge_dialog;
pub(crate) mod new_tab;
pub(crate) mod project_badge;
mod pull_request_dialog;
pub(crate) mod release_notes;
pub(crate) mod rename_dialog;
pub(crate) mod segmented;
pub mod settings;
pub mod sidebar;
pub(crate) mod stage_role;
pub mod status_bar;
pub(crate) mod status_menu;
pub(crate) mod stepped_spinner;
pub(crate) mod syntax;
mod tab_message;
pub(crate) mod text_field;
pub mod theme;
mod update_available;
pub mod workspace;

pub(crate) mod add_project;
