#!/usr/bin/env python3
"""Сайт-справка по документации Lumen — зеркало документов, собранное MkDocs (тема Material).

    python scripts/docs_site.py serve       собрать и открыть в браузере (локальный сервер)
    python scripts/docs_site.py build       только собрать в .tmp/docs-site/site
    python scripts/docs_site.py check       код 1: документ вне полок, без входящей ссылки или с битой
                                             ссылкой (нужен только git, без mkdocs)

Файлы в репозитории не двигаются: отобранные страницы копируются в .tmp/docs-site/src/ с теми
же относительными путями; ссылки на отсутствующие и невошедшие файлы переписываются в простой
текст; связанные картинки и страницы-просмотры копируются рядом. Затем запускается mkdocs.
Окружение с mkdocs — .tmp/docs-site/venv (создаётся при первом запуске; зависимости —
scripts/docs-site/requirements.txt). Повторный serve при неизменённых файлах не пересобирает.

«Полки» (SHELVES) задают разделы дерева сайта и не зависят от того, где лежит файл. Последняя
полка «Прочее» собирает всё, что не подошло ни к одной, поэтому страница не может потеряться.
В сайт не входят: карточки багов (ссылки на них остаются текстом), служебные заметки о чужих
тестах, инструкции во внутренних папках инструментов и сырые файлы кода и данных.

`check` — загон для того же множества страниц: (1) каждая на своей полке, (2) к каждой можно
прийти по ссылкам от START (docs/INDEX.md и родительские страницы разделов; ссылка на папку
открывает всё внутри неё), (3) ни одна ссылка не ведёт на отсутствующий файл. Выполняется в CI
(джоб doc-drift в .github/workflows/ci.yml): новый документ без ссылки в оглавлении не проходит.
"""
from __future__ import annotations

import argparse
import fnmatch
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import threading
import venv
import webbrowser
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import unquote

ROOT = Path(__file__).resolve().parent.parent
WORK = ROOT / ".tmp" / "docs-site"
VENV = WORK / "venv"
MIRROR = WORK / "src"
SITE = WORK / "site"
CONFIG = WORK / "mkdocs.yml"
STAMP = WORK / "stamp.txt"
REQS = ROOT / "scripts" / "docs-site" / "requirements.txt"
PORT = 8123

# Что в сайт не входит
EXCLUDE_DIRS = ("tests/", "bugs/", "docs/wpt-vendor-notes/", ".github/", ".zsm/", ".zcode/", ".agents/", ".tmp/")
EXCLUDE_FILES = ("LICENSE-WPT.md",)
# Что копируется рядом со страницами, когда на это есть ссылка: картинки и страницы-просмотра
VIEWABLE = (".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg", ".html", ".htm", ".pdf")
MAX_ASSET = 5 * 1024 * 1024
# Отсюда идут ссылки, по которым должна находиться каждая страница
START = "AGENTS.md"


def nkey(s: str):
    """Ключ естественной сортировки: STATUS-P2 раньше STATUS-P10, ADR-009 раньше ADR-010."""
    return [int(p) if p.isdigit() else p.lower() for p in re.split(r"(\d+)", s)]


