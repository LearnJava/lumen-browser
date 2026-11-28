//! Everything about `<script>` elements on the page-load path: collecting them
//! in document order, resolving and fetching their sources, the import map,
//! the parser-insertion log replayed to `MutationObserver`, and the two
//! executors that hand the collected bodies to the JS runtime.
//!
//! Moved out of `main.rs` by the SPLIT track (batch SH-3c); behaviour and
//! signatures are unchanged.

use crate::*;

/// A `<script>` to execute: either an inline body or an external `src`.
///
/// Produced by [`collect_scripts_ordered`] in document order; external entries
/// are resolved + fetched by [`resolve_script_sources`].
pub(crate) enum ScriptSource {
    /// Inline `<script>` body (concatenated text children) plus the id of the
    /// `<script>` element itself, which backs `document.currentScript` while the
    /// body runs (BUG-486).
    Inline(NodeId, String),
    /// External `<script src="...">` — raw `src` attribute, resolved relative
    /// to the document base, plus the element's id (see [`ScriptSource::Inline`]).
    External(NodeId, String),
}

/// True for `type` values that designate an executable classic script
/// (HTML LS §2.1.5 "JavaScript MIME type"). An absent/empty `type` is classic.
/// Everything else (`module`, `importmap`, `application/json`,
/// `application/ld+json`, `speculationrules`, templates) is data, not code.
pub(crate) fn is_classic_script_type(t: Option<&str>) -> bool {
    match t {
        None => true,
        Some(t) => {
            let t = t.trim();
            t.is_empty()
                || matches!(
                    t.to_ascii_lowercase().as_str(),
                    "text/javascript"
                        | "application/javascript"
                        | "application/ecmascript"
                        | "application/x-ecmascript"
                        | "application/x-javascript"
                        | "text/ecmascript"
                        | "text/javascript1.0"
                        | "text/javascript1.1"
                        | "text/javascript1.2"
                        | "text/javascript1.3"
                        | "text/javascript1.4"
                        | "text/javascript1.5"
                        | "text/jscript"
                        | "text/livescript"
                        | "text/x-ecmascript"
                        | "text/x-javascript"
                )
        }
    }
}

/// Walk the DOM in document order, classifying `<script>` elements into the
/// parser-blocking `classic` list and the `deferred` list (HTML LS §4.12.1.1
/// «prepare the script element», step 31). Unlike [`collect_inline_scripts`],
/// external `<script src>` are recorded as [`ScriptSource::External`] so the
/// caller can fetch and execute their bodies (BUG-164).
///
/// `deferred` is «the list of scripts that will execute when the document has
/// finished parsing», in document order: every `type=module` script and every
/// external classic `<script defer src>` without `async` (BUG-1120 — until then
/// the latter ran in document order, before inline scripts further down, and a
/// bundle reading data that a tail-of-body inline script sets died on start).
/// `defer` on an inline classic script is ignored, as the spec requires.
/// Classic `async` is not modelled here: such a script still runs in document
/// order. Живое окно берёт [`collect_scripts_split_async`] (LOAD-3A).
pub(crate) fn collect_scripts_ordered(
    doc: &Document,
    id: NodeId,
    classic: &mut Vec<ScriptSource>,
    deferred: &mut Vec<ScriptSource>,
) {
    collect_scripts_impl(doc, id, classic, deferred, None);
}

/// LOAD-3A: как [`collect_scripts_ordered`], но внешний классический `<script async src>`
/// уходит в `asyncs` — его не ждёт ни парсер, ни `DOMContentLoaded` (HTML LS §4.12.1.1
/// шаг 31: «выполнить как можно скорее»). Остальные списки те же. Асинхронный модуль
/// по-прежнему идёт в `deferred`.
pub(crate) fn collect_scripts_split_async(
    doc: &Document,
    id: NodeId,
    classic: &mut Vec<ScriptSource>,
    deferred: &mut Vec<ScriptSource>,
    asyncs: &mut Vec<ScriptSource>,
) {
    collect_scripts_impl(doc, id, classic, deferred, Some(asyncs));
}

fn collect_scripts_impl(
    doc: &Document,
    id: NodeId,
    classic: &mut Vec<ScriptSource>,
    deferred: &mut Vec<ScriptSource>,
    mut asyncs: Option<&mut Vec<ScriptSource>>,
) {
    let node = doc.get(id);
    if let NodeData::Element { name, .. } = &node.data
        && name.local == "script"
    {
        // В foreign content (SVG/MathML) <script> может содержать дочерние
        // элементы, включая вложенные <script>: их `</script>` закрывается
        // раньше внешнего, поэтому по HTML LS §13.2.6.5 они исполняются
        // ПЕРВЫМИ (execution-timing/138-143). Собираем их до собственного
        // текста — post-order внутри script-элемента.
        for &child in &node.children {
            collect_scripts_impl(doc, child, classic, deferred, asyncs.as_deref_mut());
        }
        // GAP-XMLDOC срез 13 (BUG-685): a foreign (SVG/MathML) `<script>`
        // the parser closed without a genuine HTML LS §13.2.6.5 execution
        // trigger — see `Document::mark_foreign_script_not_executable` —
        // still has its parsed text/attributes in the tree, but a real
        // engine never sets its "already started" flag, so it must not
        // run here either.
        if !doc.is_script_executable(id) {
            return;
        }
        let script_type = node.get_attr("type").map(|t| t.trim());
        let is_module = script_type.is_some_and(|t| t.eq_ignore_ascii_case("module"));
        // Only module + classic-JS scripts execute; everything else is data.
        if !is_module && !is_classic_script_type(script_type) {
            return;
        }
        // `nomodule` (HTML LS §4.12.1): классический скрипт с этим атрибутом —
        // запасная сборка для движка БЕЗ модулей, и движок с модулями обязан её
        // пропустить. Пока не пропускали, сайт с парой module/nomodule получал
        // обе сборки разом: legacy-бандл и современный монтировались в один и
        // тот же корень и гасили друг друга (живой пример — форма входа
        // id.tbank.ru, 2026-08-17).
        if !is_module && node.get_attr("nomodule").is_some() {
            return;
        }
        // HTML LS §4.12.1 step 24: legacy `for`/`event` handler attributes —
        // classic-скрипт с ОБЕИМИ исполняется, только когда `for` —
        // «window», а `event` — «onload»/«onload()»; иначе — не запускается
        // вовсе (execution-timing/149; зеркалит гейт в `_lumen_script_prepare`).
        if !is_module
            && node.get_attr("event").is_some()
            && node.get_attr("for").is_some()
        {
            let event_ok = node.get_attr("event").is_some_and(|e| {
                let e = e.trim();
                e.eq_ignore_ascii_case("onload") || e.eq_ignore_ascii_case("onload()")
            });
            let for_ok = node
                .get_attr("for")
                .is_some_and(|f| f.trim().eq_ignore_ascii_case("window"));
            if !(event_ok && for_ok) {
                return;
            }
        }
        // `src` wins over inline body (HTML LS §4.12.1 — inline ignored if set).
        // GAP-XMLDOC срез 13 (BUG-685): SVG's `<script>` names its external
        // source `href` (or the legacy `xlink:href`), not `src` — measured
        // on the vendored `unclosed-svg-script.html` self-closing subtest.
        let external_src = node.get_attr("src").or_else(|| {
            if name.namespace == Namespace::Svg {
                node.get_attr("href").or_else(|| node.get_attr("xlink:href"))
            } else {
                None
            }
        });
        // §4.12.1.1 шаг 31: модуль без `async` и внешний классический
        // `defer` без `async` ждут конца разбора. Асинхронный модуль тоже
        // идёт сюда — отдельной очереди «как можно скорее» у шелла нет.
        let is_deferred = is_module
            || (external_src.is_some()
                && name.namespace == Namespace::Html
                && node.get_attr("defer").is_some()
                && node.get_attr("async").is_none());
        let is_async_classic = !is_module
            && external_src.is_some()
            && name.namespace == Namespace::Html
            && node.get_attr("async").is_some();
        let target = match asyncs.as_deref_mut() {
            Some(asyncs) if is_async_classic => asyncs,
            _ if is_deferred => deferred,
            _ => classic,
        };
        if let Some(src) = external_src {
            let src = src.trim();
            if !src.is_empty() {
                target.push(ScriptSource::External(id, src.to_owned()));
            }
            return;
        }
        let mut text = String::new();
        for &child in &node.children {
            if let NodeData::Text(s) = &doc.get(child).data {
                text.push_str(s);
            }
        }
        // «child text content» спеки — СЫРАЯ строка, без trim: пробельное
        // тело — валидная (пустая) программа, которая всё равно проходит
        // «prepare» и получает «already started» (execution-timing/057-060:
        // `<script> </script>` + поздний appendChild текста исполняться не
        // должен — скрипт уже «has run»).
        if !text.is_empty() {
            target.push(ScriptSource::Inline(id, text));
        }
        return;
    }
    for &child in &node.children {
        collect_scripts_impl(doc, child, classic, deferred, asyncs.as_deref_mut());
    }
}

/// Скрипт, готовый к исполнению: тело плюс собственный адрес внешнего файла.
///
/// Адрес нужен только модулям — он служит базой их относительных импортов
/// (`./chunk.js` бандла с CDN обязан резолвиться от CDN, а не от документа).
/// У inline-скриптов его нет.
pub(crate) struct ResolvedScript {
    /// Узел `<script>`, из которого тело взято (для `document.currentScript`).
    pub(crate) node: NodeId,
    /// Исходный текст скрипта.
    pub(crate) source: String,
    /// Абсолютный URL внешнего `<script src>`; `None` у inline и `file://`.
    pub(crate) url: Option<String>,
    /// Исход загрузки внешнего файла: `Some(true)` — тело получено,
    /// `Some(false)` — не получено (в `source` пусто, исполнять нечего),
    /// `None` — скрипт инлайновый, внешнего файла у него нет.
    ///
    /// BUG-804: HTML LS §4.12.1 требует выстрелить `load` на элементе после
    /// исполнения внешнего скрипта и `error` — если файл не пришёл, и делает
    /// это **независимо от того, кто вставил элемент**. Парсерный `<script>`
    /// не проходит через JS-хук вставки (`_lumen_resource_track` знает только
    /// об элементах из `createElement`), поэтому исход его загрузки известен
    /// только здесь — и передаётся на JS-сторону прямо в цикле исполнения,
    /// где порядок «выполнили тело → выстрелили `load`» получается даром.
    /// `None` не диспатчит ничего: у инлайнового скрипта «from an external
    /// file» ложно, и события по спецификации нет вовсе.
    pub(crate) external_ok: Option<bool>,
    /// GAP-CSPENF срез 6: non-empty when `external_ok == Some(false)` because
    /// `script-src`/`default-src` blocked the fetch (not a network/decode
    /// failure) — the caller uses this to fire one `securitypolicyviolation`
    /// per entry alongside the element's `error` event, with `url` as
    /// `blockedURI`. Срез 56: carries the SPECIFIC violating policy's raw
    /// text (captured in [`resolve_script_sources`], where `self_origin` is
    /// still in scope), not `run_scripts_with_dom`'s later, combined
    /// `document_csp_policy` text — that document does not have
    /// `self_origin` available to re-derive which policy actually blocked
    /// this URL. Срез 58: `Vec<String>`, not `Option<String>` — one entry per
    /// independently violated policy (CSP3 §7.8/§3.4), not just the first.
    pub(crate) csp_blocked: Vec<String>,
}

