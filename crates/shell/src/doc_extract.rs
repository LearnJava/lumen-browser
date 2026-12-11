//! Reading facts back out of a parsed [`Document`]: the page title, its inline
//! `<style>` text and the fingerprint of that text, plus the window-title
//! format the shell puts on the OS window.
//!
//! Moved out of `main.rs` by the SPLIT track (batch SH-3c); behaviour and
//! signatures are unchanged.

use crate::*;

/// Найти первый `<title>` в дереве и склеить его текстовые дети.
///
/// HTML5 разрешает только один `<title>` в `<head>`, но мы lenient-парсер —
/// берём первый встречный. Энтити уже декодированы tokenizer-ом (RCDATA-режим).
pub(crate) fn extract_title(doc: &Document) -> Option<String> {
    let mut buf = String::new();
    if walk_title(doc, doc.root(), &mut buf) {
        let trimmed = buf.split_whitespace().collect::<Vec<_>>().join(" ");
        if !trimmed.is_empty() {
            return Some(trimmed);
        }
    }
    None
}

fn walk_title(doc: &Document, id: NodeId, out: &mut String) -> bool {
    let node = doc.get(id);
    if let NodeData::Element { name, .. } = &node.data
        && name.local == "title"
    {
        for &child in &node.children {
            if let NodeData::Text(s) = &doc.get(child).data {
                out.push_str(s);
            }
        }
        return true;
    }
    for &child in &node.children {
        if walk_title(doc, child, out) {
            return true;
        }
    }
    false
}

/// GAP-CSPENF срез 21: `csp_gate` — политика документа, если объявлена.
/// Каждый `<style>`-узел проверяется независимо (собственный `nonce`, тело
/// для `'sha256-…'`/nonce/`'unsafe-inline'` — `crate::csp_enforce::
/// inline_style_blocked`, тот же гейт, что срез 1/20 уже дают инлайновым
/// `<script>`), заблокированный узел не попадает в склеенный текст вовсе —
/// тот же принцип «не применённый CSS», что уже применяется к заблокированным
/// внешним `<link>` (срез 7). Возвращает и текст ИМЕННО той политики, что
/// нарушил каждый заблокированный узел (срез 57 — было числом; CSP3 §7.8
/// хочет `originalPolicy` нарушенной политики, не объединённый текст всех) —
/// вызывающий код диспатчит `securitypolicyviolation` по одной записи на узел
/// после того, как появляется JS-рантайм.
pub(crate) fn extract_style_blocks(
    doc: &Document,
    csp_gate: Option<&[lumen_network::csp::CspPolicy]>,
    media_ctx: Option<&lumen_css_parser::MediaContext>,
) -> (String, Vec<String>) {
    let (chunks, blocked) = extract_style_chunks(doc, csp_gate, media_ctx);
    (concat_chunks(&chunks), blocked)
}

/// Те же допущенные `<style>`, что [`extract_style_blocks`], но отдельными
/// кусками по узлам (BUG-1413): сборка каскада должна знать, какой лист из
/// какого элемента, чтобы поставить его в порядок документа рядом с
/// `<link rel=stylesheet>`.
pub(crate) fn extract_style_chunks(
    doc: &Document,
    csp_gate: Option<&[lumen_network::csp::CspPolicy]>,
    media_ctx: Option<&lumen_css_parser::MediaContext>,
) -> (Vec<(NodeId, String)>, Vec<String>) {
    let mut out = Vec::new();
    let mut blocked = Vec::new();
    let preferred = doc.preferred_sheet_set();
    walk_style_blocks(doc, doc.root(), csp_gate, preferred.as_deref(), media_ctx, &mut out, &mut blocked);
    (out, blocked)
}

/// Склейка кусков в одну строку в том порядке, в каком они лежат.
pub(crate) fn concat_chunks(chunks: &[(NodeId, String)]) -> String {
    let mut out = String::with_capacity(chunks.iter().map(|(_, t)| t.len()).sum());
    for (_, t) in chunks {
        out.push_str(t);
    }
    out
}

