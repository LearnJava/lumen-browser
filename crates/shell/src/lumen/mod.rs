//! The `Lumen` application struct and its methods, split out of `main.rs`
//! (SPLIT-SH6).
//!
//! `main.rs` used to carry one ~7 500-line `impl Lumen` block covering every
//! theme of the shell at once. The submodules here hold that block cut by
//! theme; each is a plain `impl Lumen { … }` next to `use crate::*;`, so the
//! bodies are byte-identical to what `main.rs` held — only the module path and
//! the visibility of methods called from outside their new home differ.

mod a11y_media;
mod accesskey;
mod auth_dialog;
pub(crate) mod accounts;
mod ai_answer;
mod animated_computed_style;
mod animation_events;
mod automation;
mod bfcache;
pub(crate) mod chrome_accounts;
mod click;
mod content_visibility;
pub(crate) mod consent_dialog;
pub(crate) mod cookie_jars;
mod cursor;
mod dialogs;
mod docking;
mod file_picker;
mod find_bar;
mod focus_tab;
mod focused_field_snapshot;
mod selection_sync;
mod form_submit;
mod login_offer;
mod frame_dynamic;
mod frame_form_submit;
mod frame_forms;
mod frame_links;
mod frame_text_input;
mod gestures;
pub(crate) mod compat;
mod handoff;
pub(crate) mod signals;
mod fix_panel;
mod report;
pub(crate) mod frustration;
mod hibernation;
mod hint_mode;
mod keyboard;
mod nav_state;
mod navigation;
mod crash;
mod net_error;
mod gate;
mod newtab_page;
mod omnibox_bar;
mod page_keys;
mod mse_sessions;
mod page_snapshot;
mod page_views;
mod page_zoom;
mod palette;
mod panel_data;
mod panel_keys;
mod pip;
mod media_controls;
mod pointer;
mod printing;
mod resize_grip;
mod scrolling;
mod scroll_route;
mod select_dropdown_snapshot;
mod session;
mod smil;
mod spell_menu;
mod state;
mod link_open;
mod tabs_cmd;
mod tab_preview;
mod link_peek;
mod click_count;
mod caret;
mod status_bubble;
mod doc_select;
mod text_drag_select;
mod text_input;
mod transition_events;
mod viewport;
mod viewport_sync;

pub(crate) use auth_dialog::AuthField;
pub(crate) use dialogs::PendingLeave;
pub(crate) use state::Lumen;
/// BUG-1878: the chrome/client height correction is a free function (no
/// `Lumen` needed to compute it), so it is re-exported for `chrome_ui.rs`.
pub(crate) use viewport::corrected_window_size;
pub(crate) use focused_field_snapshot::FocusedFieldSnapshot;
pub(crate) use select_dropdown_snapshot::SelectDropdownSnapshot;
/// BUG-1044: the automation hit check is a free function (no `Lumen` needed to
/// decide it), so it is re-exported here for `crate::tests` the same way the
/// struct above is — the fixtures for it are real layout trees, not a window.
#[cfg(test)]
pub(crate) use automation::hit_belongs_to_target;