impl ResolvedScript {
    /// Внешний `<script src>`, тело которого получить не удалось.
    ///
    /// Остаётся в списке ровно ради своего `error` (BUG-804): тела нет, так что
    /// цикл исполнения его пропускает, но элемент по HTML LS §4.12.1 обязан
    /// сообщить странице об отказе. Заодно узел остаётся границей отрезка в
    /// [`ParserInsertLog`] — настоящий парсер тоже вставил его в дерево.
    pub(crate) fn failed(node: NodeId) -> Self {
        Self { node, source: String::new(), url: None, external_ok: Some(false), csp_blocked: Vec::new() }
    }

    /// Внешний `<script src>`, чей fetch `script-src`/`default-src`
    /// запретил до сети (GAP-CSPENF срез 6) — тот же "нет тела → `error`"
    /// исход, что и [`Self::failed`], плюс резолвленный `url` для
    /// `securitypolicyviolation.blockedURI` и `policy_texts` — сырой текст
    /// каждой нарушенной политики (срез 56/58) для `originalPolicy`.
    fn blocked_by_csp(node: NodeId, url: String, policy_texts: Vec<String>) -> Self {
        Self {
            node,
            source: String::new(),
            url: Some(url),
            external_ok: Some(false),
            csp_blocked: policy_texts,
        }
    }
}

/// Выстрелить `load`/`error` на элементе `<script>`, который вставил парсер.
///
/// Диспатч синхронный, а не задачей: §4.12.1 стреляет `load` сразу после того,
/// как тело отработало, то есть ДО следующего скрипта документа — страница,
/// которая в следующем же `<script>` читает выставленный обработчиком флаг,
/// обязана его увидеть. Отложить событие задачей значило бы доставить его
/// после всего разбора, что ломает этот порядок.
#[cfg(feature = "v8")]
pub(crate) fn fire_parser_script_event(
    rt: &lumen_js::v8_runtime::V8JsRuntime,
    node: NodeId,
    external_ok: Option<bool>,
) {
    use lumen_core::ext::JsRuntime as _;
    let Some(ok) = external_ok else { return };
    let kind = if ok { "load" } else { "error" };
    let _ = rt.eval(&format!("_lumen_resource_fire({}, '{kind}');", node.index()));
}

/// Журнал вставок, которые сделал парсер, — для `MutationObserver` (BUG-827).
///
/// Шелл разбирает документ целиком и только потом исполняет скрипты, поэтому к
/// моменту, когда страничный `new MutationObserver(…).observe(…)` вообще может
/// быть выполнен, дерево уже построено и «вставлять» нечего — записей о
/// парсерных узлах не возникало ни одной, хотя DOM §4.3 вешает постановку
/// записи на сам шаг «insert a node», а не на конкретный API: узел, написанный
/// парсером, обязан дать `childList`-запись ровно так же, как `appendChild`.
///
/// Журнал восстанавливает тот порядок, в котором потоковый парсер вставлял бы
/// узлы (обход дерева в document order), и режет его границами исполняемых
/// классических `<script>`: перед скриптом K на JS-сторону уходит всё, что
/// настоящий парсер вставил бы до него, включая сам элемент `<script>` и его
/// текст. Остаток документа уходит после последнего классического скрипта —
/// отложенные модули по HTML LS §8.1.3.1 исполняются уже после разбора.
pub(crate) struct ParserInsertLog {
    /// `(родитель, вставленный ребёнок)` в порядке дерева.
    pub(crate) pairs: Vec<(usize, usize)>,
    /// Для каждого исполняемого `<script>` — конец его поддерева в `pairs`.
    pub(crate) script_end: HashMap<NodeId, usize>,
    /// Сколько пар уже отдано (или пропущено) — граница следующего отрезка.
    pub(crate) cursor: usize,
}

impl ParserInsertLog {
    /// Обойти дерево `doc` и запомнить границы поддеревьев узлов `scripts`.
    pub(crate) fn build(doc: &Document, scripts: &[ResolvedScript]) -> Self {
        let mut log = Self { pairs: Vec::new(), script_end: HashMap::new(), cursor: 0 };
        // Без классических скриптов наблюдателя ставить некому: модули по
        // §8.1.3.1 отложены и исполняются, когда парсер уже всё вставил.
        if scripts.is_empty() {
            return log;
        }
        let boundaries: std::collections::HashSet<NodeId> =
            scripts.iter().map(|s| s.node).collect();
        // Сам корень документа ниоткуда не вставляется — начинаем с его детей.
        log.walk(doc, doc.root(), &boundaries);
        log
    }

    fn walk(&mut self, doc: &Document, id: NodeId, boundaries: &std::collections::HashSet<NodeId>) {
        for &child in &doc.get(id).children {
            self.pairs.push((id.index(), child.index()));
            self.walk(doc, child, boundaries);
            if boundaries.contains(&child) {
                self.script_end.insert(child, self.pairs.len());
            }
        }
    }

    /// Граница отрезка: конец поддерева `upto` либо весь остаток при `None`.
    pub(crate) fn segment_end(&self, upto: Option<NodeId>) -> usize {
        match upto {
            Some(n) => self.script_end.get(&n).copied().unwrap_or(self.pairs.len()),
            None => self.pairs.len(),
        }
    }
}

/// Видимость парсерного будущего во время исполнения parser-blocking
/// скриптов (execution-timing/026-класс, BUG-parser-ahead).
///
/// Шелл разбирает документ целиком до первого скрипта, поэтому к моменту
/// исполнения script#K в DOM уже лежат узлы, которые настоящий парсер ещё
/// не вставил: `getElementsByTagName('script')` видит будущие элементы,
/// `document.body` отвечает раньше времени и т.п. Эта структура прячет
/// «будущее» физическим detach'ем поддеревьев и возвращает его по мере того,
/// как парсер «доходил» бы до очередного скрипта.
///
/// Видимое множество — префикс дерева в document order: всё до конца
/// поддерева текущего скрипта включительно. Скрытое — набор frontier-под-
/// деревьев (узлы с rank > cutoff, чей родитель видим); внутри каждого из
/// них скрыто всё поддерево целиком, поэтому скрытый узел невозможно
/// «дотянуться» из скрипта — он не участвует ни в одном обходе DOM.
///
/// Ранги — позиции пар `(parent, child)` из [`ParserInsertLog`]: тот же
/// обход дерева в document order, так что `rank(v) <= segment_end(script)`
/// в точности означает «парсер вставил v до конца script'а».
#[cfg(feature = "v8")]
struct ParseVisibility {
    /// `NodeId` → позиция в document-order обходе (1-based; корень и узлы,
    /// созданные скриптами после разбора, в карте отсутствуют → rank 0).
    rank: HashMap<NodeId, usize>,
    /// `(ребёнок, родитель)` в порядке document-order обхода — `order[i-1]`
    /// это узел с rank `i`. Тот же обход, что и `ParserInsertLog::pairs`,
    /// но в `NodeId` — нужен для prime/sync без повторного walk'а.
    order: Vec<(NodeId, NodeId)>,
    /// Сейчас отсоединённые frontier-узлы: nid → его родитель (detach стирает
    /// `parent`, поэтому он запоминается здесь для обратной вставки).
    hidden: HashMap<NodeId, NodeId>,
    /// Родители, чей список детей меняли prime/sync/cut_frontier с прошлой
    /// [`Self::drain_touched`]. DOM-журнал (`content_journal`) эти мутации
    /// видит, а JS-трекер `dom_touched` — нет: без записи same-tick flush
    /// считал бы документ чистым и отдавал устаревшие `layout_rects`
    /// (scroll-target-group-013: `getBoundingClientRect` после клика).
    touched: Vec<NodeId>,
}

#[cfg(feature = "v8")]
impl ParseVisibility {
    /// Собрать ранги по журналу парсерных вставок. Вызывается один раз —
    /// дерево статично с точки зрения разметки (скриптовые мутации видимых
    /// узлов на ранги не влияют).
    fn build(log: &ParserInsertLog) -> Self {
        let mut rank = HashMap::with_capacity(log.pairs.len() + 1);
        let mut order = Vec::with_capacity(log.pairs.len());
        for (i, &(parent, child)) in log.pairs.iter().enumerate() {
            let child = NodeId::from_index(child);
            rank.insert(child, i + 1);
            order.push((child, NodeId::from_index(parent)));
        }
        Self { rank, order, hidden: HashMap::new(), touched: Vec::new() }
    }

    fn rank_of(&self, nid: NodeId) -> usize {
        self.rank.get(&nid).copied().unwrap_or(0)
    }

    /// Первичная расстановка перед первым parser-blocking скриптом:
    /// отсоединить всё, что парсер ещё не вставил к концу его поддерева
    /// (`seg` — `ParserInsertLog::segment_end` этого скрипта).
    fn prime(&mut self, doc: &mut Document, seg: usize) {
        for i in 0..self.order.len() {
            let (child, parent) = self.order[i];
            if i < seg || self.rank_of(parent) > seg {
                continue;
            }
            doc.detach(child);
            self.hidden.insert(child, parent);
            self.touched.push(parent);
        }
    }

