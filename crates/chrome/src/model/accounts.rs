//! Tab accounts in the chrome (PRISM-3): the account picker (`#acctPopover`)
//! bound from [`ChromeAccountPopoverModel`] and the `.tab-acct` chip of a tab
//! row — the chip that opens the picker.
//!
//! A child module of `model` so it reuses the tracked DOM primitives
//! (`set_attr`/`set_text`/`set_class_token`) instead of duplicating them —
//! every write here is therefore reported to `bind_model_tracked` exactly like
//! the rest of `model.rs`.

use lumen_dom::{Document, NodeData, NodeId, QualName};

use super::{
    ChromeModel, ChromeTabModel, append_text, attach_child, detach_node, find_by_class,
    has_class, reconcile_row_list, remove_attr, set_attr, set_class_token, set_text,
};

/// One `.acct-row` of `#acctPopover`'s `.acct-list` (PRISM-3).
#[derive(Debug, Clone, PartialEq)]
pub struct ChromeAccountModel {
    /// Record id from the `containers` store, round-tripped through
    /// `data-acct-id` — `SelectAccount`/`RenameAccount`/`DeleteAccount`
    /// resolve the record from it.
    pub id: i64,
    /// Display name shown in `.acct-name`.
    pub name: String,
    /// `#RRGGBB` dot colour; `None` — a record without (or with an
    /// unparsable) colour renders no dot, matching `container_color`'s
    /// convention on [`ChromeTabModel`].
    pub color: Option<String>,
    /// `false` for the four built-in accounts (PRISM-2: renameable, never
    /// deleted): the row gets `.locked` and CSS hides its delete button —
    /// the shell refuses that deletion anyway.
    pub deletable: bool,
}

/// `#acctPopover` snapshot (PRISM-3) — the account picker one tab row opens.
///
/// Same "engine renders, the shell owns editing" split as
/// [`ChromeFindModel`]: the rename buffer lives in the shell and rides in
/// as a value; the input itself is not an editing surface of this crate.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChromeAccountPopoverModel {
    /// `true` shows the popover (`.open` class).
    pub open: bool,
    /// The tab whose row opened the picker, round-tripped through
    /// `data-acct-tab` on the container — `SelectAccount` resolves the
    /// target row back from it (a tab id, stable across strip reorders).
    pub tab_id: usize,
    /// The tab's current account id: the matching row gets `.active`;
    /// `None` — the fixed «Обычная» row does.
    pub current: Option<i64>,
    /// The target tab's account label (from the shell's `Accounts` snapshot,
    /// dangling ids resolved to the fallback name) — appended to the popover
    /// title; `None` for a tab without an account.
    pub tab_account: Option<String>,
    /// `true` shows the per-row rename/delete controls (`.manage` class on
    /// the container; the buttons are always in the DOM, CSS hides them).
    pub manage: bool,
    /// The open rename row: account id plus the editable buffer written
    /// into `#acctRenameInput`'s `value`. `None` — the row is hidden.
    pub rename: Option<(i64, String)>,
}
/// Reflects [`ChromeAccountPopoverModel`] into `#acctPopover` (PRISM-3): the
/// `.open`/`.manage`/`.renaming` classes, the target tab on `data-acct-tab`,
/// the checked row, the rename buffer and the `.acct-row` list. The fixed
/// «Обычная» row and the footer buttons are asset-static; only the account
/// rows are model-driven.
pub(super) fn bind_account_popover(doc: &mut Document, model: &ChromeModel) {
    let acct = &model.acct_popover;
    let Some(container) = doc.find_by_id(crate::ids::ACCT_POPOVER) else {
        return;
    };
    set_class_token(doc, container, "open", acct.open);
    set_class_token(doc, container, "manage", acct.manage);
    set_class_token(doc, container, "renaming", acct.rename.is_some());
    // The target tab rides on the container: every row's dispatch traces the
    // picker back to one tab through this attribute.
    set_attr(doc, container, "data-acct-tab", &acct.tab_id.to_string());
    if let Some(title) = doc.find_by_id(crate::ids::ACCT_POPOVER_TITLE) {
        match &acct.tab_account {
            Some(name) => set_text(doc, title, &format!("Аккаунт вкладки · {name}")),
            None => set_text(doc, title, "Аккаунт вкладки"),
        }
    }
    if let Some((_, buffer)) = &acct.rename
        && let Some(input) = doc.find_by_id(crate::ids::ACCT_RENAME_INPUT)
    {
        set_attr(doc, input, "value", buffer);
    }
    if let Some(list) = find_by_class(doc, "acct-list") {
        reconcile_row_list(
            doc,
            list,
            "acct-row",
            &model.accounts,
            build_acct_row,
            update_acct_row,
            None,
        );
        // The check mark is not part of a row's own payload (it depends on
        // the popover's `current`, not the record), so it is applied after
        // the rows are reconciled.
        let rows: Vec<NodeId> = doc
            .get(list)
            .children
            .iter()
            .copied()
            .filter(|&c| has_class(doc, c, "acct-row"))
            .collect();
        for row in rows {
            let id = doc
                .get(row)
                .get_attr("data-acct-id")
                .and_then(|v| v.parse::<i64>().ok());
            set_class_token(doc, row, "active", id == acct.current);
        }
    }
    if let Some(none_row) = doc.find_by_id(crate::ids::ACCT_ROW_NONE) {
        set_class_token(doc, none_row, "active", acct.current.is_none());
    }
}

