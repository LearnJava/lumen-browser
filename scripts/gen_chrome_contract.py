#!/usr/bin/env python3
"""Генератор приложения к docs/how-it-works/chrome-contract.md — контракт хрома Lumen.

Собирает из кода полный список точек входа, доступных файлу дизайна
(assets/chrome/chrome.html), и записывает его между маркерами BEGIN/END
GENERATED в документе. Рукописную часть документа (правила) скрипт не трогает.

    python scripts/gen_chrome_contract.py           перегенерировать приложение
    python scripts/gen_chrome_contract.py --check   код 1, если приложение устарело
    python scripts/gen_chrome_contract.py --summary только сводку, ничего не писать

Откуда что берётся (производственный код, тестовые модули исключены):
  A атрибуты состояния  — <body> в chrome.html; set_attr/remove_attr/find_by_attr
                          в crates/chrome/src; селекторы [data-…] в <style>
  B действия            — data-action в chrome.html; обработчики — ChromeAction::…
                          в crates/shell и crates/chrome; параметры — атрибуты,
                          читаемые в теле ветки dispatch_chrome_action и в методах,
                          которые ветка вызывает в том же файле (эвристика)
  C атрибуты-параметры  — data-* в chrome.html; get_attr("data-…") в crates/shell
  D классы              — set_attr(…, "class", …), set_class_token, find_by_class,
                          has_class в crates/chrome/src
  E CSS-переменные      — литералы "--x:" в crates/chrome/src и в chrome-файлах
                          crates/shell/src; определения в <style>
  F идентификаторы      — id в chrome.html; ссылки — ids::CONST
  G модель              — pub struct / pub enum в crates/chrome/src
  H настройки           — data-set в chrome.html; BrowserSettingsSnapshot в lumen-storage
  I список гейта        — массивы &[&str] в crates/chrome/src/gate.rs

Файлы читаются и пишутся с newline="": концы строк не нормализуются.
"""

import argparse
import re
import sys
from collections import Counter, defaultdict
from html.parser import HTMLParser
from pathlib import Path

sys.stdout.reconfigure(encoding="utf-8")

ROOT = Path(__file__).resolve().parent.parent
HTML_REL = "assets/chrome/chrome.html"
DOC_REL = "docs/how-it-works/chrome-contract.md"
CHROME_SRC = "crates/chrome/src"
SHELL_SRC = "crates/shell/src"
SETTINGS_REL = "crates/storage/src/browser_settings.rs"
BEGIN = "<!-- BEGIN GENERATED: scripts/gen_chrome_contract.py -->"
END = "<!-- END GENERATED -->"
NOTES_REL = "docs/how-it-works/chrome-contract-notes.tsv"
NOTE_KINDS = ("action", "id", "attr", "set", "setting")
MAX_LIST = 12
# Файлы shell, работающие с DOM хрома: CLI-флаги "--…" сюда не попадают.
SHELL_CHROME_FILES = (
    "chrome_action.rs",
    "chrome_ui.rs",
    "chrome_float.rs",
    "chrome_preview.rs",
    "theme_tokens.rs",
    "window_mode.rs",
    "lumen/state.rs",
)


# ── чтение и обход Rust ─────────────────────────────────────────────────────

def read(rel):
    with open(ROOT / rel, encoding="utf-8", newline="") as f:
        return f.read().replace("\r\n", "\n")


_LINE_STARTS = {}


def line_of(text, pos):
    starts = _LINE_STARTS.get(text)
    if starts is None:
        starts = [0] + [m.end() for m in re.finditer("\n", text)]
        _LINE_STARTS[text] = starts
    lo, hi = 0, len(starts)
    while lo < hi:
        mid = (lo + hi) // 2
        if starts[mid] <= pos:
            lo = mid + 1
        else:
            hi = mid
    return lo


def short(rel):
    for pre in (SHELL_SRC + "/", CHROME_SRC + "/"):
        if rel.startswith(pre):
            return rel[len(pre):]
    return rel


def skip_string(text, i):
    """text[i] == '"' → позиция после закрывающей кавычки."""
    i += 1
    while i < len(text):
        c = text[i]
        if c == "\\":
            i += 2
            continue
        if c == '"':
            return i + 1
        i += 1
    return i


def skip_char(text, i):
    """text[i] == "'" литерала ('x', '\\n', '\\u{…}') → позиция после него, иначе None."""
    j = i + 1
    if j >= len(text):
        return None
    if text[j] == "\\":
        j += 1
        if text[j] == "u" and j + 1 < len(text) and text[j + 1] == "{":
            k = text.find("}", j)
            if k < 0:
                return None
            j = k
        else:
            j += 1
    else:
        j += 1
    return j + 1 if j < len(text) and text[j] == "'" else None


def skip_line_comment(text, i):
    j = text.find("\n", i)
    return len(text) if j < 0 else j


def brace_body(text, open_idx):
    """Текст между скобками; open_idx указывает на '{'."""
    depth = 0
    i = open_idx
    while i < len(text):
        c = text[i]
        if c == '"':
            i = skip_string(text, i)
            continue
        if c == "/" and text.startswith("//", i):
            i = skip_line_comment(text, i)
            continue
        if c == "{":
            depth += 1
        elif c == "}":
            depth -= 1
            if depth == 0:
                return text[open_idx + 1:i]
        i += 1
    return text[open_idx + 1:]


def match_paren(text, open_idx):
    """text[open_idx] == '(' → позиция закрывающей скобки."""
    depth = 0
    i = open_idx
    while i < len(text):
        c = text[i]
        if c == '"':
            i = skip_string(text, i)
            continue
        if c == "(":
            depth += 1
        elif c == ")":
            depth -= 1
            if depth == 0:
                return i
        i += 1
    return len(text) - 1


TEST_MOD = re.compile(r"#\[cfg\(test\)\]\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{")


def blank_test_mods(text):
    """Тестовые модули заменяет пробелами, сохраняя позиции (номера строк)."""
    out = list(text)
    for m in TEST_MOD.finditer(text):
        open_idx = m.end() - 1
        end = open_idx + 2 + len(brace_body(text, open_idx))
        for k in range(m.start(), min(end, len(text))):
            if out[k] != "\n":
                out[k] = " "
    return "".join(out)