    /// Довести видимое множество до `seg`: отсоединённые раньше узлы с
    /// rank <= seg возвращаются в дерево (вместе со всем поддеревом —
    /// детачили целиком), а внутри них заново отсекаются узлы, которые
    /// парсер к `seg` ещё не вставил. `seg == usize::MAX` — «парсер дошёл
    /// до конца», возвращается всё.
    fn sync(&mut self, doc: &mut Document, seg: usize) {
        // Отсоединённые узлы, чей черёд наступил, — в порядке рангов, чтобы
        // родитель возвращался раньше потомка (rank(parent) < rank(child)).
        let mut reveal: Vec<(usize, NodeId, NodeId)> = self
            .hidden
            .iter()
            .filter(|(nid, _)| self.rank_of(**nid) <= seg)
            .map(|(&nid, &parent)| (self.rank_of(nid), nid, parent))
            .collect();
        reveal.sort_unstable_by_key(|t| t.0);
        for (_, nid, parent) in reveal {
            self.hidden.remove(&nid);
            self.attach_at_rank(doc, parent, nid);
            self.touched.push(parent);
            self.cut_frontier(doc, nid, seg);
        }
    }

    /// Вставить `nid` в `parent` на его место в document order: перед первым
    /// ребёнком с большим рангом. Дети без ранга (созданные скриптами после
    /// разбора — document.write, appendChild) пропускаются: по спецификации
    /// они стоят РАНЬШЕ ещё нераспарсенного хвоста, так что скрытый узел
    /// встаёт после них.
    fn attach_at_rank(&self, doc: &mut Document, parent: NodeId, nid: NodeId) {
        let r = self.rank_of(nid);
        let mut reference = None;
        for &c in &doc.get(parent).children {
            if self.rank_of(c) > r {
                reference = Some(c);
                break;
            }
        }
        match reference {
            Some(rf) => doc.insert_before(nid, rf),
            None => doc.append_child(parent, nid),
        }
    }

    /// После возврата `root` в дерево отсечь его потомков, которые парсер к
    /// `seg` ещё не вставил: обход вглубь, узел с rank > seg и видимым
    /// родителем становится новым frontier (detach + запись в `hidden`), а
    /// поддерево узла с rank > seg пропускается целиком — все его ранги
    /// больше `seg` по построению preorder.
    fn cut_frontier(&mut self, doc: &mut Document, root: NodeId, seg: usize) {
        let mut stack: Vec<(NodeId, NodeId)> = doc
            .get(root)
            .children
            .iter()
            .rev()
            .map(|&c| (c, root))
            .collect();
        while let Some((nid, parent)) = stack.pop() {
            let r = self.rank_of(nid);
            if r > seg {
                if self.rank_of(parent) <= seg {
                    doc.detach(nid);
                    self.hidden.insert(nid, parent);
                    self.touched.push(parent);
                }
                continue;
            }
            for &c in doc.get(nid).children.iter().rev() {
                stack.push((c, nid));
            }
        }
    }

    /// «Парсер дошёл до конца» — вернуть всё скрытое.
    fn reveal_all(&mut self, doc: &mut Document) {
        self.sync(doc, usize::MAX);
    }

    /// Забрать родителей, чьи списки детей менялись с прошлой выгрузки.
    fn drain_touched(&mut self) -> Vec<NodeId> {
        std::mem::take(&mut self.touched)
    }

    /// Переписать записанного родителя скрытых детей `from` на `to`.
    ///
    /// document.write может «закрыть» script лишним `</script>`: JS-сторона
    /// (`_lumen_dw_evict_after_insert_point`) переносит к родителю script'а
    /// видовых детей после точки вставки, но скрытые ею недостижимы — без
    /// этой поправки они вернулись бы в дерево внутрь уже «закрытого»
    /// script'а (execution-timing/143). Потомки скрытых узлов идут за своими
    /// родителями сами — переписывать нужно только прямых детей.
    fn reparent_hidden_children(&mut self, from: NodeId, to: NodeId) {
        for parent in self.hidden.values_mut() {
            if *parent == from {
                *parent = to;
            }
        }
    }
}

/// Подхватить свежие `_lumen_script_truncated` со стороны JS и переписать
/// скрытым детям «закрытых» script'ов родителя на их текущего (пост-эвикшн).
///
/// Зовётся после каждого parser-blocking скрипта: document.write внутри
/// него может урезать текст внешнего script'а, и скрытый «хвост» обязан
/// прикрепиться к тому же родителю, куда JS перенёс видимую часть.
/// Вложенные закрытия (несколько script'ов разом) обрабатываются от
/// глубокого к мелкому — эвикшн внутреннего script'а может сам попасть
/// под внешний.
#[cfg(feature = "v8")]
fn sync_truncated_visibility(
    vis: &mut ParseVisibility,
    doc_arc: &std::sync::Arc<std::sync::Mutex<Document>>,
    rt: &lumen_js::v8_runtime::V8JsRuntime,
    seen: &mut std::collections::HashSet<u32>,
) {
    use lumen_core::ext::JsRuntime as _;
    // `__nid__` в JS — `NodeId::raw()` (index+generation), поэтому ключи
    // `_lumen_script_truncated` приходят в raw-пространстве.
    // ВАЖНО: eval идёт ДО захвата `doc_arc` — под мьютексом JS-поток
    // страницы может ждать этот же мьютекс (peer-вызов фрейма → DOM-доступ),
    // и круг замыкается в дедлок/голодание (execution-timing/039).
    let Ok(val) = rt.eval(
        "(typeof _lumen_script_truncated === 'undefined' ? '[]' \
         : JSON.stringify(Object.keys(_lumen_script_truncated).map(Number)))",
    ) else {
        return;
    };
    let lumen_core::ext::JsValue::String(s) = val else { return };
    let Ok(list) = serde_json::from_str::<Vec<u32>>(&s) else { return };
    let fresh: Vec<u32> = list.into_iter().filter(|k| seen.insert(*k)).collect();
    if fresh.is_empty() {
        return;
    }
    let doc = doc_arc.lock().unwrap_or_else(|e| e.into_inner());
    let depth = |doc: &Document, nid: NodeId| {
        let mut d = 0usize;
        let mut cur = doc.get(nid).parent;
        while let Some(p) = cur {
            d += 1;
            cur = doc.get(p).parent;
        }
        d
    };
    let mut resolved: Vec<(usize, NodeId)> = fresh
        .iter()
        .filter_map(|&k| doc.resolve(k).map(|nid| (depth(&doc, nid), nid)))
        .collect();
    resolved.sort_by_key(|t| std::cmp::Reverse(t.0));
    for (_, nid) in resolved {
        let Some(to) = doc.get(nid).parent else { continue };
        vis.reparent_hidden_children(nid, to);
    }
}

/// Отдать JS-стороне парсерные вставки вплоть до `upto` (см. [`ParserInsertLog`]).
///
/// Наблюдателей нет — строку не строим вовсе: запись, поставленная до
/// `observe()`, всё равно никому не доставляется, а сериализация вставок целого
/// документа не бесплатна. Курсор двигается в обоих случаях.
#[cfg(feature = "v8")]
pub(crate) fn flush_parser_inserts(
    log: &mut ParserInsertLog,
    upto: Option<NodeId>,
    rt: &lumen_js::v8_runtime::V8JsRuntime,
) {
    use lumen_core::ext::JsRuntime as _;
    use std::fmt::Write as _;

    let end = log.segment_end(upto);
    if end <= log.cursor {
        return;
    }
    let observing = matches!(
        rt.eval("_lumen_mo_observing()"),
        Ok(lumen_core::ext::JsValue::Bool(true))
    );
    if observing {
        let mut js = String::with_capacity((end - log.cursor) * 12 + 32);
        js.push_str("_lumen_mo_parser_inserted([");
        for (i, (parent, child)) in log.pairs[log.cursor..end].iter().enumerate() {
            if i > 0 {
                js.push(',');
            }
            let _ = write!(js, "{parent},{child}");
        }
        js.push_str("]);");
        if let Err(e) = rt.eval(&js) {
            eprintln!("MutationObserver: парсерные вставки не доставлены: {e}");
        }
    }
    log.cursor = end;
}

/// Всё, что решение «брать ли скрипт и как» берёт от документа, а не от элемента.
///
/// LOAD-3A: вынесено из [`resolve_script_sources`], чтобы фоновый поток async-скриптов
/// работал без `&Document` — снимок снимается один раз на потоке конвейера.
pub(crate) struct ScriptFetchEnv {
    csp_gate: Option<(Vec<lumen_network::csp::CspPolicy>, String)>,
    self_origin: Option<lumen_network::Origin>,
    referrer_policy: lumen_network::ReferrerPolicy,
}

impl ScriptFetchEnv {
    pub(crate) fn of(doc: &Document, base: &ResourceBase) -> Self {
        let csp_gate = {
            let root = doc.root();
            crate::csp_enforce::document_csp_policy(doc, root)
        };
        Self {
            csp_gate,
            self_origin: base.origin(),
            // GAP-REFERRER срез 3: `<script src>`'s `Referer` respects the
            // document's own `<meta name=referrer>`/`Referrer-Policy` header instead
            // of always the project default — see
            // `resource_base::document_referrer_policy`'s doc comment.
            referrer_policy: crate::resource_base::document_referrer_policy(doc),
        }
    }
}

/// Атрибуты самого `<script>`, от которых зависит его fetch (снимок для [`resolve_one_script`]).
pub(crate) struct ScriptElementMeta {
    referrer_policy: Option<lumen_network::ReferrerPolicy>,
    nonce: Option<String>,
    integrity: Option<String>,
}

impl ScriptElementMeta {
    pub(crate) fn of(doc: &Document, nid: NodeId) -> Self {
        let node = doc.get(nid);
        Self {
            referrer_policy: node
                .get_attr("referrerpolicy")
                .and_then(lumen_network::ReferrerPolicy::parse),
            nonce: node.get_attr("nonce").map(str::to_owned),
            integrity: node.get_attr("integrity").map(str::to_owned),
        }
    }
}

impl ScriptSource {
    /// Узел `<script>`, из которого взят источник.
    pub(crate) fn node(&self) -> NodeId {
        match self {
            ScriptSource::Inline(nid, _) | ScriptSource::External(nid, _) => *nid,
        }
    }
}