# Полки: заголовок, затем пути по порядку (paths) и шаблоны (globs) в естественном порядке.
# Страница попадает в первую подходящую полку, поэтому порядок строк здесь — это порядок разделов.
SHELVES = [
    dict(title="Начало", paths=["AGENTS.md", "CLAUDE.md", "README.md", "docs/INDEX.md",
                         "docs/state/CAPABILITIES.md", "docs/plan/lumen-plan.md"]),
    dict(title="Состояние проекта", paths=["docs/state/ROADMAP.md", "docs/state/BUGS.md"],
                                    globs=["docs/state/STATUS-P*.md", "docs/state/BUGS-FIXED.md",
                                    "docs/state/HANDOFF-*.md", "docs/reports/HEALTH-LOG.md", "docs/quality*.md",
                                    "docs/quality/*.md"]),
    dict(title="Как устроено", paths=["docs/how-it-works/SUBSYSTEMS.md", "docs/how-it-works/BROWSER-OVERVIEW.md",
                               "docs/how-it-works/invariants.md", "docs/how-it-works/shell-ui-architecture.md",
                               "docs/how-it-works/chrome-contract.md", "docs/state/CSS-SPECS.md"],
                               globs=["docs/how-it-works/subsystems/*.md",
                               "docs/reports/paint-pipeline-review-*.md", "docs/plan/architecture.md",
                               "docs/plan/engine.md", "docs/plan/features.md", "docs/plan/privacy.md",
                               "docs/plan/security-performance.md", "docs/plan/tech-stack.md",
                               "docs/plan/web-apis-shell.md"]),
    dict(title="Решения", paths=["docs/decisions/DECISIONS.md", "docs/decisions/README.md"],
                          globs=["docs/decisions/*.md"]),
    dict(title="Как работать", paths=["docs/how-to-work/commands.md", "docs/how-to-work/git-workflow.md",
                               "docs/how-to-work/conventions.md", "docs/how-to-work/doc-sync.md",
                               "docs/how-to-work/dev-roles.md", "docs/how-to-work/REVIEW.md"],
                               globs=["docs/roles/*.md", "docs/how-to-work/automation.md",
                               "docs/how-to-work/site-routes.md",
                               "docs/how-to-work/graphic-tests.md",
                               "docs/how-to-work/testing-your-site-with-lumen.md",
                               "docs/how-to-work/probe-method.md", "docs/how-to-work/engine-gaps.md",
                               "docs/how-to-work/lint-policy.md", "docs/how-to-work/bug-priority.md",
                               "docs/how-to-work/release-signing.md", "docs/how-to-work/ci-offload.md",
                               "docs/how-to-work/build-speed.md", "docs/how-to-work/ai-workers.md",
                               "docs/how-to-work/roadmap-trees.md", "docs/upstream-patches/*.md",
                               ".claude/skills/*/SKILL.md", ".claude/agents/*.md", "crates/**/CLAUDE.md",
                               "graphic_tests/CLAUDE.md"]),
    dict(title="Задачи", paths=["docs/tasks/README.md"],
                         globs=["docs/tasks/*.md"]),
    dict(title="Планы и исследования", paths=["docs/plan/development-plan-2026-11.md", "docs/plan/phases.md"],
                                       globs=["docs/plan/*.md", "docs/plans/*.md", "docs/research/**/*.md",
                                       "docs/design/**/*.md", "docs/conformance/*.md", "docs/wpt/*.md",
                                       "docs/reports/wpt-status.md", "docs/how-to-work/conformance-method.md",
                                       "docs/how-to-work/compat-scenarios.md", "docs/reports/ux-polish-audit-*.md"]),
    dict(title="Отчёты и замеры", paths=["docs/how-to-work/perf-method.md",
                                  "docs/how-to-work/benchmarking-strategy.md", "docs/how-to-work/quality-report-howto.md",
                                  "docs/reports/quality-report.md"],
                                  globs=["docs/reports/perf-audit-*.md", "docs/perf/**/*.md"]),
    dict(title="Описания при коде и инструментах", globs=["scripts/**/*.md", "tools/**/*.md", "bench/*.md",
                                                   "crates/**/*.md", "fuzz/*.md", "graphic_tests/*.md",
                                                   "samples/**/*.md"]),
    dict(title="Прочее", rest=True),
]


INLINE_CODE = re.compile(r"(`+)([^\n]+?)\1")
LINK = re.compile(r"(!?)\[([^\]\n]*)\]\(\s*<?([^)\s>]+)>?(?:\s+\"[^\"]*\")?\s*\)")
REFDEF = re.compile(r"^\s{0,3}\[([^\]]+)\]:\s*<?(\S+?)>?(?:\s|$)")


def git_ls(pattern: str) -> list[str]:
    out = subprocess.run(["git", "ls-files", "-z", "--", pattern], cwd=ROOT, capture_output=True).stdout
    return [p.decode("utf-8", "replace") for p in out.split(b"\0") if p]


def excluded(rel: str) -> bool:
    return os.path.basename(rel) in EXCLUDE_FILES or rel.startswith(EXCLUDE_DIRS)


# Страницы тяжелее этого не входят в общий поиск (иначе указатель весит десятки мегабайт);
# в них ищут поиском по странице. Сверху такой страницы стоит подсказка.
NOSEARCH_BYTES = 120 * 1024


