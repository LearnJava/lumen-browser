//! Command palette (7-series shell UI, task #23 / §7E.2).
//!
//! A modal overlay — toggled with `Ctrl+K` — that lets the user fuzzy-search
//! across three kinds of targets and act on them with the keyboard only:
//!
//! * **Commands** — a curated set of browser actions ([`PaletteAction`]) such as
//!   *New Tab*, *Reload*, *Find on Page*.
//! * **Bookmarks** — every saved bookmark (title + URL), opened on activation.
//! * **History** — recently visited pages (title + URL), opened on activation.
//!
//! Layout (centred over a dimmed full-window scrim):
//!
//! ```text
//!            ┌───────────────────────────────────────────────┐
//!            │ > new tab                                      │  input row
//!            ├───────────────────────────────────────────────┤
//!            │ ⚡ New Tab                          Ctrl+T     │  ← selected
//!            │ ★ Rust — programming language    rust-lang.org │
//!            │ ◷ Example Domain                  example.com  │
//!            │ …                                              │
//!            └───────────────────────────────────────────────┘
//! ```
//!
//! The palette is **modal**: while visible it captures every key and pointer
//! event (the scrim swallows clicks outside the box, closing the palette).
//! State lives on `Lumen`; the shell drives it via [`CommandPalette::set_items`]
//! (on open); clicks resolve through the chrome hit test (`data-cp-index`); the legacy display-list renderer was
//! removed in CC-15-4 (`#cpOverlay` under the engine chrome), mirroring
//! the ad-hoc panel convention used by [`super::bookmark_panel`].
//!
//! Fuzzy matching ([`fuzzy_score`]) is a subsequence matcher with bonuses for
//! consecutive runs and word-boundary starts, so `nt` ranks *New Tab* above
//! *Print*. An empty query shows every item in insertion order (commands first).

use crate::external_browser::HandoffReason;

// ── Visual constants ─────────────────────────────────────────────────────────

/// Maximum number of result rows shown at once (the list scrolls beyond
/// this). Also the window `Lumen::chrome_model_snapshot` slices when
/// rendering `#cpList` via the engine (CC-10).
pub(crate) const MAX_VISIBLE_ROWS: usize = 9;

// ── Command actions ─────────────────────────────────────────────────────────

/// A built-in browser action invokable from the palette.
///
/// Each variant maps 1:1 to an existing shell command; the shell's
/// `activate_palette` translates it into the matching method call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteAction {
    /// Open a new tab.
    NewTab,
    /// Close the active tab.
    CloseTab,
    /// Reload the current page.
    Reload,
    /// Reload the current page around the HTTP cache.
    HardReload,
    /// Navigate back in history.
    NavigateBack,
    /// Navigate forward in history.
    NavigateForward,
    /// Open the find-on-page bar.
    FindOnPage,
    /// Focus the address bar.
    OpenAddressBar,
    /// Toggle the bookmark manager panel.
    ToggleBookmarks,
    /// Bookmark the current page.
    BookmarkCurrentPage,
    /// Toggle the vertical tab sidebar.
    ToggleVerticalTabs,
    /// Toggle the DevTools JS console.
    ToggleDevConsole,
    /// Toggle the privacy shields panel.
    ToggleShields,
    /// Toggle Vim navigation mode.
    ToggleVimMode,
    /// Import bookmarks and history from Chrome/Edge/Firefox profiles.
    ImportBrowserData,
    /// Translate the page with the local model, or revert the translation.
    TranslatePage,
    /// Hand the current page to another installed browser (COMPAT-HANDOFF);
    /// the reason picks which one.
    OpenInOtherBrowser(HandoffReason),
    /// Same, and remember the choice for this site for 30 days: later links
    /// to it open in that browser.
    RememberOtherBrowser(HandoffReason),
    /// Open `about:handoff`: sites currently handed to another browser.
    ShowHandoffSites,
    /// Open the breakage-report form for the current page (COMPAT-REPORT).
    ReportSiteProblem,
    /// Open the account picker for the active tab (PRISM-3).
    SelectTabAccount,
    /// Show or hide the workspace switcher bar — same as `Ctrl+Shift+W`
    /// (PRISM-7: the command palette reaches every skin binding).
    ToggleWorkspaces,
    /// Create a workspace with an auto-generated name (PRISM-7).
    NewWorkspace,
    /// Rename the tab group of the active tab (PRISM-7).
    RenameTabGroup,
    /// Enter or leave focus mode — all chrome hidden, page only (task #25,
    /// PRISM-7: the mockup's focus «0 UI»).
    ToggleFocusMode,
    /// PRISM-11: expand the «ЛУЧ» beam to six pipeline-stage cells.
    ToggleSpectrumFull,
}