/// Resolve [`ScriptSource`] items to JS source strings in document order,
/// fetching external `<script src>` bodies via the subresource fetcher
/// (mirrors [`load_linked_stylesheets`]). A failed fetch is logged and kept in
/// the list with an empty body and `external_ok: Some(false)` — one broken
/// script must not abort the rest of the page, but it still owes its element an
/// `error` event (BUG-804), so it may not be dropped here.
///
/// `doc` is used only to compute the CSP gate (GAP-CSPENF срез 6) — the same
/// "recompute the policy at every enforcement point" pattern already used by
/// `subresources.rs::fetch_and_decode_images`/`scripts.rs::run_scripts_with_dom`
/// (see `bugs/BUG-811-FIXED.md` срез 5's rationale). A `script-src`/
/// `default-src` mismatch is checked against the resolved URL before either
/// branch below touches the filesystem or the network. `upgrade-insecure-
/// requests` (срез 45) rewrites an `http:` URL to `https:` before that gate
/// runs, mirroring срезы 43/44 for images.
pub(crate) fn resolve_script_sources(
    items: &[ScriptSource],
    base: &ResourceBase,
    sink: &Arc<dyn EventSink>,
    cookie_jar: Option<DocCookieJar>,
    doc: &Document,
) -> Vec<ResolvedScript> {
    let env = ScriptFetchEnv::of(doc, base);
    // Внешние `<script src>` грузятся параллельно (сеть — главный тормоз), но
    // результат собирается строго в исходном порядке: классические скрипты
    // обязаны выполняться в порядке документа (HTML LS §8.1.3.1). Inline-тела
    // проходят насквозь без сети.
    let fetched = parallel_map(items, |_, item| {
        let meta = ScriptElementMeta::of(doc, item.node());
        resolve_one_script(item, &meta, base, sink, &cookie_jar, &env)
    });
    fetched.into_iter().flatten().collect()
}

/// Один источник скрипта: inline проходит насквозь, внешний проверяется `script-src` и
/// скачивается (или читается с диска). Вся политика — в [`resolve_script_sources`].
pub(crate) fn resolve_one_script(
    item: &ScriptSource,
    meta: &ScriptElementMeta,
    base: &ResourceBase,
    sink: &Arc<dyn EventSink>,
    cookie_jar: &Option<DocCookieJar>,
    env: &ScriptFetchEnv,
) -> Option<ResolvedScript> {
    let ScriptFetchEnv { csp_gate, self_origin, referrer_policy } = env;
    match item {
        ScriptSource::Inline(nid, body) => Some(ResolvedScript {
            node: *nid,
            source: body.clone(),
            url: None,
            external_ok: None,
            csp_blocked: Vec::new(),
        }),
        ScriptSource::External(nid, src) => {
            // GAP-REFERRER срез 6: `referrerpolicy` on this `<script>` element
            // overrides the document policy for its own fetch only — the
            // attribute comes from the `ScriptElementMeta` snapshot.
            let referrer_policy = meta.referrer_policy.unwrap_or(*referrer_policy);
            let resolved_url = base.resolve_str(src);
            // GAP-CSPENF срез 45: `upgrade-insecure-requests` переписывает
            // схему ДО гейта `script-src` (тот же порядок Fetch §4.1, что
            // срезы 43/44 уже дали картинкам top-level документа и
            // `<iframe>`) — гейт и фактический fetch обязаны видеть уже
            // `https://`. `upgraded` — `None`, когда переписывать нечего;
            // тогда всё идёт ровно как раньше, по сырому `resolved_url`.
            let upgraded = csp_gate
                .as_ref()
                .and_then(|(policy, _)| crate::csp_enforce::upgrade_insecure_url(policy, &resolved_url));
            let gate_url = upgraded.as_deref().unwrap_or(&resolved_url);
            if let Some((policy, _)) = &csp_gate {
                // BUG-1124: `script-src` решает по метаданным элемента раньше,
                // чем по URL (CSP3 §6.7.1.1): совпавший nonce или хэши
                // `integrity` пропускают запрос, `'strict-dynamic'` отключает
                // host-источники. Все скрипты этого пути вставлены парсером.
                let request = lumen_network::csp::ScriptRequestMetadata {
                    nonce: meta.nonce.as_deref(),
                    integrity: meta.integrity.as_deref(),
                    parser_inserted: true,
                };
                let violated: Vec<String> = crate::csp_enforce::violating_script_element_policy(
                    policy, gate_url, self_origin.as_ref(), &request,
                ).into_iter().map(str::to_owned).collect();
                if !violated.is_empty() {
                    return Some(ResolvedScript::blocked_by_csp(*nid, gate_url.to_owned(), violated));
                }
            }
            match base.resolve(src) {
            ResolvedResource::File(path) => match std::fs::read_to_string(&path) {
                Ok(content) => {
                    eprintln!("Загружен скрипт: {}", path.display());
                    Some(ResolvedScript {
                        node: *nid,
                        source: content,
                        url: None,
                        external_ok: Some(true),
                        csp_blocked: Vec::new(),
                    })
                }
                Err(e) => {
                    eprintln!("Пропуск скрипта {}: {e}", path.display());
                    Some(ResolvedScript::failed(*nid))
                }
            },
            ResolvedResource::Url(raw_url) => {
                use lumen_core::url::Url;
                use lumen_network::RequestDestination;
                // Апгрейженный адрес идёт в фактический запрос; сырой
                // остаётся вычисленным выше только для незаписанного случая
                // (`upgraded` — `None`, `gate_url == &raw_url`).
                let url = upgraded.unwrap_or(raw_url);
                let sub_url = match Url::parse(&url) {
                    Ok(u) => u,
                    Err(e) => {
                        eprintln!("Пропуск скрипта {url}: {e}");
                        return Some(ResolvedScript::failed(*nid));
                    }
                };
                // BUG-171: read through the prefetch cache so a script already
                // warmed by the streaming thread returns instantly instead of
                // blocking the UI thread on the socket. On a miss this fetches the
                // exact same bytes via the same client (script order preserved).
                // PERF-1: one span per external script fetch.
                let mut fetch_span = lumen_core::trace::span(format!("script {url}"), "net");
                let resource = crate::prefetch::PREFETCH_CACHE.fetch_current(&url, || {
                    let client = base.http_client_for_subresource_with_policy(
                        sink.clone(), cookie_jar.clone(), referrer_policy,
                    );
                    client
                        .fetch_subresource_with_links(&sub_url, RequestDestination::Script)
                        .map(|(body, _content_type, links)| {
                            // BUG-906: `Link:` header of the script response.
                            crate::page_source::emit_link_hints(&links, &sub_url, sink, cookie_jar.clone(), &[]);
                            crate::prefetch::CachedResource { body, content_type: None }
                        })
                        .map_err(|e| e.to_string())
                });
                match resource {
                    Ok(resource) => {
                        eprintln!("Загружен скрипт: {url}");
                        fetch_span.set_bytes(resource.body.len());
                        Some(ResolvedScript {
                            node: *nid,
                            source: String::from_utf8_lossy(&resource.body[..]).into_owned(),
                            // Абсолютный адрес самого скрипта — база
                            // относительных импортов внутри модуля.
                            url: Some(url.clone()),
                            external_ok: Some(true),
                            csp_blocked: Vec::new(),
                        })
                    }
                    Err(e) => {
                        eprintln!("Пропуск скрипта {url}: {e}");
                        Some(ResolvedScript::failed(*nid))
                    }
                }
            }
            }
        }
    }
}

/// Collect `<script>` elements from the DOM, separating classic from module scripts.
///
/// `scripts` receives classic `<script>` bodies (no `type` attribute, or `type=text/javascript`).
/// `module_scripts` receives `<script type=module>` bodies (HTML LS §8.1.3.1).
/// Both skip `<script src="...">` (external-only) and empty inline bodies.
pub(crate) fn collect_inline_scripts(
    doc: &Document,
    id: NodeId,
    scripts: &mut Vec<String>,
    module_scripts: &mut Vec<String>,
) {
    let node = doc.get(id);
    if let NodeData::Element { name, .. } = &node.data
        && name.local == "script"
    {
        // Тот же пропуск закрытых-не-по-спецификации foreign-скриптов, что
        // и в `collect_scripts_ordered` (GAP-XMLDOC срез 13, BUG-685).
        if !doc.is_script_executable(id) {
            return;
        }
        let script_type = node.get_attr("type").map(|t| t.trim());
        let is_module = script_type.is_some_and(|t| t.eq_ignore_ascii_case("module"));
        let is_importmap = script_type.is_some_and(|t| t.eq_ignore_ascii_case("importmap"));
        // Тот же пропуск `nomodule`, что и в `collect_scripts_ordered`.
        if !is_module && !is_importmap && node.get_attr("nomodule").is_some() {
            return;
        }

        let mut text = String::new();
        for &child in &node.children {
            if let NodeData::Text(s) = &doc.get(child).data {
                text.push_str(s);
            }
        }
        if !text.trim().is_empty() {
            if is_importmap {
                // Import maps are handled separately by the caller
                // For now, skip them here; caller will collect them separately
            } else if is_module {
                module_scripts.push(text);
            } else {
                scripts.push(text);
            }
        }
        return;
    }
    for &child in &node.children {
        collect_inline_scripts(doc, child, scripts, module_scripts);
    }
}

/// Collect the first `<script type="importmap">` import map from the document.
///
/// Returns the parsed ImportMap if found, or None if not present or invalid JSON.
#[cfg(feature = "v8")]
pub(crate) fn collect_import_map(doc: &Document) -> Option<lumen_js::esm::ImportMap> {
    collect_import_map_impl(doc, doc.root())
}

#[cfg(feature = "v8")]
fn collect_import_map_impl(
    doc: &Document,
    id: NodeId,
) -> Option<lumen_js::esm::ImportMap> {
    let node = doc.get(id);
    if let NodeData::Element { name, .. } = &node.data
        && name.local == "script"
    {
        let script_type = node.get_attr("type").map(|t| t.trim());
        let is_importmap = script_type.is_some_and(|t| t.eq_ignore_ascii_case("importmap"));

        if is_importmap {
            let mut text = String::new();
            for &child in &node.children {
                if let NodeData::Text(s) = &doc.get(child).data {
                    text.push_str(s);
                }
            }
            if let Some(map) = lumen_js::esm::ImportMap::parse(&text) {
                return Some(map);
            }
        }
    }
    for &child in &node.children {
        if let Some(map) = collect_import_map_impl(doc, child) {
            return Some(map);
        }
    }
    None
}