def nosearch(text: str) -> str:
    note = ("> Страница не входит в общий поиск справки — она слишком велика. "
            "Ищите внутри страницы: Ctrl+F.\n")
    lines = text.split("\n")
    at = next((i + 1 for i, l in enumerate(lines[:60]) if l.startswith("# ")), 0)
    lines[at:at] = ["", note]
    return "---\nsearch:\n  exclude: true\n---\n" + "\n".join(lines)


def read(rel: str) -> str:
    return (ROOT / rel).read_text(encoding="utf-8", errors="replace")


def title_of(rel: str, text: str) -> str:
    fence = None
    for line in text.split("\n"):
        m = re.match(r"^\s{0,3}(`{3,}|~{3,})", line)
        if m:
            if fence is None:
                fence = m.group(1)[0]
            elif m.group(1)[0] == fence:
                fence = None
            continue
        if fence is None and (h := re.match(r"^#\s+(.+?)\s*#*\s*$", line)):
            return h.group(1).strip()[:90]
    return rel


def shelve(docs: list[str]) -> list[dict]:
    """Раскладывает документы по полкам; каждая страница попадает в первую подходящую."""
    left = set(docs)
    out = []
    for spec in SHELVES:
        items = [p for p in spec.get("paths", []) if p in left]
        for g in spec.get("globs", []):
            # fnmatch требует у «a/**/x.md» вложенную папку — добавляем вариант «a/x.md»
            gs = [g, g.replace("**/", "")] if "**/" in g else [g]
            items += sorted((p for p in left if any(fnmatch.fnmatchcase(p, x) for x in gs)), key=nkey)
        if spec.get("rest"):
            items += sorted(left, key=nkey)
        items = list(dict.fromkeys(items))  # перечисленная в paths и подходящая шаблону — один раз
        left -= set(items)
        out.append(dict(title=spec["title"], items=items))
    return out


def outside_code(text: str, fn):
    """Применяет fn к тексту вне блоков кода и внутристрочных кодов."""
    out = []
    fence = None
    for line in text.split("\n"):
        m = re.match(r"^\s{0,3}(`{3,}|~{3,})", line)
        if m:
            if fence is None:
                fence = m.group(1)[0]
            elif m.group(1)[0] == fence:
                fence = None
            out.append(line)
        elif fence is None:
            holder = []

            def keep(m):
                holder.append(m.group(0))
                return f"\x00{len(holder) - 1}\x00"

            part = fn(INLINE_CODE.sub(keep, line))[0]
            for i, h in enumerate(holder):
                part = part.replace(f"\x00{i}\x00", h)
            out.append(part)
        else:
            out.append(line)
    return "\n".join(out)


class Site:
    def __init__(self, docs: set[str], tracked: set[str]):
        self.docs, self.tracked, self.assets = docs, tracked, {}
        self.stats = {"bugs": 0, "missing": 0, "outside": 0}
        self.broken = []  # (страница, цель) для reason == "missing"

    def resolve(self, src: str, target: str) -> str | None:
        t = unquote(target.split("#", 1)[0].split("?", 1)[0].strip())
        if not t or re.match(r"^[a-z][a-z0-9+.-]*:", t) or t.startswith("//"):
            return None  # внешняя ссылка или якорь
        base = ROOT if t.startswith("/") else (ROOT / src).parent
        try:
            return Path(os.path.normpath(base / t.lstrip("/"))).relative_to(ROOT).as_posix()
        except ValueError:
            return ""

    def is_dir(self, rel: str) -> bool:
        """Папка с отслеживаемыми файлами — лежит она на диске или вне разреженного чекаута."""
        return (ROOT / rel).is_dir() or any(p.startswith(rel + "/") for p in self.tracked)

    def why(self, src: str, target: str) -> str | None:
        """None — ссылка остаётся; иначе причина, по которой она станет текстом."""
        rel = self.resolve(src, target)
        if rel is None or rel in self.docs:
            return None
        f = ROOT / rel
        if not f.is_file():
            if rel in self.tracked:
                return None  # отслеживаемый, но вне чекаута — не долг
            if not rel:
                self.broken.append((src, target))
                return "missing"  # путь выходит за пределы репозитория
            if self.is_dir(rel):
                return "outside"  # папка: на сайте не открывается, но ссылка не битая
            self.broken.append((src, target))
            return "missing"
        if rel.startswith("bugs/"):
            return "bugs"
        if (rel in self.tracked and not excluded(rel) and f.suffix.lower() in VIEWABLE
                and f.stat().st_size <= MAX_ASSET):
            self.assets[rel] = True
            return None
        return "outside"

    def rewrite(self, rel: str, text: str) -> str:
        def plain(m, target):
            reason = self.why(rel, m.group(target))
            if reason is None:
                return m.group(0)
            self.stats[reason] += 1
            return m.group(2) or m.group(target)

        def fix(part: str):
            part = LINK.sub(lambda m: plain(m, 3) if not m.group(1) else m.group(0), part)
            return REFDEF.sub(lambda m: "" if self.why(rel, m.group(2)) else m.group(0), part), 0

        text = outside_code(text, fix)
        # добор: ссылка могла уцелеть внутри «строки кода», которую разметила одиночная кавычка кода
        return LINK.sub(lambda m: plain(m, 3) if not m.group(1) and self.why(rel, m.group(3)) else m.group(0), text)