def rust_files(sub):
    out = []
    for p in sorted((ROOT / sub).rglob("*.rs")):
        rel = p.relative_to(ROOT).as_posix()
        if "/tests/" in rel or p.name == "tests.rs" or p.name.endswith("_tests.rs"):
            continue
        out.append((rel, blank_test_mods(read(rel))))
    return out


def call_args(text, name):
    """Аргументы каждого вызова name(…): (позиция вызова, текст аргументов)."""
    pat = re.compile(r"(?<![\w:])" + re.escape(name) + r"\(")
    for m in pat.finditer(text):
        if text[max(0, m.start() - 3):m.start()] == "fn ":
            continue
        i = m.end()
        depth = 1
        n = len(text)
        while i < n:
            c = text[i]
            if c == '"':
                i = skip_string(text, i)
                continue
            if c == "'":
                j = skip_char(text, i)
                if j is not None:
                    i = j
                    continue
            if c == "/" and text.startswith("//", i):
                i = skip_line_comment(text, i)
                continue
            if c == "(":
                depth += 1
            elif c == ")":
                depth -= 1
                if depth == 0:
                    break
            i += 1
        yield m.start(), text[m.end():i]


def split_args(args):
    out = []
    buf = []
    depth = 0
    i = 0
    while i < len(args):
        c = args[i]
        if c == '"':
            j = skip_string(args, i)
            buf.append(args[i:j])
            i = j
            continue
        if c in "([{":
            depth += 1
        elif c in ")]}":
            depth -= 1
        elif c == "," and depth == 0:
            out.append("".join(buf))
            buf = []
            i += 1
            continue
        buf.append(c)
        i += 1
    if "".join(buf).strip():
        out.append("".join(buf))
    return out


def lit(arg):
    m = re.fullmatch(r'\s*"([^"]*)"\s*', arg)
    return m.group(1) if m else None


def lits(arg):
    return re.findall(r'"((?:[^"\\\n]|\\.)*)"', arg)


def fn_bodies(text):
    """Имя fn (в нижнем регистре, метода) → тело."""
    out = {}
    for m in re.finditer(r"\bfn\s+([a-z_0-9]+)\s*(?:<[^>]*>)?\s*\(", text):
        close = match_paren(text, m.end() - 1)
        ob = text.find("{", close)
        if ob < 0 or ";" in text[close:ob]:
            continue
        out[m.group(1)] = brace_body(text, ob)
    return out


# ── именование кодогенерации (повторяет crates/chrome/src/gate.rs) ──────────

def to_snake_case(s):
    out = []
    prev = False
    for c in s:
        if c in "-_":
            if out and out[-1] != "_":
                out.append("_")
            prev = False
            continue
        if c.isascii() and c.isupper():
            if prev:
                out.append("_")
            out.append(c.lower())
            prev = False
        else:
            out.append(c)
            prev = (c.isascii() and c.islower()) or c.isdigit()
    return "".join(out)


def to_pascal_case(s):
    return "".join(p[:1].upper() + p[1:] for p in re.split(r"[-_]", s) if p)


# ── chrome.html ─────────────────────────────────────────────────────────────

class Scan(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=False)
        self.ids = defaultdict(list)        # id → [(строка, тег)]
        self.actions = defaultdict(list)    # действие → [(строка, тег, параметры)]
        self.data_attrs = Counter()         # data-* → число элементов
        self.testids = Counter()            # значение data-testid → число элементов
        self.body = None                    # (строка, атрибуты)

    def seen(self, tag, attrs, line):
        d = {}
        for k, v in attrs:
            d.setdefault(k, v or "")
        if "id" in d:
            self.ids[d["id"]].append((line, tag))
        for k in d:
            if k.startswith("data-"):
                self.data_attrs[k] += 1
        if "data-testid" in d:
            self.testids[d["data-testid"]] += 1
        params = frozenset(k for k in d if k.startswith("data-") and k != "data-action")
        if "data-action" in d:
            self.actions[d["data-action"]].append((line, tag, params))
        if tag == "body" and self.body is None:
            self.body = (line, d)

    def handle_starttag(self, tag, attrs):
        self.seen(tag, attrs, self.getpos()[0])

    def handle_startendtag(self, tag, attrs):
        self.seen(tag, attrs, self.getpos()[0])


ATTR_SEL = re.compile(
    r"\[\s*(data-[A-Za-z0-9_-]+)\s*(?:([~|^$*]?=)\s*(\"[^\"]*\"|'[^']*'|[^\]\s]+)\s*)?\]"
)


def scan_css(html):
    css = "\n".join(m.group(1) for m in re.finditer(r"<style[^>]*>(.*?)</style>", html, re.S))
    css = re.sub(r"/\*.*?\*/", "", css, flags=re.S)
    sel = defaultdict(Counter)   # атрибут → значение → число селекторов
    for m in ATTR_SEL.finditer(css):
        op, raw = m.group(2), m.group(3)
        raw_val = (raw or "").strip("\"'")
        val = raw_val if op in (None, "", "=") else op + raw_val
        sel[m.group(1)][val or "есть"] += 1
    defined = Counter(re.findall(r"(--[a-z][a-z0-9-]*)\s*:", css))
    used = Counter(re.findall(r"var\(\s*(--[a-z][a-z0-9-]*)", css))
    return sel, defined, used


# ── Rust: модель и привязки (crates/chrome) ─────────────────────────────────