/// Склейка листов страницы в порядке документа (BUG-1413).
///
/// CSS Cascade L4 §6.4.3 «Order of Appearance» / HTML LS §4.2.4: при равной
/// специфичности побеждает лист, чей элемент (`<style>` или
/// `<link rel=stylesheet>`) стоит в дереве позже. Раньше каскад собирался как
/// «все `<style>`, потом все `<link>`», и `<style>` после `<link>` проигрывал
/// внешнему листу. Позиция элемента берётся одним обходом дерева; оба списка
/// уже идут в порядке документа, поэтому сортировка стабильна внутри каждого.
pub(crate) fn merge_sheet_chunks(
    doc: &Document,
    inline: &[(NodeId, String)],
    linked: &[(NodeId, String)],
) -> String {
    let mut order = std::collections::HashMap::new();
    collect_sheet_order(doc, doc.root(), &mut order);
    let mut all: Vec<&(NodeId, String)> = inline.iter().chain(linked.iter()).collect();
    all.sort_by_key(|(id, _)| order.get(id).copied().unwrap_or(usize::MAX));
    let mut out = String::with_capacity(all.iter().map(|(_, t)| t.len()).sum());
    for (_, t) in all {
        out.push_str(t);
    }
    out
}

/// Номер каждого `<style>`/`<link>` в обходе дерева в глубину.
fn collect_sheet_order(
    doc: &Document,
    id: NodeId,
    order: &mut std::collections::HashMap<NodeId, usize>,
) {
    let node = doc.get(id);
    if let NodeData::Element { name, .. } = &node.data
        && (name.local == "style" || name.local == "link")
    {
        let n = order.len();
        order.insert(id, n);
    }
    for &child in &node.children {
        collect_sheet_order(doc, child, order);
    }
}

/// Хэш текста всех инлайновых `<style>` в порядке документа (BUG-743).
///
/// Считается на каждом релейауте, поэтому не собирает строку: обходит те же
/// узлы, что и [`walk_style_blocks`], и хэширует их текст по кускам. Меняется
/// при вставке, удалении и правке любого блока — этого достаточно, чтобы
/// понять, что каскад пора пересобрать.
pub(crate) fn inline_style_fingerprint(doc: &Document) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let preferred = doc.preferred_sheet_set();
    hash_style_blocks(doc, doc.root(), preferred.as_deref(), &mut h);
    // Пустой документ и документ без единого `<style>` должны давать один хэш —
    // отдельная соль не нужна, но длина цепочки в него уже вошла.
    0_u8.hash(&mut h);
    h.finish()
}

/// Рекурсивная половина [`inline_style_fingerprint`].
fn hash_style_blocks(doc: &Document, id: NodeId, preferred: Option<&str>, h: &mut impl std::hash::Hasher) {
    let node = doc.get(id);
    if let NodeData::Element { name, .. } = &node.data
        && name.local == "style"
    {
        for &child in &node.children {
            if let NodeData::Text(s) = &doc.get(child).data {
                h.write(s.as_bytes());
            }
        }
        // BUG-1554: включение/выключение листа — тоже изменение каскада.
        h.write_u8(if doc.sheet_owner_enabled(id, preferred) { 0xff } else { 0xfe });
        // Атрибут `media` участвует в гейте каскада — его правка тоже
        // обязана пометить текст изменившимся.
        if let Some(media) = node.get_attr("media") {
            h.write_usize(media.len());
            h.write(media.as_bytes());
        }
        return;
    }
    for &child in &node.children {
        hash_style_blocks(doc, child, preferred, h);
    }
}