def tracked_files() -> set[str]:
    return set(git_ls("*"))


def site_docs() -> list[str]:
    """Страницы сайта — отслеживаемые .md вне исключений; в разреженном чекауте части файлов нет."""
    tracked = tracked_files()
    return sorted((p for p in tracked if p.endswith(".md") and not excluded(p) and (ROOT / p).is_file()), key=nkey)


def iter_links(text: str):
    """Цели ссылок и определений ссылок вне блоков кода и внутристрочных кодов."""
    fence = None
    for line in text.split("\n"):
        m = re.match(r"^\s{0,3}(`{3,}|~{3,})", line)
        if m:
            if fence is None:
                fence = m.group(1)[0]
            elif m.group(1)[0] == fence:
                fence = None
        elif fence is None:
            clean = INLINE_CODE.sub("", line)
            for lm in LINK.finditer(clean):
                if not lm.group(1):
                    yield lm.group(3)
            for rm in REFDEF.finditer(clean):
                yield rm.group(2)


def lost(site: Site, docs: list[str]) -> list[str]:
    """Страницы, до которых нельзя дойти по ссылкам от START. Ссылка на папку открывает всё внутри неё."""
    edges = {}
    for rel in docs:
        edges[rel] = {t for t in (site.resolve(rel, target) for target in iter_links(read(rel))) if t}
    seen, queue = {START}, [START]
    while queue:
        for t in edges.get(queue.pop(), ()):
            inside = [t] if t in edges else [d for d in docs if d.startswith(t.rstrip("/") + "/")]
            for d in inside:
                if d not in seen:
                    seen.add(d)
                    queue.append(d)
    return sorted(set(docs) - seen, key=nkey)


def home_block(shelves: list[dict]) -> str:
    rows = ["", "## Навигация по справке", "",
            "Поиск — в верхней панели, дерево разделов — слева. Страницы собраны в разделы по смыслу, "
            "где бы ни лежал файл; набор обновляется при каждой сборке.", ""]
    for s in shelves:
        if s["items"]:
            n = len(s["items"])
            rows.append(f"- **{s['title']}** — [начать]({s['items'][0]})" + (f" · страниц: {n}" if n > 1 else ""))
    return "\n".join(rows) + "\n"


def assemble() -> tuple[list[dict], dict]:
    tracked = tracked_files()
    docs = site_docs()
    shelves = shelve(docs)
    site = Site(set(docs), tracked)
    if MIRROR.exists():
        shutil.rmtree(MIRROR)
    nosearch_pages = 0
    for rel in docs:
        dst = MIRROR / rel
        dst.parent.mkdir(parents=True, exist_ok=True)
        text = site.rewrite(rel, read(rel))
        heavy = len(text.encode("utf-8")) >= NOSEARCH_BYTES and rel != "README.md"
        nosearch_pages += heavy
        dst.write_text(nosearch(text) if heavy else text, encoding="utf-8", newline="\n")
    for rel in site.assets:
        dst = MIRROR / rel
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ROOT / rel, dst)
    # корневой README становится главной страницей: в него дописывается навигация по полкам
    home = MIRROR / "README.md"
    lines = (home.read_text(encoding="utf-8") if home.exists() else "# Документация Lumen").split("\n")
    at = next((i + 1 for i, l in enumerate(lines[:40]) if l.startswith("# ")), 0)
    lines[at:at] = home_block(shelves).split("\n")
    home.write_text("\n".join(lines), encoding="utf-8", newline="\n")
    for s in shelves:  # заголовки страниц — первые «# …»; для главной — своё имя
        s["items"] = [("Главная", p) if p == "README.md" else (title_of(p, (MIRROR / p).read_text(encoding="utf-8")), p)
                      for p in s["items"]]
    return shelves, site.stats | {"nosearch": nosearch_pages}