impl PaletteAction {
    /// Human-readable label shown in the result row.
    pub fn label(self) -> &'static str {
        match self {
            PaletteAction::NewTab => "New Tab",
            PaletteAction::CloseTab => "Close Tab",
            PaletteAction::Reload => "Reload Page",
            PaletteAction::HardReload => "Hard Reload (Bypass Cache)",
            PaletteAction::NavigateBack => "Back",
            PaletteAction::NavigateForward => "Forward",
            PaletteAction::FindOnPage => "Find on Page",
            PaletteAction::OpenAddressBar => "Open Address Bar",
            PaletteAction::ToggleBookmarks => "Toggle Bookmarks",
            PaletteAction::BookmarkCurrentPage => "Bookmark This Page",
            PaletteAction::ToggleVerticalTabs => "Toggle Vertical Tabs",
            PaletteAction::ToggleDevConsole => "Toggle DevTools Console",
            PaletteAction::ToggleShields => "Toggle Shields",
            PaletteAction::ToggleVimMode => "Toggle Vim Mode",
            PaletteAction::ImportBrowserData => "Import Bookmarks and History",
            PaletteAction::TranslatePage => "Translate Page / Show Original",
            PaletteAction::OpenInOtherBrowser(HandoffReason::Other) => "Open in Another Browser",
            PaletteAction::OpenInOtherBrowser(HandoffReason::Crypto) => {
                "Open in Another Browser (GOST / e-signature)"
            }
            PaletteAction::OpenInOtherBrowser(HandoffReason::Drm) => {
                "Open in Another Browser (DRM video)"
            }
            PaletteAction::OpenInOtherBrowser(HandoffReason::Calls) => {
                "Open in Another Browser (video calls)"
            }
            PaletteAction::RememberOtherBrowser(HandoffReason::Other) => {
                "Always Open This Site in Another Browser (30 days)"
            }
            PaletteAction::RememberOtherBrowser(HandoffReason::Crypto) => {
                "Always Open This Site in Another Browser (30 days, GOST / e-signature)"
            }
            PaletteAction::RememberOtherBrowser(HandoffReason::Drm) => {
                "Always Open This Site in Another Browser (30 days, DRM video)"
            }
            PaletteAction::RememberOtherBrowser(HandoffReason::Calls) => {
                "Always Open This Site in Another Browser (30 days, video calls)"
            }
            PaletteAction::ShowHandoffSites => "Sites Opened in Another Browser",
            PaletteAction::ReportSiteProblem => "Report a Site Problem",
            PaletteAction::SelectTabAccount => "Select Account for This Tab",
            PaletteAction::ToggleWorkspaces => "Toggle Workspaces Bar",
            PaletteAction::NewWorkspace => "New Workspace",
            PaletteAction::RenameTabGroup => "Rename Tab Group",
            PaletteAction::ToggleFocusMode => "Focus Mode (Hide Chrome)",
            PaletteAction::ToggleSpectrumFull => "Спектр: полный ряд",
        }
    }

    /// Keyboard-shortcut hint rendered right-aligned in the row (`""` if none).
    pub fn shortcut(self) -> &'static str {
        match self {
            PaletteAction::NewTab => "Ctrl+T",
            PaletteAction::CloseTab => "Ctrl+W",
            PaletteAction::Reload => "Ctrl+R",
            PaletteAction::HardReload => "Ctrl+F5",
            PaletteAction::NavigateBack => "Alt+←",
            PaletteAction::NavigateForward => "Alt+→",
            PaletteAction::FindOnPage => "Ctrl+F",
            PaletteAction::OpenAddressBar => "Ctrl+L",
            PaletteAction::ToggleBookmarks => "Ctrl+Shift+O",
            PaletteAction::BookmarkCurrentPage => "Ctrl+D",
            PaletteAction::ToggleVerticalTabs => "Ctrl+B",
            PaletteAction::ToggleDevConsole => "F12",
            PaletteAction::ToggleShields => "Ctrl+Shift+S",
            PaletteAction::ToggleVimMode => "Ctrl+Alt+V",
            PaletteAction::ImportBrowserData
            | PaletteAction::TranslatePage
            | PaletteAction::OpenInOtherBrowser(_)
            | PaletteAction::RememberOtherBrowser(_)
            | PaletteAction::ShowHandoffSites
            | PaletteAction::ReportSiteProblem
            | PaletteAction::SelectTabAccount
            | PaletteAction::NewWorkspace
            | PaletteAction::RenameTabGroup => "",
            PaletteAction::ToggleWorkspaces => "Ctrl+Shift+W",
            PaletteAction::ToggleFocusMode => "Ctrl+Shift+F",
            PaletteAction::ToggleSpectrumFull => "",
        }
    }

    /// The full curated command list, in display order (shown first when the
    /// query is empty).
    pub fn all() -> &'static [PaletteAction] {
        &[
            PaletteAction::NewTab,
            PaletteAction::CloseTab,
            PaletteAction::Reload,
            PaletteAction::HardReload,
            PaletteAction::NavigateBack,
            PaletteAction::NavigateForward,
            PaletteAction::FindOnPage,
            PaletteAction::OpenAddressBar,
            PaletteAction::ToggleBookmarks,
            PaletteAction::BookmarkCurrentPage,
            PaletteAction::ToggleVerticalTabs,
            PaletteAction::ToggleDevConsole,
            PaletteAction::ToggleShields,
            PaletteAction::ToggleVimMode,
            PaletteAction::ImportBrowserData,
            PaletteAction::TranslatePage,
            PaletteAction::OpenInOtherBrowser(HandoffReason::Other),
            PaletteAction::OpenInOtherBrowser(HandoffReason::Crypto),
            PaletteAction::OpenInOtherBrowser(HandoffReason::Drm),
            PaletteAction::OpenInOtherBrowser(HandoffReason::Calls),
            PaletteAction::RememberOtherBrowser(HandoffReason::Other),
            PaletteAction::RememberOtherBrowser(HandoffReason::Crypto),
            PaletteAction::RememberOtherBrowser(HandoffReason::Drm),
            PaletteAction::RememberOtherBrowser(HandoffReason::Calls),
            PaletteAction::ShowHandoffSites,
            PaletteAction::ReportSiteProblem,
            PaletteAction::SelectTabAccount,
            PaletteAction::ToggleWorkspaces,
            PaletteAction::NewWorkspace,
            PaletteAction::RenameTabGroup,
            PaletteAction::ToggleFocusMode,
            PaletteAction::ToggleSpectrumFull,
        ]
    }
}