/// `href` первого `<link rel~=manifest>` (UX-PARTITION-10), как написан в разметке.
pub(crate) fn manifest_link_href(doc: &Document) -> Option<String> {
    fn walk(doc: &Document, id: NodeId) -> Option<String> {
        let node = doc.get(id);
        if let NodeData::Element { name, attrs } = &node.data
            && name.local == "link"
        {
            let attr = |n: &str| attrs.iter().find(|a| a.name.local == n).map(|a| a.value.as_str());
            if attr("rel").is_some_and(|r| r.split_ascii_whitespace().any(|t| t.eq_ignore_ascii_case("manifest")))
                && let Some(href) = attr("href").map(str::trim).filter(|h| !h.is_empty())
            {
                return Some(href.to_owned());
            }
        }
        node.children.iter().find_map(|&c| walk(doc, c))
    }
    walk(doc, doc.root())
}

/// Fingerprint of every `<link>` element's `rel`/`href`/`media` in document
/// order (BUG-443).
///
/// The sibling of [`inline_style_fingerprint`] for the *external* half of the
/// cascade. Since BUG-443 the shell collects the page CSS **before** running
/// the document's scripts, so it needs to know whether those scripts touched
/// the set of linked stylesheets — a script-inserted `<link rel=stylesheet>`
/// must still reach the first cascade, and the only way to notice one is to
/// compare this hash across script execution. Cheap: no fetch, no string
/// building, one tree walk.
pub(crate) fn stylesheet_link_fingerprint(doc: &Document) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    hash_link_elements(doc, doc.root(), &mut h);
    h.write_u8(0);
    h.finish()
}

/// Р екурсивная половина [`stylesheet_link_fingerprint`].
fn hash_link_elements(doc: &Document, id: NodeId, h: &mut impl std::hash::Hasher) {
    let node = doc.get(id);
    if let NodeData::Element { name, attrs } = &node.data
        && name.local == "link"
    {
        for a in attrs {
            h.write(a.name.local.as_bytes());
            h.write_u8(0x1e);
            h.write(a.value.as_bytes());
            h.write_u8(0x1f);
        }
        h.write_u8(0xff);
    }
    for &child in &node.children {
        hash_link_elements(doc, child, h);
    }
}

/// CSS страницы, который динамический `<style>` изменить не может (BUG-743).
///
/// Позволяет пересобрать каскад после поздней вставки `<style>` целиком из
/// памяти: текст, притянутый `@import`-ами инлайновых листов (префикс — по CSS
/// Cascade L4 §6.5 правила импортированного листа идут раньше), и тела внешних
/// `<link rel=stylesheet>` (суффикс — как при первой сборке). Сетевых запросов
/// пересборка не делает, поэтому `@import` внутри *нового* `<style>` останется
/// неразрешённым; это осознанный размен — релейаут не место для сети.
#[derive(Clone)]
pub(crate) struct DynamicCssBase {
    /// Содержимое `@import`-ов каждого инлайнового `<style>`, разрешённое при
    /// загрузке, по узлу (BUG-1413: импорты стоят перед текстом СВОЕГО
    /// `<style>`, а не одним префиксом на весь документ).
    pub(crate) import_prefixes: std::collections::HashMap<NodeId, String>,
    /// Тела внешних `<link rel=stylesheet>` по узлам, в порядке документа.
    pub(crate) linked: Vec<(NodeId, String)>,
    /// LOAD-4: в `linked` доехал лист `<link>`, пришедший после первой сборки
    /// каскада, — следующая сверка (`Lumen::refresh_dynamic_css`) обязана
    /// пересобрать лист из этих частей, хотя инлайновый `<style>` не менялся.
    pub(crate) linked_dirty: bool,
    /// Хэш инлайновых `<style>`, из которых собран текущий лист.
    pub(crate) inline_fp: u64,
    /// CSSOM-5 срез 2 (BUG-897): последний увиденный
    /// `PersistentJs::document_adopted_fingerprint()` — тот же принцип, что
    /// у [`Self::inline_fp`], но для `document.adoptedStyleSheets`.
    /// `build_page_cascade` ставит сюда `0` как временный placeholder — на
    /// этом шаге JS ещё не запущен, реального значения взять неоткуда; сразу
    /// после `run_scripts_with_dom` `parse_and_layout` перезаписывает поле
    /// настоящим фингерпринтом, до того как этот `PageCascade` попадёт в
    /// `LayoutSource` и станет виден `refresh_dynamic_css`.
    pub(crate) adopted_fp: u64,
    /// BUG-493: последний увиденный `PersistentJs::cssom_epoch()` — поколение
    /// журнала CSSOM-правок (`insertRule`/`deleteRule`/`.style`). Отличие —
    /// сигнал наложить правки на каскад, по которому рисует шелл.
    pub(crate) cssom_epoch: u64,
    /// Поколение `Document::shadow_adopted_css` на момент последней сверки —
    /// `shadowRoot.adoptedStyleSheets` меняет теневые листы, не трогая
    /// документный каскад, поэтому нужен свой датчик рядом с `adopted_fp`.
    pub(crate) shadow_adopted_gen: u64,
    /// BUG-493: лист до наложения CSSOM-правок, когда текущий `stylesheet` в
    /// `LayoutSource` — уже результат `PersistentJs::patch_cascade`. Правки
    /// всегда накладываются на него, а не на прошлый результат — иначе
    /// каждая сверка применяла бы весь журнал ещё раз. `None` — текущий
    /// лист и есть исходный.
    pub(crate) pristine: Option<std::sync::Arc<lumen_css_parser::Stylesheet>>,
    /// COMPAT-PACK-CSS: текст изолированной таблицы пакета — сливается после
    /// авторских листов как при первой сборке, так и при каждой пересборке.
    pub(crate) compat_css: String,
    /// PRISM-18: тёмная таблица ночного режима для этого документа (пусто —
    /// выключен). Переключается живьём из линзы, без перезагрузки.
    pub(crate) night_css: String,
    /// PRISM-18: `night_css` сменился с последней сборки — [`Self::inline_fp`]-style
    /// сигнал, по которому `refresh_dynamic_css` пересобирает каскад.
    pub(crate) night_dirty: bool,
}