def scan_chrome(files):
    written = defaultdict(lambda: {"vals": Counter(), "sites": []})
    removed = defaultdict(list)
    toggle = defaultdict(list)
    cls_written = Counter()
    cls_site = {}
    look_attr = defaultdict(list)      # (атрибут, значение) → места
    look_attr_any = defaultdict(list)  # атрибут → места (collect_by_attr)
    look_cls = defaultdict(list)
    id_refs = defaultdict(list)        # ids::CONST → места
    made_actions = defaultdict(list)   # действие, созданное set_attr
    custom = defaultdict(list)         # --переменная → места
    for rel, text in files:
        s = short(rel)
        for start, args in call_args(text, "set_attr"):
            a = split_args(args)
            if len(a) < 4:
                continue
            name = lit(a[2])
            site = (s, line_of(text, start))
            if name is None:
                written["<выражение>"]["sites"].append(site)
                continue
            vals = [v for v in lits(a[3]) if 0 < len(v) <= 48]
            if name == "class":
                for v in vals:
                    for t in v.split():
                        cls_written[t] += 1
                        cls_site.setdefault(t, site)
                continue
            if name == "data-action":
                made_actions["|".join(vals) or "<выражение>"].append(site)
            written[name]["sites"].append(site)
            written[name]["vals"].update(v for v in vals if "{" not in v)
        for start, args in call_args(text, "remove_attr"):
            a = split_args(args)
            if len(a) >= 3 and lit(a[2]) is not None:
                removed[lit(a[2])].append((s, line_of(text, start)))
        for start, args in call_args(text, "set_class_token"):
            a = split_args(args)
            if len(a) >= 3 and lit(a[2]) is not None:
                toggle[lit(a[2])].append((s, line_of(text, start)))
        for start, args in call_args(text, "find_by_attr"):
            a = split_args(args)
            if len(a) >= 3 and lit(a[1]) is not None:
                look_attr[(lit(a[1]), lit(a[2]) or "<выражение>")].append((s, line_of(text, start)))
        for start, args in call_args(text, "collect_by_attr"):
            a = split_args(args)
            if len(a) >= 3 and lit(a[2]) is not None:
                look_attr_any[lit(a[2])].append((s, line_of(text, start)))
        for fname in ("find_by_class", "has_class"):
            for start, args in call_args(text, fname):
                a = split_args(args)
                if a and lit(a[-1]) is not None:
                    look_cls[lit(a[-1])].append((s, line_of(text, start), fname))
        for m in re.finditer(r"\bids::([A-Z][A-Z0-9_]*)\b", text):
            id_refs[m.group(1)].append((s, line_of(text, m.start())))
        for m in re.finditer(r'"((?:[^"\\\n]|\\.)*)"', text):
            for p in re.findall(r"(--[a-z][a-z0-9-]*)\s*:", m.group(1)):
                custom[p].append((s, line_of(text, m.start())))
        for m in re.finditer(r'\(\s*"(--[a-z][a-z0-9-]*)"\s*[,)]', text):
            custom[m.group(1)].append((s, line_of(text, m.start())))
    return dict(written=written, removed=removed, toggle=toggle, cls_written=cls_written,
                cls_site=cls_site, look_attr=look_attr, look_attr_any=look_attr_any,
                look_cls=look_cls, id_refs=id_refs, made_actions=made_actions, custom=custom)


def pub_items(text):
    """pub struct / pub enum → [(вид, имя, строка, [(элемент, тип, описание)])]."""
    out = []
    for m in re.finditer(r"^\s*pub(?:\([^)]*\))?\s+(struct|enum)\s+([A-Za-z0-9_]+)[^{;]*\{", text, re.M):
        body = brace_body(text, m.end() - 1)
        items = []
        doc = []
        for raw in body.split("\n"):
            s = raw.strip()
            if s.startswith("///"):
                doc.append(s[3:].strip())
                continue
            if s.startswith("#[") or not s:
                continue
            fm = re.match(r"pub(?:\([^)]*\))?\s+(?:r#)?([A-Za-z0-9_]+)\s*:\s*(.+?),?\s*$", s)
            em = re.match(r"([A-Z][A-Za-z0-9_]*)\s*[,(]?\s*(.*?)\s*,?\s*$", s)
            if m.group(1) == "struct" and fm:
                items.append((fm.group(1), fm.group(2), doc[0] if doc else ""))
            elif m.group(1) == "enum" and em:
                items.append((em.group(1), em.group(2), doc[0] if doc else ""))
            else:
                continue
            doc = []
        out.append((m.group(1), m.group(2), line_of(text, m.start()), items))
    return out


def dispatch_arms(text):
    """Ветка → множество имён атрибутов, которые она читает (тело + методы того же файла)."""
    m = re.search(r"\bfn\s+dispatch_chrome_action\b", text)
    if not m:
        return {}
    open_idx = text.find("{", match_paren(text, text.find("(", m.end())))
    body = brace_body(text, open_idx)
    methods = fn_bodies(text)
    reads_of = lambda t: set(re.findall(r'get_attr\(\s*"([a-z0-9-]+)"\s*\)', t)) | set(
        re.findall(r'"(data-[a-z0-9-]+)"', t))
    starts = list(re.finditer(r"^[ \t]*ChromeAction::([A-Z][A-Za-z0-9]*)\b", body, re.M))
    arms = defaultdict(set)
    for i, a in enumerate(starts):
        seg = body[a.end():starts[i + 1].start() if i + 1 < len(starts) else len(body)]
        reads = reads_of(seg)
        for name in set(re.findall(r"\bself\.([a-z_0-9]+)\(", seg)):
            if name in methods:
                reads |= reads_of(methods[name])
        arms[a.group(1)].update(reads - {"data-action"})
    return arms


def scan_shell(files):
    refs = defaultdict(list)      # вариант → места
    get_attr = defaultdict(lambda: defaultdict(int))   # data-* → файл → число
    custom = defaultdict(list)
    arms = {}
    for rel, text in files:
        s = short(rel)
        for m in re.finditer(r"\bChromeAction::([A-Z][A-Za-z0-9]*)", text):
            refs[m.group(1)].append((s, line_of(text, m.start())))
        for m in re.finditer(r'get_attr\(\s*"(data-[a-z0-9-]+)"\s*\)', text):
            get_attr[m.group(1)][s] += 1
        if s == "chrome_action.rs":
            arms = dispatch_arms(text)
        if s in SHELL_CHROME_FILES:
            for m in re.finditer(r'"((?:[^"\\\n]|\\.)*)"', text):
                for p in re.findall(r"(--[a-z][a-z0-9-]*)\s*:", m.group(1)):
                    custom[p].append((s, line_of(text, m.start())))
    id_refs = defaultdict(list)   # ids::CONST → места в shell (производственный код)
    for rel, text in files:
        for m in re.finditer(r"\bids::([A-Z][A-Z0-9_]*)\b", text):
            id_refs[m.group(1)].append((short(rel), line_of(text, m.start())))
    return dict(refs=refs, get_attr=get_attr, custom=custom, arms=arms, id_refs=id_refs)