// ── Items ───────────────────────────────────────────────────────────────────

/// What kind of target a palette item represents (drives the row icon and the
/// activation path in the shell).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteKind {
    /// A built-in browser command.
    Command(PaletteAction),
    /// A saved bookmark — `url` carries the navigation target.
    Bookmark,
    /// A history entry — `url` carries the navigation target.
    History,
}

/// A single searchable entry in the palette.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteItem {
    /// Discriminates command vs. bookmark vs. history.
    pub kind: PaletteKind,
    /// Primary label (command name or page title).
    pub title: String,
    /// Navigation URL for `Bookmark`/`History` items; empty for commands.
    pub url: String,
}

impl PaletteItem {
    /// Build a command item.
    pub fn command(action: PaletteAction) -> Self {
        Self {
            kind: PaletteKind::Command(action),
            title: action.label().to_owned(),
            url: String::new(),
        }
    }

    /// Build a bookmark item (falls back to the URL when the title is empty).
    pub fn bookmark(title: String, url: String) -> Self {
        let title = if title.is_empty() { url.clone() } else { title };
        Self { kind: PaletteKind::Bookmark, title, url }
    }

    /// Build a history item (falls back to the URL when the title is empty).
    pub fn history(title: String, url: String) -> Self {
        let title = if title.is_empty() { url.clone() } else { title };
        Self { kind: PaletteKind::History, title, url }
    }