fn walk_style_blocks(
    doc: &Document,
    id: NodeId,
    csp_gate: Option<&[lumen_network::csp::CspPolicy]>,
    preferred: Option<&str>,
    media_ctx: Option<&lumen_css_parser::MediaContext>,
    out: &mut Vec<(NodeId, String)>,
    blocked: &mut Vec<String>,
) {
    let node = doc.get(id);
    if let NodeData::Element { name, .. } = &node.data
        && name.local == "style"
    {
        // BUG-1554: не из выбранного набора листов либо выключен скриптом — в каскад не входит.
        if !doc.sheet_owner_enabled(id, preferred) {
            return;
        }
        // HTML LS §4.2.3: `media` на `<style>` гейтит применение листа так же,
        // как на `<link>` — не матчащий контекст не попадает в каскад вовсе
        // (лист при этом остаётся в `document.styleSheets`, см.
        // `build_stylesheet_node_registry`).
        if let Some(ctx) = media_ctx {
            let media = node.get_attr("media").unwrap_or("");
            if !crate::stylesheets::link_media_matches(media, ctx) {
                return;
            }
        }
        let mut text = String::new();
        for &child in &node.children {
            if let NodeData::Text(s) = &doc.get(child).data {
                text.push_str(s);
            }
        }
        if let Some(policy) = csp_gate {
            let nonce = node.get_attr("nonce");
            // Срез 58: one `securitypolicyviolation` per independently
            // violated policy (CSP3 §7.8/§3.4), not just the first.
            let violated = crate::csp_enforce::violating_inline_policy(
                policy,
                &lumen_network::csp::CspDirective::StyleSrcElem,
                nonce,
                &text,
            );
            if !violated.is_empty() {
                blocked.extend(violated.into_iter().map(str::to_owned));
                return;
            }
        }
        // CSS Syntax §4.3.5: EOF ends a string, but the `\n` separating this block
        // from the next would turn it into a bad-string and drop the declaration
        // (`color: var(--a, "` at the end of a `<style>`, BUG-1500).
        if let Some(quote) = open_string_quote_at_end(&text) {
            text.push(quote);
        }
        text.push('\n');
        out.push((id, text));
        return;
    }
    for &child in &node.children {
        walk_style_blocks(doc, child, csp_gate, preferred, media_ctx, out, blocked);
    }
}