/// Execute one parser-inserted classic script (HTML LS §4.12.1 «execute the
/// script block»): CSP gate, `document.currentScript` bracket, the body, then
/// the element's `load`/`error`. Shared by the parser-blocking list and the
/// deferred one (BUG-1120) in [`run_scripts_with_dom`].
#[cfg(feature = "v8")]
fn run_parser_classic_script(
    rt: &lumen_js::v8_runtime::V8JsRuntime,
    doc_arc: &Arc<Mutex<Document>>,
    csp_policy: Option<&(Vec<lumen_network::csp::CspPolicy>, String)>,
    script: &ResolvedScript,
) {
    use lumen_core::ext::JsRuntime as _;
    // «Pending parsing-blocking script» из document.write: внешний скрипт,
    // записанный предыдущим скриптом, обязан исполниться до этого —
    // дожимаем dw-очереди синхронно (execution-timing/142).
    let _ = rt.eval("_lumen_dw_sync_drain();");
    // «already started» из «prepare the script element» (шаг 12): парсерные
    // скрипты идут мимо `_lumen_script_prepare`, поэтому флаг ставим здесь —
    // иначе children-changed/переinsertion запустил бы тело повторно, а
    // cloneNode не унаследовал бы «has run» (execution-timing/057-067).
    let _ = rt.eval(&format!("_lumen_script_started[{}] = 1;", script.node.raw()));
    // Лишний `</script>` из document.write мог «закрыть» этот script раньше
    // времени — его текст в DOM обрезан, а `source` собран до обрезки.
    // JS знает про такие случаи (`_lumen_script_truncated`) и отдаёт живой
    // текст; без пометки возвращает null и работает собранный source.
    let live_storage;
    let script = if script.external_ok.is_none() {
        let live = rt
            .eval(&format!("_lumen_script_live_text({});", script.node.index()))
            .ok()
            .and_then(|v| match v {
                lumen_core::ext::JsValue::String(s) => Some(s),
                _ => None,
            });
        match live {
            Some(text) => {
                live_storage = ResolvedScript {
                    node: script.node,
                    source: text,
                    url: None,
                    external_ok: None,
                    csp_blocked: Vec::new(),
                };
                &live_storage
            }
            None => script,
        }
    } else {
        script
    };
    let ResolvedScript { node: nid, source: src, external_ok, .. } = script;
    // BUG-804: внешний файл не пришёл — исполнять нечего, но
    // элемент обязан сообщить об отказе на своём месте в
    // порядке документа. GAP-CSPENF срез 6: если файл не
    // пришёл потому, что `script-src`/`default-src` запретил
    // сам fetch (`resolve_script_sources`), это ещё и
    // нарушение — `securitypolicyviolation` с резолвленным
    // `url` как `blockedURI`.
    if *external_ok == Some(false) {
        report_external_script_failure(rt, script);
        return;
    }
    // GAP-CSPENF срез 1: `script-src` против инлайна — только
    // инлайновые классические скрипты (`external_ok ==
    // None`); внешний `<script src>` покрыт срезом 6 выше,
    // до этого места (fetch не выполнялся вовсе).
    if external_ok.is_none()
        && let Some((policy, _)) = csp_policy
    {
        let nonce = {
            let doc = doc_arc.lock().unwrap_or_else(|e| e.into_inner());
            doc.get(*nid).get_attr("nonce").map(str::to_owned)
        };
        // Срез 56/58: `originalPolicy` — текст КАЖДОЙ
        // нарушенной политики (`violating_inline_policy`), не
        // объединённый `csp_policy.1`, и не только первая.
        let violated = crate::csp_enforce::violating_inline_policy(
            policy,
            &lumen_network::csp::CspDirective::ScriptSrcElem,
            nonce.as_deref(),
            src,
        );
        if !violated.is_empty() {
            for policy_text in &violated {
                crate::csp_enforce::fire_script_src_violation(rt, "inline", policy_text);
            }
            fire_parser_script_event(rt, *nid, *external_ok);
            return;
        }
    }
    execute_classic_script_body(rt, script);
}

/// Внешний `<script src>`, чей файл не пришёл: тела нет, но элемент обязан сообщить об
/// отказе (`error`, BUG-804), а если fetch запретил CSP — ещё и `securitypolicyviolation`
/// (GAP-CSPENF срез 6/58: одно событие на каждую нарушенную политику).
#[cfg(feature = "v8")]
pub(crate) fn report_external_script_failure(
    rt: &lumen_js::v8_runtime::V8JsRuntime,
    script: &ResolvedScript,
) {
    use lumen_core::ext::JsRuntime as _;
    let blocked_uri = script.url.as_deref().unwrap_or("");
    // «already started» ставится на prepare, до fetch — упавший внешний
    // скрипт тоже «has run» (execution-timing/067-класс).
    let _ = rt.eval(&format!("_lumen_script_started[{}] = 1;", script.node.raw()));
    for policy_text in &script.csp_blocked {
        crate::csp_enforce::fire_script_src_violation(rt, blocked_uri, policy_text);
    }
    fire_parser_script_event(rt, script.node, script.external_ok);
}

/// Исполнить тело классического скрипта в скобках `currentScript` и выстрелить `load`
/// внешнему. Общий хвост парсерного пути и `async`-скриптов (LOAD-3A).
#[cfg(feature = "v8")]
pub(crate) fn execute_classic_script_body(
    rt: &lumen_js::v8_runtime::V8JsRuntime,
    script: &ResolvedScript,
) {
    use lumen_core::ext::JsRuntime as _;
    let ResolvedScript { node: nid, source: src, external_ok, .. } = script;
    // BUG-486: `document.currentScript` must name the element
    // being executed for the whole body and nothing else, so the
    // push/pop pair brackets the eval — including the error paths
    // below, or one throwing script would leave a stale value
    // behind for every script after it.
    let _ = rt.eval(&format!("_lumen_push_current_script({});", nid.index()));
    // «already started» для путей, идущих мимо `run_parser_classic_script`
    // (async-классика через `run_async_classic_script`) — идемпотентно.
    let _ = rt.eval(&format!("_lumen_script_started[{}] = 1;", nid.raw()));
    // eval_and_report (not the plain trait eval()) — this is
    // the genuine top-level page-script execution boundary,
    // so an uncaught exception must also reach the page's own
    // window 'error'/onerror listeners (BUG-591), not just
    // this stderr line.
    //
    // LONGTASK-1: parser-blocking classic scripts run before any
    // `PersistentJs` handle exists (`run_scripts_with_dom` builds one only
    // after this loop), so they never go through `V8PersistentJs::eval_js`'s
    // measurement — timed here directly, same threshold/delivery helper.
    let started = std::time::Instant::now();
    let outcome = rt.eval_and_report(src);
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    crate::persistent_js::deliver_longtask_entry(rt, elapsed_ms);
    match outcome {
        Ok(_) => {}
        Err(lumen_core::JsError::NotImplemented) => {
            eprintln!(
                "script: engine=v8, выполнение пропущено ({} байт)",
                src.len()
            );
        }
        Err(e) => eprintln!("script error: {e}"),
    }
    let _ = rt.eval("_lumen_pop_current_script();");
    // §4.12.1 «execute the script block», последний шаг:
    // внешний классический скрипт стреляет `load` сразу после
    // тела. Инлайновый — ничего (`external_ok` = `None`).
    fire_parser_script_event(rt, *nid, *external_ok);
}

/// LOAD-3A: исполнить внешний классический `async`-скрипт, когда он скачался (после разбора
/// страницы, на её JS-хэндле). Отказ или запрет CSP отдают элементу `error`, остальное —
/// тот же путь, что у парсерных скриптов: `currentScript`, `window.onerror`, `load`.
#[cfg(feature = "v8")]
pub(crate) fn run_async_classic_script(
    rt: &lumen_js::v8_runtime::V8JsRuntime,
    script: &ResolvedScript,
) {
    if script.external_ok == Some(false) {
        report_external_script_failure(rt, script);
        return;
    }
    execute_classic_script_body(rt, script);
}