    /// The text fuzzy-matched against the query: title plus URL so that typing a
    /// domain finds a bookmark/history page even when its title differs.
    fn haystack(&self) -> String {
        if self.url.is_empty() {
            self.title.clone()
        } else {
            format!("{} {}", self.title, self.url)
        }
    }
}

// ── State ─────────────────────────────────────────────────────────────────────

/// Command palette modal state.
pub struct CommandPalette {
    /// `true` while the palette overlay is visible (modal).
    pub visible: bool,
    /// Current fuzzy-search query.
    pub query: String,
    /// Index into the *filtered* result list of the highlighted row.
    pub selected: usize,
    /// First visible row index into the filtered list (vertical scroll offset
    /// in whole rows; keeps the selection on screen).
    pub scroll_row: usize,
    /// All searchable items — commands followed by bookmarks/history; refreshed
    /// every time the palette is opened.
    pub items: Vec<PaletteItem>,
}

impl CommandPalette {
    /// Create a hidden palette with the curated command list pre-loaded.
    pub fn new() -> Self {
        let items = PaletteAction::all().iter().copied().map(PaletteItem::command).collect();
        Self { visible: false, query: String::new(), selected: 0, scroll_row: 0, items }
    }

    /// Open the palette, resetting the query and selection.
    pub fn open(&mut self) {
        self.visible = true;
        self.query.clear();
        self.selected = 0;
        self.scroll_row = 0;
    }

    /// Close the palette.
    pub fn close(&mut self) {
        self.visible = false;
    }

    /// Toggle visibility; opening resets transient state.
    pub fn toggle(&mut self) {
        if self.visible {
            self.close();
        } else {
            self.open();
        }
    }

    /// Replace the item list (commands + bookmarks + history) and clamp the
    /// selection. The shell calls this on open and whenever the query changes
    /// (history results depend on the query).
    pub fn set_items(&mut self, items: Vec<PaletteItem>) {
        self.items = items;
        self.clamp_selection();
    }

    /// Append typed text to the query and reset the selection to the top.
    pub fn append(&mut self, text: &str) {
        self.query.push_str(text);
        self.selected = 0;
        self.scroll_row = 0;
    }

    /// Delete the last character of the query.
    pub fn backspace(&mut self) {
        self.query.pop();
        self.selected = 0;
        self.scroll_row = 0;
    }

    /// Indices into `items` matching the current query, best match first.
    ///
    /// An empty query returns every item in insertion order. A non-empty query
    /// keeps only fuzzy-matching items, sorted by descending score with the
    /// original order as a stable tiebreaker.
    pub fn filtered(&self) -> Vec<usize> {
        if self.query.trim().is_empty() {
            return (0..self.items.len()).collect();
        }
        let needle = self.query.trim();
        let mut scored: Vec<(usize, i32)> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| fuzzy_score(needle, &item.haystack()).map(|s| (i, s)))
            .collect();
        // Stable sort by score descending; equal scores keep insertion order.
        scored.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        scored.into_iter().map(|(i, _)| i).collect()
    }

    /// Move the selection down by one (clamped to the last result).
    pub fn select_next(&mut self) {
        let n = self.filtered().len();
        if n == 0 {
            return;
        }
        self.selected = (self.selected + 1).min(n - 1);
        self.ensure_visible();
    }

    /// Move the selection up by one (clamped to the first result).
    pub fn select_prev(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
        }
        self.ensure_visible();
    }

    /// The currently highlighted item index into `items`, if any result exists.
    pub fn selected_item(&self) -> Option<&PaletteItem> {
        let filtered = self.filtered();
        filtered.get(self.selected).and_then(|&i| self.items.get(i))
    }

    /// Clamp the selection to the current result count.
    fn clamp_selection(&mut self) {
        let n = self.filtered().len();
        if n == 0 {
            self.selected = 0;
        } else if self.selected >= n {
            self.selected = n - 1;
        }
        self.ensure_visible();
    }

    /// Adjust `scroll_row` so the selected row stays inside the visible window.
    fn ensure_visible(&mut self) {
        if self.selected < self.scroll_row {
            self.scroll_row = self.selected;
        } else if self.selected >= self.scroll_row + MAX_VISIBLE_ROWS {
            self.scroll_row = self.selected + 1 - MAX_VISIBLE_ROWS;
        }
    }
}