def write_config(shelves: list[dict]) -> None:
    q = lambda s: json.dumps(s, ensure_ascii=False)  # строка JSON — корректная строка YAML
    nav = ["nav:"]
    for s in shelves:
        if s["items"]:
            nav.append(f"  - {q(s['title'])}:")
            nav += [f"      - {q(t)}: {q(p)}" for t, p in s["items"]]
    CONFIG.write_text("\n".join([
        "site_name: Документация Lumen",
        "site_description: Справка по браузеру Lumen — собрана из файлов репозитория",
        f"docs_dir: {MIRROR.as_posix()}",
        f"site_dir: {SITE.as_posix()}",
        "use_directory_urls: false",
        "strict: false",
        "theme:",
        "  name: material",
        "  language: ru",
        "  features:",
        "    - navigation.instant",
        "    - navigation.sections",
        "    - navigation.expand",
        "    - navigation.top",
        "    - navigation.footer",
        "    - search.suggest",
        "    - search.highlight",
        "    - content.code.copy",
        "    - toc.follow",
        "  palette:",
        "    - media: '(prefers-color-scheme: light)'",
        "      scheme: default",
        "      toggle:",
        "        icon: material/weather-night",
        "        name: Тёмная тема",
        "    - media: '(prefers-color-scheme: dark)'",
        "      scheme: slate",
        "      toggle:",
        "        icon: material/weather-sunny",
        "        name: Светлая тема",
        "plugins:",
        "  - search:",
        "      lang:",
        "        - ru",
        "        - en",
        "markdown_extensions:",
        "  - abbr",
        "  - attr_list",
        "  - def_list",
        "  - tables",
        "  - fenced_code",
        "  - footnotes",
        "  - md_in_html",
        "  - sane_lists",
        "  - toc:",
        "      permalink: true",
        "validation:",
        "  nav:",
        "    omitted_files: ignore",
        "    not_found: ignore",
        "    absolute_links: ignore",
        "  links:",
        "    not_found: warn",
        "    absolute_links: ignore",
        "    unrecognized_links: ignore",
        *nav,
        "",
    ]), encoding="utf-8", newline="\n")


def fingerprint() -> str:
    """Отпечаток источников: изменилось ли хоть что-то с прошлой сборки."""
    h = hashlib.sha1()
    names = [p for p in git_ls("*") if p.endswith(".md") and (ROOT / p).is_file()]
    for p in sorted(names):
        st = (ROOT / p).stat()
        h.update(f"{p}:{st.st_size}:{int(st.st_mtime)};".encode("utf-8", "replace"))
    me = Path(__file__).stat()
    h.update(f"self:{me.st_size}:{int(me.st_mtime)}".encode())
    return h.hexdigest()


def ensure_venv() -> str:
    py = VENV / ("Scripts" if os.name == "nt" else "bin") / "python.exe"
    if not py.exists():
        print(f"Первый запуск: создаю окружение {VENV.relative_to(ROOT).as_posix()} и ставлю mkdocs …")
        venv.EnvBuilder(with_pip=True, clear=True).create(VENV)
        r = subprocess.run([str(py), "-m", "pip", "install", "-q", "--disable-pip-version-check", "-r", str(REQS)])
        if r.returncode:
            sys.exit(f"не удалось поставить зависимости из {REQS.relative_to(ROOT).as_posix()}")
    return str(py)