fn build_acct_row(doc: &mut Document, account: &ChromeAccountModel) -> NodeId {
    let row = doc.create_element(QualName::html("div"));
    set_attr(doc, row, "class", if account.deletable { "acct-row" } else { "acct-row locked" });
    set_attr(doc, row, "data-action", "select-account");
    let id = account.id.to_string();
    set_attr(doc, row, "data-acct-id", &id);
    // Builds its own children — `apply_acct_row` must never be called from
    // here: its empty-shape fallback delegates back to this function, so the
    // two would recurse to a stack overflow (a fresh row always looks empty).
    let dot = doc.create_element(QualName::html("span"));
    set_attr(doc, dot, "class", "acct-dot");
    set_attr(
        doc,
        dot,
        "style",
        &match &account.color {
            Some(color) => format!("background:{color}"),
            None => "background:none".to_owned(),
        },
    );
    attach_child(doc, row, dot);
    let name = doc.create_element(QualName::html("span"));
    set_attr(doc, name, "class", "acct-name");
    append_text(doc, name, &account.name);
    attach_child(doc, row, name);
    let rename = doc.create_element(QualName::html("button"));
    set_attr(doc, rename, "class", "acct-btn");
    set_attr(doc, rename, "data-action", "rename-account");
    set_attr(doc, rename, "data-acct-id", &id);
    set_attr(doc, rename, "aria-label", "Переименовать аккаунт");
    append_text(doc, rename, "✎");
    attach_child(doc, row, rename);
    let del = doc.create_element(QualName::html("button"));
    set_attr(doc, del, "class", "acct-btn acct-del");
    set_attr(doc, del, "data-action", "delete-account");
    set_attr(doc, del, "data-acct-id", &id);
    set_attr(doc, del, "aria-label", "Удалить аккаунт");
    append_text(doc, del, "×");
    attach_child(doc, row, del);
    row
}

fn apply_acct_row(doc: &mut Document, row: NodeId, account: &ChromeAccountModel) {
    // Fixed row shape `[dot, name, rename, del]` — the dot stays in the DOM
    // even without a colour (CSS paints it stroke-coloured), so the update
    // path never restructures children. Element children only: the asset's
    // static rows carry pretty-printing whitespace, which is text children.
    let all_children: Vec<NodeId> = doc.get(row).children.clone();
    let children: Vec<NodeId> = all_children
        .iter()
        .copied()
        .filter(|&c| matches!(doc.get(c).data, NodeData::Element { .. }))
        .collect();
    let (Some(&dot), Some(&name)) = (children.first(), children.get(1)) else {
        for child in &all_children {
            detach_node(doc, *child);
        }
        let fresh = build_acct_row(doc, account);
        let kids: Vec<NodeId> = doc.get(fresh).children.clone();
        for kid in kids {
            attach_child(doc, row, kid);
        }
        return;
    };
    set_class_token(doc, row, "locked", !account.deletable);
    let dot_style = match &account.color {
        Some(color) => format!("background:{color}"),
        None => "background:none".to_owned(),
    };
    set_attr(doc, dot, "style", &dot_style);
    set_text(doc, name, &account.name);
    let id = account.id.to_string();
    if let Some(&rename) = children.get(2) {
        set_attr(doc, rename, "data-acct-id", &id);
    }
    if let Some(&del) = children.get(3) {
        set_attr(doc, del, "data-acct-id", &id);
    }
}

fn update_acct_row(doc: &mut Document, row: NodeId, account: &ChromeAccountModel) {
    set_attr(doc, row, "data-action", "select-account");
    set_attr(doc, row, "data-acct-id", &account.id.to_string());
    apply_acct_row(doc, row, account);
}
/// Appends the account chip to a tab row (PRISM-3): a flow child between the
/// title and the badge/close, so it owns a layout box and is hit-testable —
/// the dispatcher only sees the `data-action` node, and an abspos chip fell
/// through every click to the row's `select-tab`.
pub(super) fn attach_tab_acct(doc: &mut Document, row: NodeId, tab: &ChromeTabModel) {
    let acct = build_tab_acct(doc, tab);
    attach_child(doc, row, acct);
}

fn build_tab_acct(doc: &mut Document, tab: &ChromeTabModel) -> NodeId {
    let acct = doc.create_element(QualName::html("button"));
    set_attr(doc, acct, "class", "tab-acct");
    set_attr(doc, acct, "data-action", "open-tab-accounts");
    set_attr(doc, acct, "data-tab-id", &tab.id.to_string());
    set_attr(doc, acct, "aria-label", "Аккаунт вкладки");
    if let Some(color) = &tab.container_color {
        set_class_token(doc, acct, "has-acct", true);
        set_attr(doc, acct, "style", &format!("background:{color}"));
    }
    acct
}

/// Refreshes the chip at `children[idx]` of a tab row from `tab`. `false` —
/// there is no chip at that position (a row built before PRISM-3): the caller
/// rebuilds the row's children.
pub(super) fn sync_tab_acct(
    doc: &mut Document,
    children: &[NodeId],
    idx: usize,
    tab: &ChromeTabModel,
) -> bool {
    let Some(&acct) = children.get(idx).filter(|&&c| has_class(doc, c, "tab-acct")) else {
        return false;
    };
    set_attr(doc, acct, "data-tab-id", &tab.id.to_string());
    match &tab.container_color {
        Some(color) => {
            set_class_token(doc, acct, "has-acct", true);
            set_attr(doc, acct, "style", &format!("background:{color}"));
        }
        None => {
            set_class_token(doc, acct, "has-acct", false);
            remove_attr(doc, acct, "style");
        }
    }
    true
}