impl Default for CommandPalette {
    fn default() -> Self {
        Self::new()
    }
}

// ── Fuzzy matching ────────────────────────────────────────────────────────────

/// Score `haystack` against `needle` as a case-insensitive subsequence match.
///
/// Returns `None` when `needle` is not a subsequence of `haystack`. Otherwise a
/// higher score is a better match. Bonuses: consecutive matched characters, a
/// match at a word boundary (start, or after a space / `.` / `/` / `-` / `_`),
/// and a shorter haystack. This makes acronym-style queries (`nt` → *New Tab*)
/// and prefix queries rank above scattered matches.
pub fn fuzzy_score(needle: &str, haystack: &str) -> Option<i32> {
    let needle = needle.trim();
    if needle.is_empty() {
        return Some(0);
    }
    let hay: Vec<char> = haystack.chars().flat_map(char::to_lowercase).collect();
    let pat: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();

    let mut score = 0i32;
    let mut hi = 0usize;
    let mut prev_matched = false;
    for &pc in &pat {
        // Advance through the haystack to the next matching char.
        let mut found = false;
        while hi < hay.len() {
            let hc = hay[hi];
            if hc == pc {
                // Base point for the match.
                score += 1;
                // Word-boundary bonus.
                let boundary = hi == 0
                    || matches!(hay[hi - 1], ' ' | '.' | '/' | '-' | '_' | ':');
                if boundary {
                    score += 8;
                }
                // Consecutive-run bonus.
                if prev_matched {
                    score += 5;
                }
                hi += 1;
                prev_matched = true;
                found = true;
                break;
            }
            hi += 1;
            prev_matched = false;
        }
        if !found {
            return None;
        }
    }
    // Prefer shorter haystacks (tiny penalty for length).
    score -= (hay.len() as i32) / 32;
    Some(score)
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn with_items(p: &mut CommandPalette) {
        let mut items: Vec<PaletteItem> =
            PaletteAction::all().iter().copied().map(PaletteItem::command).collect();
        items.push(PaletteItem::bookmark(
            "Rust Programming Language".into(),
            "https://www.rust-lang.org/".into(),
        ));
        items.push(PaletteItem::history(
            "Example Domain".into(),
            "https://example.com/path".into(),
        ));
        p.set_items(items);
    }

    // ── State ──────────────────────────────────────────────────────────────────

    #[test]
    fn new_palette_hidden_with_commands() {
        let p = CommandPalette::new();
        assert!(!p.visible);
        assert_eq!(p.items.len(), PaletteAction::all().len());
    }

    #[test]
    fn open_resets_query_and_selection() {
        let mut p = CommandPalette::new();
        p.query = "stale".into();
        p.selected = 5;
        p.open();
        assert!(p.visible);
        assert!(p.query.is_empty());
        assert_eq!(p.selected, 0);
    }

    #[test]
    fn toggle_flips_visibility() {
        let mut p = CommandPalette::new();
        p.toggle();
        assert!(p.visible);
        p.toggle();
        assert!(!p.visible);
    }

    #[test]
    fn append_and_backspace() {
        let mut p = CommandPalette::new();
        p.append("ne");
        p.append("w");
        assert_eq!(p.query, "new");
        p.backspace();
        assert_eq!(p.query, "ne");
    }

    // ── Fuzzy matching ─────────────────────────────────────────────────────────

    #[test]
    fn fuzzy_subsequence_matches() {
        assert!(fuzzy_score("nt", "New Tab").is_some());
        assert!(fuzzy_score("reload", "Reload Page").is_some());
        assert!(fuzzy_score("xyz", "New Tab").is_none());
    }

    #[test]
    fn fuzzy_empty_query_matches_all() {
        assert_eq!(fuzzy_score("", "anything"), Some(0));
    }

    #[test]
    fn fuzzy_word_boundary_beats_scattered() {
        // "nt" as acronym (New Tab) should beat the same letters mid-word.
        let acronym = fuzzy_score("nt", "New Tab").unwrap();
        let scattered = fuzzy_score("nt", "Inkpot").unwrap();
        assert!(acronym > scattered, "acronym {acronym} vs scattered {scattered}");
    }

    #[test]
    fn fuzzy_is_case_insensitive() {
        assert!(fuzzy_score("RUST", "rust-lang").is_some());
        assert!(fuzzy_score("rust", "RUST-LANG").is_some());
    }

    // ── Filtering / selection ──────────────────────────────────────────────────

    #[test]
    fn empty_query_shows_all_in_order() {
        let mut p = CommandPalette::new();
        with_items(&mut p);
        let f = p.filtered();
        assert_eq!(f.len(), p.items.len());
        assert_eq!(f[0], 0);
    }

    #[test]
    fn query_filters_and_ranks() {
        let mut p = CommandPalette::new();
        with_items(&mut p);
        p.append("new tab");
        let f = p.filtered();
        assert!(!f.is_empty());
        // Top match should be the New Tab command.
        let top = &p.items[f[0]];
        assert_eq!(top.kind, PaletteKind::Command(PaletteAction::NewTab));
    }

    #[test]
    fn query_matches_bookmark_by_url() {
        let mut p = CommandPalette::new();
        with_items(&mut p);
        p.append("rust-lang");
        let item = p.selected_item().unwrap();
        assert_eq!(item.kind, PaletteKind::Bookmark);
    }

    #[test]
    fn no_results_for_garbage_query() {
        let mut p = CommandPalette::new();
        with_items(&mut p);
        p.append("zzzqqq___");
        assert!(p.filtered().is_empty());
        assert!(p.selected_item().is_none());
    }

    #[test]
    fn select_next_prev_clamped() {
        let mut p = CommandPalette::new();
        with_items(&mut p);
        let n = p.filtered().len();
        p.select_prev();
        assert_eq!(p.selected, 0);
        for _ in 0..(n + 5) {
            p.select_next();
        }
        assert_eq!(p.selected, n - 1);
    }

    #[test]
    fn ensure_visible_scrolls_window() {
        let mut p = CommandPalette::new();
        with_items(&mut p);
        for _ in 0..(MAX_VISIBLE_ROWS + 2) {
            p.select_next();
        }
        // Selected row must be within the visible window.
        assert!(p.selected >= p.scroll_row);
        assert!(p.selected < p.scroll_row + MAX_VISIBLE_ROWS);
    }

    #[test]
    fn set_items_clamps_stale_selection() {
        let mut p = CommandPalette::new();
        with_items(&mut p);
        p.selected = 100;
        p.set_items(vec![PaletteItem::command(PaletteAction::NewTab)]);
        assert_eq!(p.selected, 0);
    }

    /// PRISM-7: палитра добирает привязки скина — пространства, аккаунты,
    /// группы, фокус «0 UI» (и у каждой команды есть подпись и горячая клавиша).
    #[test]
    fn prism_bindings_are_in_the_command_list() {
        let all = PaletteAction::all();
        for (action, label, shortcut) in [
            (PaletteAction::ToggleWorkspaces, "Toggle Workspaces Bar", "Ctrl+Shift+W"),
            (PaletteAction::NewWorkspace, "New Workspace", ""),
            (PaletteAction::RenameTabGroup, "Rename Tab Group", ""),
            (PaletteAction::ToggleFocusMode, "Focus Mode (Hide Chrome)", "Ctrl+Shift+F"),
            (PaletteAction::ToggleSpectrumFull, "Спектр: полный ряд", ""),
            (PaletteAction::SelectTabAccount, "Select Account for This Tab", ""),
        ] {
            assert!(all.contains(&action), "«{label}» в списке команд");
            assert_eq!(action.label(), label);
            assert_eq!(action.shortcut(), shortcut);
        }
    }
}