def scan_gate(files):
    out = []
    for rel, text in files:
        if not rel.endswith("/gate.rs"):
            continue
        for m in re.finditer(r"(?:const|static)\s+([A-Z_0-9]+)\s*:\s*&\[&str\]\s*=\s*&\[(.*?)\];", text, re.S):
            if not m.group(1).startswith("RUST_"):  # зарезервированные слова — не про CSS
                out.append((m.group(1), line_of(text, m.start()), re.findall(r'"([^"]+)"', m.group(2))))
    return out


# ── заметки «для чего» и что Rust пишет в узел ─────────────────────────────

FIND_CALL = re.compile(r"\bfind_by_id\(")
IF_LET = re.compile(r"(?:if\s+)?let\s+Some\(\s*(\w+)\s*\)\s*=\s*[\w:.]+$")
MAP_CLOSURE = re.compile(r"\s*\.\s*map\(\s*\|(\w+)\|\s*")
ENCLOSING_CALL = re.compile(r"([a-z_][a-z0-9_]*)\(\s*[^()]*$")
TUPLE_LET = re.compile(r"(?:if\s+)?let\s+(\([^;{}]*?\))\s*=\s*$", re.S)
LET_ARRAY = re.compile(r"\blet\s+(?:mut\s+)?\w+(?::[^=;]+)?\s*=\s*\[")


def read_notes():
    """Заметки к приложению: kind → {имя: текст}; и порог из строки «# без описания допускается: N».

    Файл рукописный (docs/how-it-works/chrome-contract.md, раздел 5): kind<TAB>имя<TAB>текст, kind из
    NOTE_KINDS. Порог — сколько возможностей ещё может остаться без описания, чтобы --check
    прошёл: его опускают по мере заполнения и не поднимают."""
    notes = {k: {} for k in NOTE_KINDS}
    allowed = 0
    if not (ROOT / NOTES_REL).exists():
        return notes, allowed
    for n, raw in enumerate(read(NOTES_REL).split("\n"), 1):
        line = raw.rstrip("\r")
        if not line.strip():
            continue
        m = re.match(r"#\s*без описания допускается:\s*(\d+)", line, re.I)
        if m:
            allowed = int(m.group(1))
            continue
        if line.startswith("#"):
            continue
        parts = [p.strip() for p in line.split("\t")]
        if len(parts) != 3 or parts[0] not in notes or not parts[1] or not parts[2]:
            sys.exit(f"{NOTES_REL}:{n}: ожидалось «kind<TAB>имя<TAB>текст», kind из {NOTE_KINDS}")
        notes[parts[0]][parts[1]] = parts[2]
    return notes, allowed


def fn_end(text, pos):
    """Конец объемлющей функции верхнего уровня: закрывающая скобка в начале строки."""
    k = text.find("\n}\n", pos)
    return len(text) if k < 0 else k + 3


def chain_block(text, k):
    """Позиция '{' тела после условия (или начала «else»), либо -1.

    Пропускает хвост цепочки условий: `if a && let Some(v) = … && b { … }`."""
    n = len(text)
    for _ in range(200):
        while k < n and text[k] in " \t\r\n":
            k += 1
        if not text.startswith("&&", k):
            return k
        k += 2
        depth = 0
        while k < n:
            c = text[k]
            if c == '"':
                k = skip_string(text, k)
                continue
            if c in "([":
                depth += 1
            elif c in ")]":
                depth -= 1
            elif c == "{" and depth == 0:
                break
            elif c == ";" and depth == 0:
                return -1
            k += 1
    return -1