/// The quote of a string token still open at the end of `css` (strings, escapes
/// and comments tracked; a newline ends a string as a bad-string), else `None`.
fn open_string_quote_at_end(css: &str) -> Option<char> {
    let mut chars = css.chars().peekable();
    let mut quote: Option<char> = None;
    while let Some(c) = chars.next() {
        match (quote, c) {
            (_, '\\') => {
                chars.next();
            }
            (Some(q), c) if c == q => quote = None,
            (Some(_), '\n') => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '/') if chars.peek() == Some(&'*') => {
                chars.next();
                let mut prev = ' ';
                for d in chars.by_ref() {
                    if prev == '*' && d == '/' {
                        break;
                    }
                    prev = d;
                }
            }
            (None, _) => {}
        }
    }
    quote
}

/// GAP-CSPENF срез 23: walk the whole tree once and collect every element
/// whose `style=""` attribute `style-src-attr`/`style-src`/`default-src`
/// forbids (`crate::csp_enforce::violating_style_attr_policy`) — the last
/// inline class срезы 21/22 named as not covered (those gate `<style>`
/// element text; this gates the attribute). Returns the blocked set (handed
/// to [`lumen_dom::Document::set_style_attr_csp_blocked`], the only thing
/// `lumen_layout`'s cascade consults — see that method's doc comment for why
/// the decision travels as bare node ids) plus, in the same document order,
/// the text of the policy that blocked each one (срез 57 — was a bare count;
/// CSP3 §7.8 wants the violated policy's own `originalPolicy`), so the
/// caller can fire one `securitypolicyviolation` per blocked node the same
/// one-shot-push way [`extract_style_blocks`] already does for blocked
/// `<style>` blocks.
pub(crate) fn collect_style_attr_csp_blocked(
    doc: &Document,
    csp_gate: Option<&[lumen_network::csp::CspPolicy]>,
) -> (std::collections::HashSet<NodeId>, Vec<String>) {
    let mut blocked = std::collections::HashSet::new();
    let mut policies = Vec::new();
    if let Some(policy) = csp_gate {
        walk_style_attrs(doc, doc.root(), policy, &mut blocked, &mut policies);
    }
    (blocked, policies)
}

fn walk_style_attrs(
    doc: &Document,
    id: NodeId,
    policy: &[lumen_network::csp::CspPolicy],
    blocked: &mut std::collections::HashSet<NodeId>,
    policies: &mut Vec<String>,
) {
    let node = doc.get(id);
    if let Some(style) = node.get_attr("style")
        && !style.is_empty()
    {
        // Срез 58: one `securitypolicyviolation` per independently violated
        // policy (CSP3 §7.8/§3.4), not just the first.
        let violated = crate::csp_enforce::violating_style_attr_policy(policy, style);
        if !violated.is_empty() {
            blocked.insert(id);
            policies.extend(violated.into_iter().map(str::to_owned));
        }
    }
    for &child in &node.children {
        walk_style_attrs(doc, child, policy, blocked, policies);
    }
}

/// Формат заголовка окна. С title из страницы — `"<title> — Lumen"`,
/// без — fallback на версию билда.
pub(crate) fn window_title(page_title: Option<&str>) -> String {
    match page_title {
        Some(t) => format!("{t} — Lumen"),
        None => format!("Lumen {}", env!("CARGO_PKG_VERSION")),
    }
}