/// Выполнить inline `<script>` блоки с DOM-доступом (V8 + install_dom).
///
/// Принимает `doc` по значению, оборачивает в `Arc<Mutex<>>` на время выполнения
/// Выполняет inline `<script>` блоки через V8 (если feature включён),
/// возвращает `(Arc<Mutex<Document>>, Option<JsNavigateRequest>, Option<Arc<dyn PersistentJs>>)`.
///
/// Документ оборачивается в `Arc<Mutex>` чтобы JS-замыкания и layout-код
/// могли разделить доступ без лишних клонов. Persistent runtime возвращается
/// как `PersistentJs` для диспатча событий после загрузки страницы.
///
/// `page_url` пробрасывается в `window.location` (инициализация).
/// `fetch_provider` пробрасывается в `window.fetch()`.
/// `ws_provider` пробрасывается в `new WebSocket(url)`.
/// `sse_provider` пробрасывается в `new EventSource(url)`.
/// `ls_store` — localStorage partition для текущего origin (persists across reloads).
/// `ss_store` — sessionStorage partition вкладки для того же origin (BUG-836):
/// живёт, пока жива вкладка, и переживает смену документа.
/// `None` = no network (sandboxed context или отключён v8 feature).
/// `scripts` / `deferred_scripts` — уже разрешённые тела парсер-блокирующих
/// классических и отложенных (модули + внешние `defer`, BUG-1120) скриптов
/// в порядке документа, включая дозагруженные внешние `<script src>` (BUG-164);
/// собираются вызывающим через [`collect_scripts_ordered`] + [`resolve_script_sources`].
#[allow(clippy::needless_return)] // `return` inside #[cfg] block is needed for correct control flow
#[allow(unused_variables, clippy::type_complexity, clippy::too_many_arguments)]
pub(crate) fn run_scripts_with_dom(
    doc: Document,
    sandbox: lumen_core::SandboxFlags,
    page_url: &str,
    fetch_provider: Option<Arc<dyn lumen_core::ext::JsFetchProvider>>,
    ws_provider: Option<Arc<dyn lumen_core::ext::JsWebSocketProvider>>,
    sse_provider: Option<Arc<dyn lumen_core::ext::JsSseProvider>>,
    ls_store: Option<Arc<Mutex<lumen_core::WebStorage>>>,
    ss_store: Option<Arc<Mutex<lumen_core::WebStorage>>>,
    idb_backend: Option<Arc<dyn lumen_core::ext::IdbBackend>>,
    sw_backend: Option<Arc<dyn lumen_core::ext::SwBackend>>,
    sw_worker_store: Option<lumen_core::ext::SwWorkerStore>,
    // PH3-20: shared Cache API backend. Passed to `install_dom` so the page's
    // `caches` API and any activating SW execution thread read/write the same
    // store (the SW serves cache-first responses the page previously cached).
    cache_backend: Option<Arc<dyn lumen_core::ext::CacheBackend>>,
    // Срез 1 of P3-pushapi: shared Push API subscription backend, forwarded to `install_dom`.
    push_backend: Option<Arc<dyn lumen_core::ext::PushBackend>>,
    cookie_banner_dismiss: bool,
    deterministic: deterministic::DetConfig,
    cross_origin_isolated: bool,
    extra_scripts: &[String],
    scripts: Vec<ResolvedScript>,
    deferred_scripts: Vec<ResolvedScript>,
    // BUG-480 срез 8: создать рантайм даже при отсутствии парсерных скриптов
    // (фреймы: получатель кросс-фреймовых конвертов). Sandbox=SCRIPTS всё
    // равно побеждает — он запрещает исполнение целиком.
    always_runtime: bool,
    // BUG-443: geometry + computed style of the document as it stands right
    // now, pushed into the runtime before the first script line executes.
    // `None` = the caller has no layout to offer (frame/thaw paths), which is
    // the pre-BUG-443 behaviour: a parse-time read answers `""` / a zero rect.
    parse_time_layout: Option<JsLayoutSnapshot>,
    // CSSOM-1 срез 3: the per-`<style>`/`<link>` registry as it stands right
    // now, pushed into the runtime before the first script line executes —
    // same rationale as `parse_time_layout` above. Empty for the frame/thaw
    // callers, which do not build this registry (mirrors their empty
    // `stylesheet_nodes` in `bfcache.rs`/`docking.rs`/`hibernation.rs`).
    stylesheet_nodes: Vec<lumen_css_parser::StylesheetNodeEntry>,
    // CSSOM-7 (BUG-977): the cascade `parse_time_layout` above was collected
    // against, pushed into the runtime before the first script line executes
    // for the same reason — a same-tick `getComputedStyle`/scroll read a
    // parse-time script performs (CSSOM-4/BUG-493's flush, `style_flush.rs`)
    // otherwise has no `FlushHandles::stylesheet` to recompute against and
    // silently no-ops. `None` alongside `parse_time_layout: None` for the
    // frame/thaw callers.
    parse_time_stylesheet: Option<Arc<lumen_css_parser::Stylesheet>>,
    // BUG-1118: `None` for every caller except the top-level document's own
    // call in `page_pipeline::parse_and_layout` — see
    // `lumen_core::ext::ImageLoadHook`'s doc comment for scope.
    image_load_hook: Option<Arc<dyn lumen_core::ext::ImageLoadHook>>,
    // BUG-1119: the jar the document's `HttpClient` stores `Set-Cookie` in and
    // sends `Cookie` from — handed to `document.cookie` so script and network
    // see one store. `None` (headless dump/PDF, opaque-origin frames) keeps
    // `document.cookie` empty.
    cookie_jar: Option<DocCookieJar>,
    // COMPAT-PACK-IDENTITY: профиль записи `identity` этого документа —
    // `navigator.*`/`userAgentData` читают его вместо процессной идентичности,
    // согласованно с `HttpClient::with_identity` запросов документа. `None`
    // (нет записи) — процессная идентичность / BiDi-переопределение.
    identity_profile: Option<lumen_core::IdentityProfile>,
    // BUG-1198: связи фрейма с предками, регистрируемые до первой строки
    // его скрипта (`frame_ancestry.rs`). `None` у всех, кроме
    // `frames::spawn_frame`.
    ancestry: Option<&crate::frame_ancestry::FrameAncestry<'_>>,
    // LOAD-3A: очередь `<script async src>` этой страницы. Готовые тела
    // сливаются перед каждой отложенной (`defer`/module) итерацией — spec
    // «as soon as possible» позволяет async обогнать defer
    // (execution-timing/085). `None` у фреймов и детерминированных путей.
    async_feed: Option<Arc<crate::async_scripts::AsyncScriptFeed>>,
) -> (Arc<Mutex<Document>>, Option<JsNavigateRequest>, Option<Arc<dyn PersistentJs>>) {
    // GAP-NAVCTX срез 5 (BUG-797): taken unconditionally, before either early
    // return below — see `window_messaging::take_pending_opener`'s doc
    // comment for why an unclaimed pair must not survive past this call.
    let armed_opener = lumen_js::window_messaging::take_pending_opener();
    // GAP-NAVCTX срез 12 (BUG-883): same one-shot take, same reason — see
    // `window_messaging::take_pending_window_name`'s doc comment.
    let armed_window_name = lumen_js::window_messaging::take_pending_window_name();
    // `scripts` / `deferred_scripts` are already resolved by the caller in
    // document order, including fetched external `<script src>` bodies (BUG-164).
    // Import map must be captured before `doc` moves into the Arc and applied
    // to the runtime before any module evaluation (HTML LS §8.1.6.2).
    #[cfg(feature = "v8")]
    let import_map = collect_import_map(&doc);
    // BUG-827: порядок парсерных вставок надо снять до того, как `doc` уйдет в
    // Arc, — дальше исполнение скриптов уже начнет менять дерево.
    #[cfg(feature = "v8")]
    let mut parser_inserts = ParserInsertLog::build(&doc, &scripts);
    // BUG-1120: вид отложенного скрипта (модуль или классический `defer`)
    // определён при «prepare the script element», то есть по разметке, —
    // снимаем его до исполнения, чтобы скрипт, переписавший `type`, не
    // поменял, как исполняется уже поставленный в очередь элемент.
    #[cfg(feature = "v8")]
    let deferred_is_module: Vec<bool> = deferred_scripts
        .iter()
        .map(|s| {
            doc.get(s.node)
                .get_attr("type")
                .is_some_and(|t| t.trim().eq_ignore_ascii_case("module"))
        })
        .collect();

    // BUG-1156: read before `doc` moves into the Arc — `document.referrer` seed.
    #[cfg(feature = "v8")]
    let document_referrer = doc.document_referrer().map(str::to_owned);
    let doc_arc = Arc::new(Mutex::new(doc));

    if !always_runtime && scripts.is_empty() && deferred_scripts.is_empty() && extra_scripts.is_empty()
    {
        return (doc_arc, None, None);
    }
    if sandbox.contains(lumen_core::SandboxFlags::SCRIPTS) {
        eprintln!(
            "sandbox: заблокировано {} скрипт(ов) + {} отложенн(ых) (sandbox=scripts)",
            scripts.len(), deferred_scripts.len()
        );
        return (doc_arc, None, None);
    }

    // Ph3 V8 migration S4. Since S12b-23 the import map and `eval_module` are
    // wired here too; since S12b-G6 (BUG-548) `set_cookie_banner_dismiss` is
    // wired too.
    #[cfg(feature = "v8")]
    {
        use lumen_core::ext::JsRuntime as _;
        match lumen_js::v8_runtime::V8JsRuntime::new() {
            Ok(mut rt) => {
                rt.set_cookie_banner_dismiss(cookie_banner_dismiss);
                rt = rt.with_document_referrer(document_referrer);
                if deterministic.enabled {
                    rt.set_deterministic_mode(true, deterministic.rng_seed, deterministic.monotonic_clock);
                }
                if let Some(store) = sw_worker_store {
                    rt = rt.with_sw_worker_store(store);
                }
                // BUG-836: the tab owns sessionStorage, not the document.
                if let Some(store) = ss_store {
                    rt = rt.with_session_storage(store);
                }
                if let Some(hook) = image_load_hook {
                    rt = rt.with_image_load_hook(hook);
                }
                if let Some(cookies) = cookie_jar {
                    rt = rt.with_cookie_jar(Arc::new(
                        lumen_storage::CookieJarProvider::new(Arc::clone(&cookies.jar))
                            .with_partition(cookies.partition_site.clone()),
                    ));
                }
                // BUG-1208: `window.origin`/`self.origin` inherit the
                // parent's origin for a non-sandboxed `about:blank`/
                // `about:srcdoc` sub-document (HTML LS §7.4.1) — every other
                // caller (real-URL document, opaque-sandboxed frame, or the
                // top-level page, which has no `ancestry` at all) computes
                // its own origin from `page_url` alone.
                let origin_inherit_from = ancestry
                    .filter(|a| !a.opaque && page_url.starts_with("about:"))
                    .map(|a| a.parent_url);
                if let Some(profile) = identity_profile {
                    rt = rt.with_identity_profile(profile);
                }
                if let Err(e) = rt.install_dom(Arc::clone(&doc_arc), page_url, fetch_provider, ws_provider, sse_provider, ls_store, idb_backend, sw_backend, cache_backend, push_backend, None, cross_origin_isolated, origin_inherit_from) {
                    eprintln!("JS DOM init failed: {e}");
                }
                if let Some(ancestry) = ancestry {
                    ancestry.register(&doc_arc, &rt);
                }
                // BUG-OZON: top-level documents only (`ancestry` is `None`
                // for them — frames must not grow a 'navigation' entry).
                // Deliver the navigation timing entry and pin `_perf_origin_ms`
                // to the real navigation start before the first script line —
                // Chrome populates `performance.timing` at commit; ours used
                // to arrive only after `load`, so parse-time/anti-bot scripts
                // read zeros (the Ozon `/abt/result` fingerprint payload did).
                if ancestry.is_none() {
                    match crate::nav_timing::early_delivery_js(!deterministic.enabled) {
                        Some(js) => {
                            eprintln!("[nav-timing] early delivery eval starting");
                            match rt.eval(&js) {
                                Ok(_) => eprintln!("[nav-timing] early entry delivered"),
                                Err(e) => eprintln!("[nav-timing] early delivery eval failed: {e}"),
                            }
                        }
                        None => eprintln!("[nav-timing] early_delivery_js returned None"),
                    }
                }
                // CSSOM-1 срез 3: seed document.styleSheets/element.sheet
                // before the first script line runs (BUG-443 spec order —
                // see the parse_time_layout push below for the rationale).
                rt.update_stylesheet_nodes(stylesheet_nodes);
                // Must precede module evaluation: bare specifiers resolve
                // through the map (HTML LS §8.1.6.2).
                if let Some(map) = import_map {
                    rt.set_import_map(map);
                }
                // BUG-443: publish the parse-time layout before the first
                // script line runs. Without it `getComputedStyle` answers `""`
                // and `getBoundingClientRect` a zero rect for every read made
                // during parsing — an inline `<script>` or a
                // `DOMContentLoaded` handler, i.e. where most page code
                // initializes. The tables are the same four
                // `apply_loaded_page` pushes after the load completes.
                if let Some(snap) = parse_time_layout {
                    rt.update_layout_rects(snap.rects);
                    rt.update_client_rects(snap.client_rects);
                    rt.update_sticky_geoms(snap.sticky_geoms);
                    rt.update_hit_test_tree(snap.tree);
                    rt.update_style_maps(snap.styles);
                    rt.update_pseudo_computed_styles(snap.pseudo_styles);
                    rt.update_custom_properties(snap.customs);
                    rt.update_viewport_size(snap.viewport.0, snap.viewport.1);
                }
                // CSSOM-7 (BUG-977): same rationale as the snapshot above —
                // without this, a fully synchronous parse-time script (no
                // relayout has run yet) that mutates style and reads scroll/
                // computed-style back in the same turn finds
                // `FlushHandles::stylesheet` still `None` and the flush a
                // permanent no-op.
                if let Some(sheet) = parse_time_stylesheet {
                    rt.update_stylesheet(sheet);
                }
                // BUG-839: hand over the subresource loads that already
                // finished, before the page's first script runs. The document's
                // stylesheets and scripts are fetched *during parsing*, i.e.
                // before this runtime exists, and WPT's
                // `performance-timeline/case-sensitivity.any.js` reads
                // `getEntriesByType('resource')` synchronously at the top of
                // that first script — the shell's once-per-event-loop-step
                // drain is far too late for it. That drain still covers the
                // tail (images, anything started later); this take is
                // unconditional because the suspend flag exists to keep those
                // very rows away from the *outgoing* document, and this caller
                // is the incoming one.
                if let Some(json) = crate::resource_timing::rows_to_json(
                    &crate::resource_timing::take_rows_unconditionally(),
                ) {
                    let _ = rt.eval(&format!(
                        "_lumen_deliver_resource_timings({})",
                        js_string_literal(&json)
                    ));
                }
                // GAP-CSPENF срез 1: политика документа из `<meta
                // http-equiv="Content-Security-Policy">`, собранная один раз
                // до исполнения — она не меняется тем, что скрипты уже
                // сделали (спека применяет ту политику, что видна к моменту
                // разбора; `<meta>`, вставленные скриптом после этой точки,
                // здесь не учитываются намеренно — тот же выбор, что и у
                // `parse_time_layout` выше).
                let csp_policy = {
                    let doc = doc_arc.lock().unwrap_or_else(|e| e.into_inner());
                    let root = doc.root();
                    crate::csp_enforce::document_csp_policy(&doc, root)
                };
                // TRUSTEDTYPES-1 срез 1: `require-trusted-types-for 'script'`
                // must be visible to the shim's `setTimeout`/`setInterval`
                // string-handler check before any page script schedules a
                // timer — same one-shot push as the layout/stylesheet state
                // above, and for the same reason (nothing here reacts to a
                // policy a script installs later).
                if let Some((policies, _)) = &csp_policy
                    && policies.iter().any(|p| p.require_trusted_types_for_script)
                {
                    let _ = rt.eval("_lumen_tt_set_require_script(true);");
                }
                // GAP-NAVCTX срез 5 (BUG-797): install `window.opener` before
                // the first script line runs — same one-shot-push shape as
                // the CSP/TrustedTypes push above, closing the gap where a
                // synchronous top-of-page `opener.postMessage()` used to see
                // the shim's inert default (the shell's post-`navigate_to`
                // `_lumen_install_opener` call, still in place, now only
                // matters for a popup with no scripts, which never reaches
                // this point).
                if let Some((own_tab_id, opener_tab_id)) = armed_opener {
                    let _ = rt.eval(&format!(
                        "_lumen_install_opener({own_tab_id}, {opener_tab_id});"
                    ));
                }
                // GAP-NAVCTX срез 12 (BUG-883): same one-shot-push shape,
                // same reason — a post-`navigate_to` follow-up `eval` (the
                // shell's fallback, still in place for a scriptless popup)
                // is too late here: it would race this very runtime's own
                // creation and lose, leaving `window.name` at the shim's
                // default instead of the name the tab was opened for.
                if let Some(name) = armed_window_name {
                    let name_js = serde_json::to_string(&name).unwrap_or_default();
                    let _ = rt.eval(&format!("window.name = {name_js};"));
                }
                // BUG-566: `<meta http-equiv="refresh">`'s shared declarative
                // refresh steps. Scheduled here, before the first script line
                // runs, so a synchronous top-of-page script that reads
                // `location.href`/mutates the DOM doesn't race the timer
                // being armed — same one-shot-push shape as the opener/name
                // pushes above. Implemented on top of the existing JS
                // `setTimeout` + `location.replace`/`.reload` rather than a
                // new shell-side timer: the engine pumps exactly one live
                // `js_ctx` per shell process (see `about_to_wait.rs`), so
                // there is no separate non-JS clock to hook into.
                let meta_refresh = {
                    let doc = doc_arc.lock().unwrap_or_else(|e| e.into_inner());
                    doc.meta_refresh().cloned()
                };
                if let Some(refresh) = meta_refresh {
                    let delay_ms = refresh.delay_seconds.saturating_mul(1000);
                    let action = match &refresh.url {
                        Some(url) => format!("location.replace({})", js_string_literal(url)),
                        None => "location.reload()".to_string(),
                    };
                    let _ = rt.eval(&format!("setTimeout(function() {{ {action}; }}, {delay_ms});"));
                }
                // HTML LS §4.12.1: parser-inserted — навсегда. Post-connection
                // steps (вставка/attr/children-changed → prepare) для таких
                // элементов — no-op ещё до «already started»: без метки JS
                // видел бы ждущий `defer`/`async` скрипт как «не started» и
                // запускал второй fetch по `src=`/`appendChild`
                // (execution-timing/057-067, /103, /114). На этой точке все
                // <script> в документе — парсерные (скриптов ещё не было),
                // поэтому метим обходом всего дерева, а не списком nid'ов.
                let _ = rt.eval("_lumen_script_mark_all_parser_inserted();");
                // execution-timing/026-класс: парсер «бежит вперёд» — к первому
                // скрипту DOM уже содержит весь документ. Прячем «будущее»
                // (всё за концом поддерева текущего скрипта) физическим
                // detach'ом и возвращаем по мере исполнения — DOM, который
                // видит скрипт, совпадает с тем, что видел бы настоящий
                // парсер. Метка выше обязана отработать ДО prime: её обход
                // дерева должен увидеть все <script>, включая скрытые.
                //
                // У под-документов фреймов видимость выключена: их DOM
                // доступен родителю через `contentDocument` ещё до конца
                // разбора (moving-between-documents/*-iframe-*), а чужой
                // MutationObserver по узлам соседнего документа Lumen не
                // доставляет — скрытый на момент «fox»-postMessage
                // `streaming-element` родитель не находит, и `proceed()`
                // ждёт вечно. Парсер у фрейма тоже целиком буферизован
                // (`fetch_subresource_document`), так что выигрыша у
                // сокрытия здесь нет — остаётся только риск.
                // Структурные мутации ParseVisibility идут мимо JS-примитивов —
                // записываем их родителей в `dom_touched`, иначе same-tick
                // flush не увидит изменений и отдаст устаревший layout
                // (scroll-target-group-013: `getBoundingClientRect` после
                // клика по ссылке читал карту прямоугольников до reveal).
                let dom_touch = rt.shell_touch_notifier();
                let mut parse_visibility = if scripts.is_empty() || ancestry.is_some() {
                    None
                } else {
                    let mut vis = ParseVisibility::build(&parser_inserts);
                    let seg0 = parser_inserts.segment_end(Some(scripts[0].node));
                    let mut d = doc_arc.lock().unwrap_or_else(|e| e.into_inner());
                    vis.prime(&mut d, seg0);
                    drop(d);
                    for n in vis.drain_touched() {
                        dom_touch(n);
                    }
                    Some(vis)
                };
                let parse_segs: Vec<usize> = scripts
                    .iter()
                    .map(|s| parser_inserts.segment_end(Some(s.node)))
                    .collect();
                // Parser-blocking classic scripts, in document order.
                let mut seen_truncated = std::collections::HashSet::new();
                for (script_idx, script) in scripts.iter().enumerate() {
                    // execution-timing/026-класс: сначала возвращаем в дерево
                    // всё, что парсер вставил бы к концу этого скрипта, —
                    // и только потом отдаём MO-записи и исполняем тело:
                    // `_lumen_mo_parser_inserted` работает с уже видимыми
                    // узлами.
                    if let Some(vis) = &mut parse_visibility {
                        let mut d = doc_arc.lock().unwrap_or_else(|e| e.into_inner());
                        vis.sync(&mut d, parse_segs[script_idx]);
                        drop(d);
                        for n in vis.drain_touched() {
                            dom_touch(n);
                        }
                    }
                    // BUG-827: к этому моменту настоящий парсер уже вставил всё,
                    // что стоит в документе выше этого скрипта, и сам его
                    // элемент — наблюдатель, поставленный предыдущим скриптом,
                    // обязан увидеть эти вставки записями.
                    flush_parser_inserts(&mut parser_inserts, Some(script.node), &rt);
                    run_parser_classic_script(&rt, &doc_arc, csp_policy.as_ref(), script);
                    // execution-timing/143-класс: document.write внутри
                    // скрипта мог «закрыть» внешний script лишним `</script>` —
                    // скрытый «хвост» должен прикрепиться к пост-эвикшн
                    // родителю, а не вернуться внутрь закрытого script'а.
                    if let Some(vis) = &mut parse_visibility {
                        sync_truncated_visibility(vis, &doc_arc, &rt, &mut seen_truncated);
                    }
                }
                // «The end» of parsing: отложенные (defer/module) и async
                // исполняются только после того, как парсер вставил документ
                // целиком — возвращаем всё скрытое ДО слива хвоста журнала:
                // MO-записи за ещё скрытые узлы иначе приходят наблюдателям,
                // которые в этот момент не находят их в дереве, и никогда
                // не переспрашивают (moving-between-documents/*-iframe-*).
                if let Some(vis) = &mut parse_visibility {
                    let mut d = doc_arc.lock().unwrap_or_else(|e| e.into_inner());
                    vis.reveal_all(&mut d);
                    drop(d);
                    for n in vis.drain_touched() {
                        dom_touch(n);
                    }
                }
                // BUG-827: хвост документа парсер вставил ещё до того, как
                // отложенные скрипты начали исполняться, — отдаём его одним
                // отрезком здесь, пока наблюдатель последнего классического
                // скрипта ещё может его услышать.
                flush_parser_inserts(&mut parser_inserts, None, &rt);
                // HTML LS «the end»: readyState 'interactive' и readystatechange
                // обязаны прозвучать ДО deferred-списка (execution-timing/103 —
                // на readystatechange ещё только parser-blocking скрипты).
                if !deferred_scripts.is_empty() {
                    let _ = rt.eval("_lumen_deferred_scripts_begin();");
                }
                // «The end» of parsing (HTML LS §13.2.7, step 5): the list of
                // scripts that will execute when the document has finished
                // parsing, in document order — modules and external classic
                // `defer` scripts interleaved (BUG-1120), before
                // `DOMContentLoaded`, which the caller fires afterwards.
                // No `currentScript` bracket for a module: it is `null` inside
                // a module by spec.
                for (item, &is_module) in deferred_scripts.iter().zip(&deferred_is_module) {
                    // LOAD-3A + HTML LS §4.12.1 «as soon as possible»: готовый
                    // async-классический обгоняет отложенные — сливаем очередь
                    // фида перед каждой deferred-итерацией (execution-timing/
                    // 085). Остаток доедет через `drive_async_scripts`.
                    if let Some(feed) = &async_feed {
                        let ready = feed.take_ready();
                        if !ready.is_empty() {
                            let n = ready.len();
                            for s in &ready {
                                run_async_classic_script(&rt, s);
                            }
                            feed.mark_executed(n);
                        }
                    }
                    if !is_module {
                        run_parser_classic_script(&rt, &doc_arc, csp_policy.as_ref(), item);
                        continue;
                    }
                    // Тот же «already started», что у классических выше:
                    // модуль идёт мимо `_lumen_script_prepare` (execution-
                    // timing/057-067 — children-changed/cloneNode).
                    let _ = rt.eval(&format!("_lumen_script_started[{}] = 1;", item.node.raw()));
                    // BUG-804: внешний модуль, чей файл не пришёл, обязан
                    // выстрелить `error` ровно так же, как классический.
                    // GAP-CSPENF срез 6: та же CSP-разметка, что у
                    // классических скриптов выше.
                    if item.external_ok == Some(false) {
                        // Срез 58: одно событие на каждую нарушенную политику.
                        let blocked_uri = item.url.as_deref().unwrap_or("");
                        for policy_text in &item.csp_blocked {
                            crate::csp_enforce::fire_script_src_violation(&rt, blocked_uri, policy_text);
                        }
                        fire_parser_script_event(&rt, item.node, item.external_ok);
                        continue;
                    }
                    // GAP-CSPENF срез 1: та же проверка, что у классических
                    // скриптов, — инлайновый модуль исполняется JS-текстом
                    // ровно так же, как инлайновый классический.
                    if item.external_ok.is_none()
                        && let Some((policy, _)) = &csp_policy
                    {
                        let nonce = {
                            let doc = doc_arc.lock().unwrap_or_else(|e| e.into_inner());
                            doc.get(item.node).get_attr("nonce").map(str::to_owned)
                        };
                        let violated = crate::csp_enforce::violating_inline_policy(
                            policy,
                            &lumen_network::csp::CspDirective::ScriptSrcElem,
                            nonce.as_deref(),
                            &item.source,
                        );
                        if !violated.is_empty() {
                            for policy_text in &violated {
                                crate::csp_enforce::fire_script_src_violation(&rt, "inline", policy_text);
                            }
                            fire_parser_script_event(&rt, item.node, item.external_ok);
                            continue;
                        }
                    }
                    // Тот же «pending parsing-blocking script» из
                    // document.write, что и у классических выше.
                    let _ = rt.eval("_lumen_dw_sync_drain();");
                    let src = &item.source;
                    // Внешний модуль исполняется под СВОИМ адресом: от него
                    // считаются его относительные импорты. У inline-модуля
                    // адреса нет — база остаётся адресом страницы.
                    // eval_module_at_and_report/eval_module_and_report (not the
                    // plain trait methods) — this is the top-level page-script
                    // boundary, so a runtime error in the module body must also
                    // reach window 'error'/onerror (BUG-591); a load/link
                    // failure stays unreported here (belongs to the script
                    // element's own 'error' event instead).
                    //
                    // LONGTASK-1: same gap as classic parser-blocking scripts
                    // (`run_parser_classic_script`) — this loop runs before
                    // `run_scripts_with_dom` builds its `PersistentJs` handle.
                    let started = std::time::Instant::now();
                    let outcome = match &item.url {
                        Some(url) => rt.eval_module_at_and_report(url, src),
                        None => rt.eval_module_and_report(src),
                    };
                    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
                    crate::persistent_js::deliver_longtask_entry(&rt, elapsed_ms);
                    match outcome {
                        Ok(()) => {}
                        Err(lumen_core::JsError::NotImplemented) => {
                            eprintln!(
                                "module: engine=v8, выполнение пропущено ({} байт)",
                                src.len()
                            );
                        }
                        Err(e) => eprintln!("module error: {e}"),
                    }
                    // BUG-804: внешний модуль стреляет `load` после вычисления
                    // — включая случай, когда тело бросило: исключение уходит в
                    // window `error` (BUG-591), а элемент всё равно сообщает об
                    // успешной загрузке. Остаток: провал СВЯЗЫВАНИЯ (не нашёлся
                    // импорт внутри) по спецификации должен дать `error`, но
                    // `ModuleFailure` до сюда не доходит — `JsResult` его
                    // схлопывает, и здесь тоже выйдет `load`.
                    fire_parser_script_event(&rt, item.node, item.external_ok);
                }
                // Extension content scripts run last (after all page scripts).
                for src in extra_scripts {
                    match rt.eval(src) {
                        Ok(_) => {}
                        Err(lumen_core::JsError::NotImplemented) => {
                            eprintln!(
                                "extension: engine=v8, выполнение пропущено ({} байт)",
                                src.len()
                            );
                        }
                        Err(e) => eprintln!("extension script error: {e}"),
                    }
                }
                let nav_req = rt.take_navigate_request().map(|r| match r {
                    lumen_js::NavigateRequest::Push(u)    => JsNavigateRequest::Push(u),
                    lumen_js::NavigateRequest::Replace(u) => JsNavigateRequest::Replace(u),
                    lumen_js::NavigateRequest::Reload     => JsNavigateRequest::Reload,
                    lumen_js::NavigateRequest::SubmitForm { form, submitter } =>
                        JsNavigateRequest::SubmitForm { form, submitter },
                    lumen_js::NavigateRequest::Link { url, target } =>
                        JsNavigateRequest::Link { url, target },
                });
                // Keep rt alive: return as PersistentJs so event handlers work after load.
                // BUG-979: `rt` is `Arc`-wrapped (not owned by value) so a peer
                // frame's registry can hold its own clone alongside the
                // `Arc<Mutex<Document>>` it already keeps — `register_iframe_document`/
                // `register_parent_document`/`register_top_document` hand that clone
                // out for `FramePeerBridge`.
                let ctx: Arc<dyn PersistentJs> = Arc::new(V8PersistentJs { rt: Arc::new(rt) });
                return (doc_arc, nav_req, Some(ctx));
            }
            Err(e) => {
                eprintln!("V8 init failed: {e}");
                return (doc_arc, None, None);
            }
        }
    }

    #[cfg(not(feature = "v8"))]
    {
        let _ = page_url;
        let _ = fetch_provider;
        let _ = ws_provider;
        let _ = sse_provider;
        use lumen_core::ext::JsRuntime as _;
        for (_, src) in &scripts {
            match lumen_core::NullJsRuntime.eval(src) {
                Ok(_) => {}
                Err(lumen_core::JsError::NotImplemented) => {
                    eprintln!(
                        "script: engine=null, выполнение пропущено ({} байт)",
                        src.len()
                    );
                }
                Err(e) => eprintln!("script error: {e}"),
            }
        }
        (doc_arc, None, None)
    }
}