def scan_id_writes(files):
    """ids::CONST → что привязка делает с узлом: атрибуты, классы, текст, вспомогательные функции.

    Эвристика по тексту. Обращение doc.find_by_id(…) распознаётся с адресом напрямую (ids::A),
    с переменной цикла по списку пар `for (id, …) in [(ids::A, …)]` (список может быть объявлен
    и раньше цикла) и в паре `if let (Some(v), Some(x)) = (doc.find_by_id(…), …)`. Область
    записи — тело после условия, включая хвост цепочки `&& …`, тело `else` у `let … else {…}`
    и замыкание `.map(|v| …)`. Внутри ищутся вызовы вида f(doc, v, …): set_attr/remove_attr и
    set_class_token дают имена атрибутов и классов, set_text — запись текста, прочие — имена
    функций. Запись в переменные, взятые из детей узла (`doc.get(v).children`), помечается как
    запись детям. Узел, переданный аргументом в другую функцию, даёт имя этой функции.
    """
    out = defaultdict(lambda: {"attrs": set(), "classes": set(), "text": False, "kattrs": set(),
                               "kclasses": set(), "ktext": False, "helpers": [], "site": None})

    def collect(w, scope, var):
        # переменная → пишет ли она в детей узла: children, взятые в let, и переменные их цикла
        nodes = {var: False}
        for km in re.finditer(r"\blet\s+(?:mut\s+)?(\w+)(?::[^=;]+)?\s*=\s*doc\.get\(\s*"
                              + re.escape(var) + r"\s*\)\.children", scope):
            nodes[km.group(1)] = True
            for lm in re.finditer(r"\bfor\s*(\([^)]*\)|&?\s*\w+)\s+in\s+" + re.escape(km.group(1)) + r"\b", scope):
                nodes.update((v, True) for v in re.findall(r"&?(?:mut\s+)?([a-z_]\w*)", lm.group(1)))
        for cm in re.finditer(r"(?<![\w:.])([a-z_][a-z0-9_]*)\(", scope):
            a = split_args(scope[cm.end():match_paren(scope, cm.end() - 1)])
            if len(a) < 2 or a[0].strip() != "doc" or a[1].strip() not in nodes:
                continue
            kid = nodes[a[1].strip()]
            name, key = cm.group(1), (lit(a[2]) if len(a) >= 3 else None)
            if name in ("set_attr", "remove_attr") and key is not None:
                w["kattrs" if kid else "attrs"].add(key)
            elif name == "set_class_token" and key is not None:
                w["kclasses" if kid else "classes"].add(key)
            elif name == "set_text":
                w["ktext" if kid else "text"] = True
            elif not kid and name not in w["helpers"]:
                w["helpers"].append(name)

    def body_after(text, k):
        """Тело за позицией k от chain_block: блок либо хвост `else {…}` до конца функции."""
        if 0 <= k < len(text) and text[k] == "{":
            return brace_body(text, k)
        if 0 <= k < len(text) and text.startswith("else", k):
            eb = text.find("{", k)
            return text[eb + 1 + len(brace_body(text, eb)):fn_end(text, eb)]
        return None

    for rel, text in files:
        for m in FIND_CALL.finditer(text):
            close = match_paren(text, m.end() - 1)
            arg = text[m.end():close].strip()
            back = text[max(0, m.start() - 6000):m.start()]
            am = re.fullmatch(r"(?:crate::)?ids::([A-Z][A-Z0-9_]*)", arg)
            if am:
                consts = [am.group(1)]
            elif re.fullmatch(r"\w+", arg):
                loops = list(re.finditer(r"\bfor\s*(?:\(\s*[^)]*\b" + re.escape(arg) + r"\b[^)]*\)|\b"
                                         + re.escape(arg) + r"\b)\s*(?:in|of)\s", back))
                if not loops:
                    continue
                head = loops[-1]
                consts = re.findall(r"ids::([A-Z][A-Z0-9_]*)", back[head.end():])
                if not consts:
                    pre = back[:head.start()]
                    decl = list(LET_ARRAY.finditer(pre))
                    if not decl or head.start() - decl[-1].end() > 3000:
                        continue
                    consts = re.findall(r"ids::([A-Z][A-Z0-9_]*)", pre[decl[-1].end():])
            else:
                continue
            if not consts:
                continue
            site = (short(rel), line_of(text, m.start()))
            ws = [out[c] for c in consts]
            for w in ws:
                w["site"] = w["site"] or site
            im = IF_LET.search(back[-80:])
            mm = MAP_CLOSURE.match(text, close + 1)
            # пара `if let (Some(v), Some(x)) = (doc.find_by_id(…), …)`: скобка пары стоит перед «doc.»
            rc = re.search(r"[\w:.]+\.$", back)
            before = len(back) - len(rc.group(0)) if rc else len(back)
            tm = None
            if rc and not im and not mm and re.search(r"=\s*\(\s*$", back[max(0, before - 40):before]):
                p_open = m.start() - len(back) + before - 1
                tm = TUPLE_LET.search(text[max(0, p_open - 400):p_open])
                # какой по счёту элемент пары — до «doc.» внутри скобки
                idx = len([x for x in split_args(text[p_open + 1:m.start() - len(back) + before]) if x.strip()])
            found = None
            if im:
                k = chain_block(text, close + 1)
                scope = body_after(text, k)
                if scope is not None:
                    found = (im.group(1), scope)
            elif mm:
                k = mm.end() - 1
                if k < len(text) and text[k] == "{":
                    found = (mm.group(1), brace_body(text, k))
                else:
                    found = (mm.group(1), text[k:match_paren(text, text.rfind("(", close, k))])
            elif tm:
                elems = split_args(tm.group(1)[1:-1])
                vm = re.search(r"Some\(\s*(?:mut\s+)?(\w+)\s*\)", elems[idx]) if idx < len(elems) else None
                scope = body_after(text, chain_block(text, match_paren(text, p_open) + 1)) if vm else None
                if scope is not None:
                    found = (vm.group(1), scope)
            if found:
                for w in ws:
                    collect(w, found[1], found[0])
            else:
                cm = ENCLOSING_CALL.search(back[-200:])
                name = cm.group(1) if cm else None
                if name and name not in ("if", "match", "Some", "let", "return", "find_by_id"):
                    for w in ws:
                        if name not in w["helpers"]:
                            w["helpers"].append(name)
    return out


def writes_text(w):
    if not w:
        return "—"
    parts = []
    if w["text"]:
        parts.append("текст")
    if w["classes"]:
        parts.append("классы: " + code(w["classes"], 8))
    if w["attrs"]:
        parts.append("атрибуты: " + code(w["attrs"], 8))
    if w["helpers"]:
        parts.append("через " + code(w["helpers"], 4))
    kid = []
    if w.get("ktext"):
        kid.append("текст")
    if w.get("kclasses"):
        kid.append("классы: " + code(w["kclasses"], 8))
    if w.get("kattrs"):
        kid.append("атрибуты: " + code(w["kattrs"], 8))
    if kid:
        parts.append("детям — " + ", ".join(kid))
    return "; ".join(parts) or "—"


def attr_names(d):
    ch = d["chrome"]
    names = set(ch["written"]) | set(ch["removed"]) | set(d["sel"])
    names |= {k[0] for k in ch["look_attr"]} | set(ch["look_attr_any"])
    return names - {"class", "style", "id", "<выражение>"}


def note_stats(d, notes):
    """Что есть в коде, но без заметки, и какие заметки остались без носителя в коде.

    Описания требуют только id с привязкой (есть ссылка ids:: в Rust): узел без привязки
    дизайнер только стилизует, пользоваться из него нечем."""
    sets = sorted(set(re.findall(r'data-set="([^"]*)"', d["html"])))
    keys = [a for _, name, _, items in d["settings"] if name == "BrowserSettingsSnapshot" for (a, _, _) in items]
    have = {"action": sorted(d["scan"].actions), "id": sorted(d["scan"].ids),
            "attr": sorted(attr_names(d)), "set": sets, "setting": keys}
    bound = {i for i in have["id"] if d["chrome"]["id_refs"].get(to_snake_case(i).upper())}
    missing = {k: [n for n in have[k] if n not in notes[k]] for k in have}
    missing["id"] = [n for n in missing["id"] if n in bound]
    stale = {k: sorted(set(notes[k]) - set(have[k])) for k in have}
    return have, missing, stale


def collect():
    html = read(HTML_REL)
    sc = Scan()
    sc.feed(html)
    sc.close()
    chrome = rust_files(CHROME_SRC)
    shell = rust_files(SHELL_SRC)
    sel, css_defined, css_used = scan_css(html)
    ch, sh = scan_chrome(chrome), scan_shell(shell)
    for const, places in sh["id_refs"].items():
        ch["id_refs"][const].extend(places)
    return dict(
        html=html,
        html_lines=html.count("\n") + 1,
        scan=sc,
        sel=sel,
        css_defined=css_defined,
        css_used=css_used,
        chrome=ch,
        id_writes=scan_id_writes(chrome),
        model=[(short(rel), item) for rel, text in chrome for item in pub_items(text)],
        shell=sh,
        gate=scan_gate(chrome),
        settings=pub_items(read(SETTINGS_REL)),
        settings_keys=sorted(set(re.findall(r"^\s*pub fn set_([a-z0-9_]+)\s*\(", read(SETTINGS_REL), re.M))),
        skins=re.findall(r"pub const SKINS:\s*&\[&str\]\s*=\s*&\[([^\]]*)\]", read(CHROME_SRC + "/model.rs")),
    )