def build(py: str) -> int:
    shelves, stats = assemble()
    write_config(shelves)
    pages = sum(len(s["items"]) for s in shelves)
    print(f"страниц: {pages}; разделов: {sum(1 for s in shelves if s['items'])}; "
          f"вне общего поиска (тяжёлые): {stats['nosearch']}; "
          f"ссылок переписано в текст: на карточки багов {stats['bugs']}, "
          f"на отсутствующие файлы {stats['missing']}, на файлы вне сайта {stats['outside']}")
    rest = [p for s in shelves if s["title"] == "Прочее" for _, p in s["items"]]
    if rest:
        print("ВНЕ ПОЛОК: " + ", ".join(rest))
    if SITE.exists():
        shutil.rmtree(SITE)
    r = subprocess.run([py, "-m", "mkdocs", "build", "-f", str(CONFIG)], capture_output=True)
    log = (r.stdout + r.stderr).decode("utf-8", "replace")
    warn = [l for l in log.split("\n") if l.startswith("WARNING")]
    print(f"mkdocs: код {r.returncode}; предупреждений {len(warn)}")
    for l in warn[:8]:
        print("   " + l[:200])
    if r.returncode:
        print(log[-1500:])
    return r.returncode


def check() -> int:
    """Проверка без сборки: каждая страница на своей полке и достижима от START, битых ссылок нет.
    Для сайта битые ссылки и так переписываются в текст — здесь они считаются долгом в источниках."""
    tracked = tracked_files()
    docs = site_docs()
    site = Site(set(docs), tracked)
    for rel in docs:
        site.rewrite(rel, read(rel))
    rest = [p for s in shelve(docs) if s["title"] == "Прочее" for p in s["items"]]
    problems = []
    if rest:
        problems.append(f"вне полок {len(rest)}: " + ", ".join(rest))
    gone = lost(site, docs)
    if gone:
        problems.append(f"страниц без входящей ссылки ({START} → docs/INDEX.md → родительская страница "
                        f"раздела) {len(gone)}: " + ", ".join(gone))
    if site.stats["missing"]:
        broken = list(dict.fromkeys(site.broken))
        problems.append(f"ссылок на отсутствующие файлы: {len(broken)}: "
                        + "; ".join(f"{s} → {t}" for s, t in broken[:40]) + (" …" if len(broken) > 40 else ""))
    for p in problems:
        print(p)
    if not problems:
        print(f"OK: страниц {len(docs)}, все достижимы от {START}, битых ссылок нет")
    return 1 if problems else 0


def serve(open_browser: bool = True) -> None:
    home = next((n for n in ("README.html", "index.html") if (SITE / n).exists()), None)
    if home is None:
        sys.exit("сайт ещё не собран: python scripts/docs_site.py build")

    class Handler(SimpleHTTPRequestHandler):
        def __init__(self, *a, **kw):
            super().__init__(*a, directory=str(SITE), **kw)

        def log_message(self, *a):
            pass

    httpd = None
    for port in range(PORT, PORT + 20):
        try:
            httpd = ThreadingHTTPServer(("127.0.0.1", port), Handler)
            break
        except OSError:
            continue
    if httpd is None:
        sys.exit("не нашёл свободный порт для локального сервера")
    url = f"http://127.0.0.1:{httpd.server_address[1]}/{home}"
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    print(f"Справка собрана: {url}\nЧтобы остановить, закройте это окно.")
    if open_browser:
        webbrowser.open(url)
    try:
        threading.Event().wait()
    except KeyboardInterrupt:
        pass


def main() -> int:
    ap = argparse.ArgumentParser(description="сайт-справка по документации Lumen")
    ap.add_argument("command", choices=["serve", "build", "check"], nargs="?", default="serve")
    ap.add_argument("--python", help="интерпретатор с mkdocs (по умолчанию — .tmp/docs-site/venv)")
    ap.add_argument("--no-open", action="store_true", help="serve: не открывать браузер")
    args = ap.parse_args()
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(errors="replace", line_buffering=True)
    if args.command == "check":
        return check()  # mkdocs не нужен — окружение не создаётся
    py = args.python or ensure_venv()
    fp = fingerprint()
    if args.command == "serve" and (SITE / "index.html").exists() and STAMP.exists() and STAMP.read_text() == fp:
        serve(not args.no_open)
        return 0
    rc = build(py)
    if rc:
        return rc
    STAMP.write_text(fingerprint(), encoding="utf-8")
    if args.command == "serve":
        serve(not args.no_open)
    return 0


if __name__ == "__main__":
    sys.exit(main())