/// Выполнить inline `<script>` блоки если sandbox позволяет, иначе заблокировать.
///
/// `SandboxFlags::SCRIPTS` установлен — скрипты запрещены; функция логирует
/// количество заблокированных и возвращает 0. Иначе каждый скрипт передаётся
/// в `runtime.eval()`; без feature `v8` это NullJsRuntime → `NotImplemented`.
/// Возвращает число скриптов, переданных в runtime.
#[cfg(test)]
pub(crate) fn run_scripts(
    doc: &Document,
    sandbox: lumen_core::SandboxFlags,
    runtime: &dyn lumen_core::JsRuntime,
) -> usize {
    let mut scripts: Vec<String> = Vec::new();
    let mut _module_scripts: Vec<String> = Vec::new();
    collect_inline_scripts(doc, doc.root(), &mut scripts, &mut _module_scripts);
    if scripts.is_empty() {
        return 0;
    }
    if sandbox.contains(lumen_core::SandboxFlags::SCRIPTS) {
        eprintln!(
            "sandbox: заблокировано {} скрипт(ов) (sandbox=scripts)",
            scripts.len()
        );
        return 0;
    }
    for src in &scripts {
        match runtime.eval(src) {
            Ok(_) => {}
            Err(lumen_core::JsError::NotImplemented) => {
                eprintln!(
                    "script: engine={}, выполнение пропущено ({} байт)",
                    runtime.engine_name(),
                    src.len()
                );
            }
            Err(e) => {
                eprintln!("script error: {e}");
            }
        }
    }
    scripts.len()
}