# ── вывод ───────────────────────────────────────────────────────────────────

# Ссылка на баг в комментарии кода — на карточку или (карточек больше нет с DOCS-5, дорожка DOCS в
# docs/state/ROADMAP.md) на задачу GitHub. Путь карточки в комментарии верен относительно файла кода, а не
# документа, поэтому в таблицу попадает номер бага, а не ссылка.
BUG_LINK = re.compile(r"\[([^\]\n]*)\]\((?:https://github\.com/\S+/issues/\d+|(?:\.\./)*bugs/BUG-\d+-[A-Za-z]+\.md)\)")


def plain_bugs(s):
    def sub(m):
        if m.group(1):
            return m.group(1)
        return m.group(2)[:-3] if m.group(2).endswith(".md") else m.group(0)  # без текста адрес задачи оставляем

    return BUG_LINK.sub(sub, str(s))


def cell(s):
    return plain_bugs(s).replace("|", "\\|").replace("\n", " ")


def code(vals, cap=MAX_LIST):
    vals = sorted(set(vals))
    if not vals:
        return "—"
    shown = ", ".join(f"`{v}`" for v in vals[:cap])
    return shown + (f" (+{len(vals) - cap})" if len(vals) > cap else "")


def sites(lst, cap=4):
    """[(файл, строка)] → `ф:1:5; г:3` (не более cap файлов)."""
    by = defaultdict(list)
    for f, ln in sorted(set(lst)):
        by[f].append(ln)
    if not by:
        return "—"
    parts = [f"`{f}:{':'.join(map(str, lns[:4]))}{'…' if len(lns) > 4 else ''}`" for f, lns in list(by.items())[:cap]]
    return "; ".join(parts) + (f" (+{len(by) - cap})" if len(by) > cap else "")


def one(site):
    return f"`{site[0]}:{site[1]}`" if site else "—"


def first(lst):
    return min(set(lst)) if lst else None


def table(header, rows):
    out = ["| " + " | ".join(header) + " |", "|" + "---|" * len(header)]
    out += ["| " + " | ".join(cell(c) for c in r) + " |" for r in rows]
    return "\n".join(out) + "\n"


def cut(s, n=110):
    s = plain_bugs(s)  # до усечения: иначе ссылка режется на середине пути
    if len(s) <= n:
        return s
    return s[:n].rsplit(" ", 1)[0] + "…"