// ── HTML5 Drag and Drop state (PH3-9) ────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    /// GAP-CSPENF срез 21: two `<style>` blocks, one with a matching `nonce`,
    /// one without — proves the DOM-walking plumbing (`get_attr("nonce")` +
    /// per-node gate) rather than the match logic itself, which
    /// `csp_enforce::tests` already covers exhaustively.
    #[test]
    fn extract_style_blocks_skips_only_the_blocked_node() {
        let doc = lumen_html_parser::parse(
            "<style nonce=\"abc\">a{color:red}</style><style>b{color:blue}</style>",
        );
        let policy = lumen_network::csp::parse_csp_header("style-src 'nonce-abc'");
        let (css, blocked) = extract_style_blocks(&doc, Some(std::slice::from_ref(&policy)), None);
        assert!(css.contains("a{color:red}"));
        assert!(!css.contains("b{color:blue}"));
        assert_eq!(blocked, vec![policy.raw.clone()]);
    }

    /// BUG-1500: a string left open at the end of a `<style>` is closed before the
    /// block separator, so the `\n` does not turn it into a bad-string.
    #[test]
    fn extract_style_blocks_closes_a_string_open_at_eof() {
        let doc = lumen_html_parser::parse("<style>p{color:var(--a, \"</style><style>b{x:\"y\"}</style>");
        let (css, _) = extract_style_blocks(&doc, None, None);
        assert!(css.starts_with("p{color:var(--a, \"\"\n"), "{css:?}");
        assert!(css.contains("b{x:\"y\"}\n"));
        assert_eq!(open_string_quote_at_end("a{b:'c\\'d"), Some('\''));
        assert_eq!(open_string_quote_at_end("a{b:\"c\" /* \" */ }"), None);
        assert_eq!(open_string_quote_at_end("a{b:\"c\nd"), None);
    }

    #[test]
    fn extract_style_blocks_no_policy_keeps_everything() {
        let doc = lumen_html_parser::parse("<style>a{color:red}</style>");
        let (css, blocked) = extract_style_blocks(&doc, None, None);
        assert!(css.contains("a{color:red}"));
        assert!(blocked.is_empty());
    }

    /// GAP-CSPENF срез 23: `style-src-attr 'none'` blocks exactly the one
    /// element carrying a non-empty `style=""` attribute — proves the
    /// DOM-walking plumbing, not `style_attribute_blocked` itself (already
    /// covered exhaustively by `csp_enforce::tests`).
    #[test]
    fn collect_style_attr_csp_blocked_finds_only_the_styled_node() {
        let doc = lumen_html_parser::parse(
            "<div style=\"color:red\">a</div><div>b</div>",
        );
        let policy = lumen_network::csp::parse_csp_header("style-src-attr 'none'");
        let (blocked, policies) = collect_style_attr_csp_blocked(&doc, Some(std::slice::from_ref(&policy)));
        assert_eq!(policies, vec![policy.raw.clone()]);
        assert_eq!(blocked.len(), 1);
    }

    #[test]
    fn collect_style_attr_csp_blocked_no_policy_blocks_nothing() {
        let doc = lumen_html_parser::parse("<div style=\"color:red\">a</div>");
        let (blocked, policies) = collect_style_attr_csp_blocked(&doc, None);
        assert!(policies.is_empty());
        assert!(blocked.is_empty());
    }

    #[test]
    fn collect_style_attr_csp_blocked_unsafe_inline_allows() {
        let doc = lumen_html_parser::parse("<div style=\"color:red\">a</div>");
        let policy = lumen_network::csp::parse_csp_header("style-src-attr 'unsafe-inline'");
        let (blocked, policies) = collect_style_attr_csp_blocked(&doc, Some(std::slice::from_ref(&policy)));
        assert!(policies.is_empty());
        assert!(blocked.is_empty());
    }
}

#[cfg(test)]
mod manifest_link_tests {
    use super::*;

    #[test]
    fn finds_manifest_link_among_other_links() {
        let doc = lumen_html_parser::parse(
            r#"<head><link rel="stylesheet" href="a.css"><link rel="Manifest icon" href=" /m.json "></head>"#,
        );
        assert_eq!(manifest_link_href(&doc).as_deref(), Some("/m.json"));
    }

    #[test]
    fn none_without_manifest_link() {
        let doc = lumen_html_parser::parse(r#"<head><link rel="icon" href="/m.json"></head>"#);
        assert_eq!(manifest_link_href(&doc), None);
    }
}
