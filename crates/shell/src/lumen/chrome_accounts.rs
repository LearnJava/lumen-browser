//! The account picker's chrome snapshot (PRISM-3): what `chrome_ui.rs` hands
//! `lumen_chrome` for `#acctPopover` and its `.acct-list` rows.
//!
//! Split out of `chrome_ui.rs` — a file in the SPLIT queue that must not grow.

use crate::*;

impl Lumen {
    /// State of `#acctPopover`. The picker rides on the tab id it was opened
    /// from: a tab closed since the chip click resolves to no row, and the
    /// popover renders closed (`open` is `false`).
    pub(crate) fn account_popover_model(&self) -> lumen_chrome::ChromeAccountPopoverModel {
        let acct_tab = self
            .acct_popover_tab
            .and_then(|tab_id| self.tab_strip.tabs.iter().find(|t| t.id == tab_id));
        lumen_chrome::ChromeAccountPopoverModel {
            open: acct_tab.is_some(),
            tab_id: self.acct_popover_tab.unwrap_or(0),
            current: acct_tab.and_then(|t| t.container.record_id()),
            // The header names the tab's account; a dangling id falls back to
            // the record-less label (PRISM-2's «Account <id>»).
            tab_account: acct_tab
                .filter(|t| !matches!(t.container, tabs::containers::ContainerKind::None))
                .map(|t| self.accounts.display_name(t.container).into_owned()),
            manage: self.acct_manage,
            rename: self.acct_rename.clone(),
        }
    }

    /// PRISM-7: the account chip next to the address — the active tab's account
    /// name and colour. A tab without an account reads «Обычная», the same
    /// label `#acctRowNone` carries in the picker; `tab_id` is what
    /// `open-tab-accounts` resolves the picker on.
    pub(crate) fn tab_account(&self, tab: Option<&tabs::strip::TabEntry>) -> lumen_chrome::ChromeActiveAccount {
        let Some(tab) = tab else {
            return lumen_chrome::ChromeActiveAccount { name: "Обычная".to_owned(), ..Default::default() };
        };
        let name = if matches!(tab.container, tabs::containers::ContainerKind::None) {
            "Обычная".to_owned()
        } else {
            self.accounts.display_name(tab.container).into_owned()
        };
        lumen_chrome::ChromeActiveAccount {
            name,
            color: self.accounts.color_of(tab.container).map(Self::chrome_hex_color),
            tab_id: tab.id,
        }
    }

    /// The picker's rows: every account record in the store's display order.
    pub(crate) fn account_rows(&self) -> Vec<lumen_chrome::ChromeAccountModel> {
        self.accounts
            .list()
            .iter()
            .map(|r| lumen_chrome::ChromeAccountModel {
                id: r.id,
                name: r.name.clone(),
                color: if r.color.is_empty() { None } else { Some(r.color.clone()) },
                // PRISM-2: the four reserved ids are renameable, never deleted.
                deletable: r.id > lumen_storage::SHOPPING_ACCOUNT_ID,
            })
            .collect()
    }
}
