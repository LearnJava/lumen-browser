//! Knowledge panel (PRISM-15): notes, read-later, bookmarks and history in one
//! list, opened by the prism skin's ✦ «Знания» button.
//!
//! State lives here; the rows are loaded by `Lumen::refresh_knowledge` from the
//! four stores and bound into `#view-knowledge` by `lumen_chrome::bind_model`.
//! Clicks are handled by `ChromeAction::OpenKnowledgeEntry`.

/// One row of the panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KnowledgeRow {
    /// Section header with the source's row count, e.g. `"Заметки (3)"`.
    Group(String),
    /// An entry. Empty `url` means there is nothing to open — a note made on a
    /// page without an address (`file:`), or a bookmark saved without one.
    Entry {
        /// Main text: note comment/selection, page or bookmark title.
        title: String,
        /// Secondary text: page address or a note excerpt.
        subtitle: String,
        /// Address the row opens.
        url: String,
    },
}

/// Visibility and cached rows of `#view-knowledge`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KnowledgePanel {
    /// `true` while `#view-knowledge` fills the content area.
    pub visible: bool,
    /// Rows in display order: section headers interleaved with their entries.
    pub rows: Vec<KnowledgeRow>,
}

impl KnowledgePanel {
    /// Empty, hidden panel.
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_rows(&mut self, rows: Vec<KnowledgeRow>) {
        self.rows = rows;
    }
}