def render(d, notes):
    sc, ch, sh = d["scan"], d["chrome"], d["shell"]
    written, removed, toggle = ch["written"], ch["removed"], ch["toggle"]
    actions = sc.actions
    rev = {to_pascal_case(a): a for a in actions}   # вариант → data-action
    arms = {rev.get(v, v): s for v, s in sh["arms"].items()}   # data-action → атрибуты
    refs = {rev.get(v, v): lst for v, lst in sh["refs"].items()}
    out = []

    # A. Атрибуты состояния
    names = set(written) | set(removed) | set(d["sel"]) | {k[0] for k in ch["look_attr"]} | set(ch["look_attr_any"])
    names -= {"class", "style", "id", "<выражение>"}
    body_attrs = sc.body[1] if sc.body else {}
    rows = []
    for a in sorted(names):
        vals = (set(written[a]["vals"]) | set(d["sel"].get(a, {}))) - {"есть"}
        how = []
        if a in body_attrs:
            how.append(f"на `<body>` при старте: `{body_attrs[a]}`" if body_attrs[a] else "на `<body>` при старте")
        if written[a]["sites"]:
            how.append("пишет " + one(first(written[a]["sites"])))
        if removed.get(a):
            how.append("удаляет " + one(first(removed[a])))
        look = [v for (n, v) in ch["look_attr"] if n == a]
        if look or ch["look_attr_any"].get(a):
            how.append("ищет узел" + (f" со значением {code(look, 6)}" if look else ""))
        n = sum(d["sel"].get(a, {}).values())
        rows.append([f"`{a}`", notes["attr"].get(a, "—"), code(vals), "; ".join(how) or "—", n or "—"])
    out.append("### A. Атрибуты состояния\n")
    out.append("Что Rust пишет в DOM и что читает CSS. «Для чего» — из файла заметок "
               "`docs/how-it-works/chrome-contract-notes.tsv`; полные списки значений — в коде по указанным местам.\n")
    out.append(table(["Атрибут", "Для чего", "Значения", "Rust", "Селекторов в CSS"], rows))

    # B. Действия
    rows = []
    for act in sorted(actions):
        places = sorted({line for line, _, _ in actions[act]})
        params = set().union(*(p for _, _, p in actions[act]))
        made = ch["made_actions"].get(act)
        snippet = f'`<… data-action="{act}"' + "".join(f" {p}" for p in sorted(params)[:4]) + ">`"
        rows.append([
            f"`{act}`",
            notes["action"].get(act, "—"),
            snippet,
            f"`ChromeAction::{to_pascal_case(act)}`",
            ", ".join(f"L{x}" for x in places[:3]) + (f" (+{len(places) - 3})" if len(places) > 3 else ""),
            code(params, 10),
            code(arms.get(act, []), 10),
            sites(refs[act]) if refs.get(act) else "**нет обработчика**",
            str(len(made)) if made else "—",
        ])
    out.append("### B. Действия (`data-action`)\n")
    out.append(
        "Клик по элементу с `data-action` уходит в `dispatch_chrome_action` "
        "(`crates/shell/src/chrome_action.rs`). «Параметры» — другие `data-*` на том же элементе "
        "в разметке; «Читает» — атрибуты, которые читает ветка обработчика и методы, которые она "
        "вызывает в том же файле (эвристика по тексту). «Создаёт Rust» — число мест, где `set_attr` "
        "ставит это действие на узел, построенный в рантайме. «Для чего» — из файла заметок "
        "`docs/how-it-works/chrome-contract-notes.tsv`; «Как из дизайна» — атрибуты, которые ставят на элемент "
        "управления (первые четыре параметра).\n"
    )
    out.append(table(["Действие", "Для чего", "Как из дизайна", "Вариант", "Строки в chrome.html",
                      "Параметры", "Читает", "Обработчики в Rust", "Создаёт Rust"], rows))

    # C. Атрибуты-параметры
    names = {k for k in sc.data_attrs if k != "data-action"} | set(sh["get_attr"])
    names |= {k for k in written if k.startswith("data-") and k != "data-action"}
    rows = []
    for a in sorted(names):
        by = sh["get_attr"].get(a, {})
        used_by = sorted(act for act, s in arms.items() if a in s)
        w = written.get(a)
        wsite = f"{len(w['sites'])} ({one(first(w['sites']))})" if w and w["sites"] else "—"
        rows.append([
            f"`{a}`",
            str(sc.data_attrs[a]) if sc.data_attrs[a] else "—",
            ", ".join(f"`{f}`×{n}" for f, n in sorted(by.items())[:4]) or "—",
            wsite,
            code(used_by, 10) if used_by else "—",
        ])
    out.append("### C. Атрибуты-параметры (`data-*`)\n")
    out.append(
        "Атрибуты, которыми разметка передаёт данные обработчику (например, `data-tab-id` у кнопки "
        "закрытия вкладки). «Действия» — ветки обработчика, читающие атрибут.\n"
    )
    out.append(table(["Атрибут", "Элементов в разметке", "Читает Rust", "Пишет Rust", "Действия"], rows))

    # D. Классы
    rows = []
    for c in sorted(set(ch["cls_written"]) | set(toggle) | set(ch["look_cls"])):
        how = []
        allsites = []
        if ch["cls_written"].get(c):
            how.append("пишет")
            allsites.append(ch["cls_site"][c])
        if toggle.get(c):
            how.append("переключает")
            allsites += toggle[c]
        if ch["look_cls"].get(c):
            how.append("ищет")
            allsites += [(f, ln) for f, ln, _ in ch["look_cls"][c]]
        rows.append([f"`{c}`", ", ".join(how), sites(allsites, 2)])
    out.append("### D. Классы, которые пишет или ищет Rust\n")
    out.append(
        "Разметку списков (вкладки, пространства, загрузки, история) Rust строит сам и сам ставит "
        "на неё классы; дизайн может их только стилизовать.\n"
    )
    out.append(table(["Класс", "Что делает Rust", "Где"], rows))

    # E. CSS-переменные
    custom = defaultdict(list)
    for src in (ch["custom"], sh["custom"]):
        for p, lst in src.items():
            custom[p].extend(lst)
    rows = [[f"`{p}`", sites(custom[p]), d["css_defined"].get(p, 0) or "**нет**", d["css_used"].get(p, 0)]
            for p in sorted(custom)]
    out.append("### E. CSS-переменные\n")
    out.append("Те, что Rust пишет через `style`; остальное — внутренние переменные разметки.\n")
    out.append(table(["Переменная", "Откуда пишет Rust", "Определена в CSS (раз)", "Использована в CSS (раз)"], rows))
    defined = sorted(d["css_defined"])
    chunks = [", ".join(f"`{p}`" for p in defined[i:i + 8]) for i in range(0, len(defined), 8)]
    out.append(f"Определены в `<style>` ({len(defined)}): " + ",\n".join(chunks) + ".\n")

    # F. Идентификаторы
    rows = []
    used = 0
    silent = []  # с ссылкой в Rust, но без распознанной записи
    for i in sorted(sc.ids):
        const = to_snake_case(i).upper()
        n = len(ch["id_refs"].get(const, []))
        used += n > 0
        line, tag = min(sc.ids[i])
        w = d["id_writes"].get(const)
        if n and not w:
            silent.append(i)
        rows.append([f"`{i}`", str(line), tag, f"`ids::{const}`", n or "—",
                     writes_text(w) if w else ("—" if n else "без привязки"), notes["id"].get(i, "—")])
    out.append("### F. Идентификаторы (`id`)\n")
    out.append(
        f"Всего {len(rows)}, из них с прямой ссылкой `ids::…` в производственном коде — {used}. "
        "`id` попадает в кодогенерацию, только если он есть в разметке. В рантайме привязки ищут "
        "узлы по `ids::…` через `find_by_id`; отсутствующий узел — пропущенная привязка, а не отказ "
        "хрома. Полный набор требует тест `resolves_every_id_on_the_real_asset` "
        "(`crates/chrome/src/lib.rs`): он проверяет `chrome.html`, другого документа не касается. "
        "«Rust пишет в узел» — эвристика по `crates/chrome/src`: ищет обращения "
        "`doc.find_by_id(ids::…)` и то, что делается с найденным узлом в теле условия, — имена "
        "атрибутов и классов, факт записи текста, запись детям (`doc.get(v).children`) и функции, "
        "которым узел передаётся. «—» при наличии ссылки — браузер находит узел или передаёт его "
        "дальше, сам в него не пишет; сейчас это "
        + ", ".join(f"`{s}`" for s in silent) + ". Из них `contentArea` и `contentAreaDeck` — место "
        "страницы: рамку узла изымает из дерева хрома `take_content_area` "
        "(`crates/shell/src/chrome_ui.rs:1738`); `deckKeys` остаётся в дереве хрома, когда место "
        "страницы изымается (`SALVAGED_POPOVER_IDS`, `crates/shell/src/chrome_ui.rs:1694`); "
        "`profileFrame` — плавающая рамка окна (`crates/shell/src/chrome_float.rs:260`). "
        "«Для чего» — из файла заметок `docs/how-it-works/chrome-contract-notes.tsv`.\n"
    )
    out.append(table(["`id`", "Строка в chrome.html", "Тег", "Константа", "Ссылок в Rust",
                      "Rust пишет в узел", "Для чего"], rows))

    # G. Модель
    out.append("### G. Модель (`crates/chrome/src`)\n")
    out.append("`bind_model` отражает эти структуры в DOM до каждой раскладки хрома.\n")
    for (rel, (kind, name, line, items)) in d["model"]:
        out.append(f"**`{name}`** ({kind}, `{rel}:{line}`)\n\n")
        if items:
            out.append(table(["Элемент", "Тип" if kind == "struct" else "Данные", "Описание"],
                             [[f"`{a}`", f"`{cut(b, 60)}`" if b else "—", cut(c)] for a, b, c in items]))

    # H. Настройки
    out.append("### H. Настройки\n")
    sets = sorted(set(re.findall(r'data-set="([^"]*)"', d["html"])))
    out.append("Разделы страницы настроек — контейнер с `data-set`. «Для чего» — из файла заметок.\n")
    out.append(table(["Раздел", "Для чего"], [[f"`{s}`", notes["set"].get(s, "—")] for s in sets]))
    out.append("Ключи с сеттером в `BrowserSettings` (`browser_settings.rs`): "
               + code(d["settings_keys"], 60) + ".\n")
    for kind, name, line, items in d["settings"]:
        if name in ("BrowserSettingsSnapshot", "BrowserSettings"):
            out.append(f"**`{name}`** (`{SETTINGS_REL}:{line}`)\n\n")
            snap = name == "BrowserSettingsSnapshot"
            out.append(table(["Ключ", "Тип", "Описание"] + (["Для чего"] if snap else []),
                             [[f"`{a}`", f"`{cut(b, 60)}`", cut(c)] + ([notes["setting"].get(a, "—")] if snap else [])
                              for a, b, c in items]))

    # I. Список гейта
    out.append("### I. Разрешения гейта CSS\n")
    out.append(
        "Сборка `cargo build -p lumen-chrome` падает на свойстве или селекторе, которых нет в "
        "`lumen-layout`; исключения перечислены вручную в `crates/chrome/src/gate.rs`.\n"
    )
    out.append(table(["Константа", "Строка", "Исключения"],
                     [[f"`{n}`", str(ln), code(items, 40)] for n, ln, items in d["gate"]]))
    return "\n".join(out)


def summary(d):
    sc, ch, sh = d["scan"], d["chrome"], d["shell"]
    declared = sorted(sc.actions)
    handled = set(sh["refs"])
    print(f"chrome.html: строк {d['html_lines']}, id {len(sc.ids)}, действий {len(declared)}, "
          f"селекторов [data-…] {sum(sum(c.values()) for c in d['sel'].values())}")
    skins = re.findall(r'"([^"]+)"', d["skins"][0]) if d["skins"] else "не найден"
    print(f"SKINS: {skins}")
    print(f"действия без обработчика: {[a for a in declared if to_pascal_case(a) not in handled]}")
    print(f"варианты в Rust без data-action в разметке: {sorted(handled - {to_pascal_case(a) for a in declared})}")
    print(f"веток в dispatch: {len(sh['arms'])}; действия без ветки: "
          f"{[a for a in declared if to_pascal_case(a) not in sh['arms']]}")
    print(f"set_attr: имён {len(ch['written']) - ('<выражение>' in ch['written'])}, "
          f"с именем-выражением {len(ch['written'].get('<выражение>', {}).get('sites', []))}; "
          f"действий создаёт Rust: {len(ch['made_actions'])}")
    print(f"id с прямой ссылкой ids::: "
          f"{sum(1 for i in sc.ids if ch['id_refs'].get(to_snake_case(i).upper()))} из {len(sc.ids)}; "
          f"констант ids:: без id в разметке: "
          f"{sorted(set(ch['id_refs']) - {to_snake_case(i).upper() for i in sc.ids})}")
    print(f"классы: пишет {len(ch['cls_written'])}, переключает {len(ch['toggle'])}, ищет {len(ch['look_cls'])}; "
          f"CSS-переменные от Rust: {sorted(set(ch['custom']) | set(sh['custom']))}; определено в CSS {len(d['css_defined'])}")
    print(f"модель: {len(d['model'])} типов, {sum(len(it[3]) for _, it in d['model'])} полей; "
          f"настройки: {[(it[1], len(it[3])) for it in d['settings']]}; "
          f"гейт: {[(n, len(items)) for n, _, items in d['gate']]}")


def sections(text):
    parts = re.split(r"^(?=### )", text, flags=re.M)
    return {p.split("\n", 1)[0]: p for p in parts if p.strip()}


def main():
    ap = argparse.ArgumentParser(description="генератор приложения к docs/how-it-works/chrome-contract.md")
    ap.add_argument("--check", action="store_true", help="код 1, если приложение устарело")
    ap.add_argument("--summary", action="store_true", help="только сводка, ничего не писать")
    args = ap.parse_args()
    d = collect()
    notes, allowed = read_notes()
    have, missing, stale = note_stats(d, notes)
    summary(d)
    total = sum(len(v) for v in missing.values())
    detail = ", ".join(f"{k} {len(missing[k])}" for k in NOTE_KINDS if missing[k])
    print(f"заметки ({NOTES_REL}): без описания {total}" + (f" ({detail})" if detail else "")
          + f"; допускается {allowed}; лишних в заметках {sum(len(v) for v in stale.values())}")
    for k, names in stale.items():
        if names:
            sys.exit(f"{NOTES_REL}: {k} без носителя в коде — {names[:12]}")
    if args.summary:
        return
    if not (ROOT / DOC_REL).exists():
        sys.exit(f"{DOC_REL} не найден")
    doc = read(DOC_REL)
    b, e = doc.find(BEGIN), doc.find(END)
    if b < 0 or e < 0 or e < b:
        sys.exit(f"маркеры BEGIN/END GENERATED не найдены в {DOC_REL}")
    new = "\n" + render(d, notes).rstrip("\n") + "\n\n"
    old = doc[b + len(BEGIN):e]
    if args.check:
        if total > allowed:
            sys.exit(f"без описания {total}, допускается {allowed}: добавь заметки в {NOTES_REL} "
                     f"({detail}); порог не поднимают")
        if old != new:
            so, sn = sections(old), sections(new)
            for h in sorted(set(so) | set(sn)):
                if so.get(h) != sn.get(h):
                    print("отличается:", h)
            sys.exit(f"приложение в {DOC_REL} устарело: запусти python scripts/gen_chrome_contract.py")
        print(f"OK: приложение в {DOC_REL} актуально; без описания {total} (допускается {allowed})")
        return
    with open(ROOT / DOC_REL, "w", encoding="utf-8", newline="") as f:
        f.write(doc[:b] + BEGIN + new + doc[e:])
    print(f"записано: {DOC_REL}")


if __name__ == "__main__":
    main()
