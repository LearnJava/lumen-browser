#!/usr/bin/env python3
"""Генератор данных для roadmap-деревьев (docs/roadmap-*.html).

Источник правды:
  - docs/state/ROADMAP.md    — плоская (одна задача = одна строка) структура фаз/задач + связи баг→задача
                    (колонка "bugs") + CSS-агрегация (метка "AUTO:CSS-SPECS:T<N>" в колонке "note").
                    Grep-friendly: `grep "| U-6 " docs/state/ROADMAP.md`.
  - docs/state/BUGS.md       — живой статус/заголовок/компонент каждого бага (парсится автоматически).
  - docs/state/CSS-SPECS.md  — живой статус W3C-модулей (раздел "Module Priority", Tier 0-4; парсится
                    автоматически для строк docs/state/ROADMAP.md с меткой AUTO:CSS-SPECS:T<N>).

Что делает:
  1. Читает docs/state/ROADMAP.md (структура: таблицы «Фазы» и «Задачи»), docs/state/BUGS.md (актуальные баги) и
     docs/state/CSS-SPECS.md (модульные таблицы Tier 0-4).
  2. Собирает дерево из плоских строк по колонкам phase/parent.
  3. Сшивает: каждой задаче с непустой колонкой "bugs" подмешивает живой статус из docs/state/BUGS.md;
     каждой задаче с меткой "AUTO:CSS-SPECS:T<N>" в "note" — живой счётчик ✅/🟡/⬜/🚫 из
     соответствующего тира docs/state/CSS-SPECS.md (note переписывается, руками не редактируется).
  4. ВЫВОДИТ статус задачи автоматически (см. derive_status): из живых багов, CSS-тиров и
     подзадач. Ручной "status" в docs/state/ROADMAP.md — лишь запасной вариант для фич без багов, без
     CSS-метки и без подзадач.
  5. Баги без ручной привязки → группа "Прочие баги (по компоненту)".
  6. Вшивает итоговый JSON в <script id="roadmap-data"> обоих HTML-файлов.

Почему авто-вывод: раньше статус задачи копировался дословно, поэтому после закрытия бага в
docs/state/BUGS.md задача оставалась "blocker"/"ready" (дрейф: зелёный баг под красной задачей). Теперь
статус задачи производный — править руками нужно только статусы чисто-фичевых задач без
багов/подзадач (planned-фичи).

Почему docs/state/ROADMAP.md, а не roadmap.json: вложенный json нельзя грепнуть по одной записи (задача
размазана по дереву отступов). Плоский markdown — одна строка на задачу, размер файла
нерелевантен, читается тем же приёмом, что docs/state/BUGS.md.

Почему CSS-агрегация через note-метку, а не отдельная колонка: ~70 CSS-модулей/732-строчный
docs/state/CSS-SPECS.md было бы избыточно разворачивать построчно в docs/state/ROADMAP.md (тот же принцип, что и с
багами — гранулярный источник остаётся в своём файле, docs/state/ROADMAP.md держит только сводные узлы).

Запуск (из корня репозитория):
  python scripts/gen_roadmap.py

Обновляй после правки docs/state/ROADMAP.md, ИЛИ при добавлении/закрытии багов в docs/state/BUGS.md, ИЛИ при смене
статуса модуля в docs/state/CSS-SPECS.md.
"""
import json
import re
import sys
from datetime import date
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ROADMAP_MD = ROOT / "docs/state/ROADMAP.md"
BUGS_MD = ROOT / "docs/state/BUGS.md"
# Закрытые баги вынесены из docs/state/BUGS.md 2026-08-31 (2/3 объёма файла описывали
# починенное). Дерево показывает и открытые, и закрытые, поэтому читаем оба;
# архива может не быть в старом чекауте — тогда просто нет закрытых.
BUGS_FIXED_MD = ROOT / "docs/state/BUGS-FIXED.md"
CSS_SPECS_MD = ROOT / "docs/state/CSS-SPECS.md"
HTML_FILES = [
    ROOT / "docs" / "roadmap-B-twotrees.html",
    ROOT / "docs" / "roadmap-svg-cleaves.html",
]

# Строка таблицы docs/state/BUGS.md / docs/state/BUGS-FIXED.md: | [BUG-NNN](задача GitHub) | СТАТУС | компонент | описание | [доп. колонка] |
# Ссылка необязательна: в docs/state/BUGS-FIXED.md с 2026-12-03 голый `BUG-NNN` (карточки закрытых багов не хранятся, DOCS-3).
BUG_ROW = re.compile(r"^\|\s*(?:\[)?\s*(BUG-\d+)\s*(?:\]\([^)]*\))?\s*\|(.+)$")
MAX_DESC = 160

# Метка в колонке "note" строки docs/state/ROADMAP.md, запускающая CSS-агрегацию для тира T<N>.
AUTO_CSS_RE = re.compile(r"AUTO:CSS-SPECS:(T\d)")

# Роль в колонке phase без своей строки в таблице «Фазы» (P6 — срочная дорожка,
# docs/how-to-work/dev-roles.md §Urgent lane): такие корневые строки получают свою секцию.
ROLE_ID = re.compile(r"P\d+$")
NO_PHASE = "no-phase"


def parse_status(raw):
    """Сырой статус → (категория, дата|None)."""
    raw = raw.strip()
    up = raw.upper()
    if up.startswith("OPEN"):
        return "open", None
    if up.startswith("IN PROGRESS"):
        return "inprogress", None
    if up.startswith("WONTFIX"):
        return "wontfix", None
    # «DUPLICATE → BUG-NNN»: не отдельный дефект, а вторая заявка на тот же —
    # см. parse_bugs, такие строки в индекс не попадают вовсе.
    if up.startswith("DUPLICATE"):
        return "duplicate", None
    if up.startswith("FIXED"):
        m = re.search(r"(\d{4}-\d{2}-\d{2})", raw)
        return "fixed", (m.group(1) if m else None)
    return "open", None


def _table_rows(lines, header_contains):
    """Возвращает строки markdown-таблицы (списки ячеек) под заголовком, содержащим header_contains.

    Ищет строку-шапку таблицы (`| col | col |`), где встречается header_contains, пропускает
    разделитель (`|---|`) и собирает строки данных до первой не-`|`-строки.
    """
    rows = []
    i = 0
    n = len(lines)
    while i < n:
        line = lines[i].strip()
        if line.startswith("|") and header_contains in line:
            i += 2  # шапка + разделитель |---|
            while i < n and lines[i].strip().startswith("|"):
                # Без .strip() на ячейке: строка с лишним `|` внутри ячейки
                # склеивается обратно вызывающей стороной (`_fold_cells`), и
                # там пробелы вокруг него должны сохраниться.
                cells = lines[i].strip().strip("|").split("|")
                rows.append(cells)
                i += 1
            return rows
        i += 1
    return rows


def _fold_cells(cells, width):
    """Ячейки строки, приведённые к `width` штук.

    Markdown не даёт экранировать `|` внутри ячейки так, чтобы `split("|")` это
    понял, а в заметках задач литеральный `|` встречается (значения CSS вида
    `a | b`, регулярки, псевдотаблицы). Схема таблицы фиксирована, и лишний
    разделитель может попасть только в предпоследнюю колонку `note`: id, phase,
    parent, status, size, bugs и title по построению без `|`. Поэтому середина
    склеивается обратно, а не строка выбрасывается — до 2026-09-01 такие строки
    молча пропускались (`len(cells) != 8: continue`), и 16 задач, включая всю
    строку WPT-RUN-6, не попадали в деревья вообще.
    """
    if len(cells) < width:
        # Строка без необязательной последней колонки `title` (139 задач на
        # 2026-12-03 записаны в семь колонок — вся дорожка DOCS, WPT-*, LOAD-0…3)
        # достраивается пустой ячейкой, а не выбрасывается: заголовок выводит
        # parse_roadmap из заметки.
        if len(cells) == width - 1:
            cells = cells + [""]
        else:
            return None
    if len(cells) > width:
        cells = cells[:width - 2] + ["|".join(cells[width - 2:-1])] + cells[-1:]
    return [c.strip() for c in cells]


def _short_title(note, limit=90):
    """Заголовок для строки без колонки `title`: первое предложение заметки без разметки."""
    first = re.split(r"(?<=[.;])\s", note, maxsplit=1)[0]
    first = re.sub(r"\[([^\]]+)\]\([^)]*\)", r"\1", first)
    first = re.sub(r"[*`]", "", first).strip()
    return first if len(first) <= limit else first[:limit].rstrip() + "…"


def _task_ids(tasks, acc):
    """Id задач поддерева в порядке обхода, включая корни списка."""
    for t in tasks:
        acc.append(t["id"])
        _task_ids(t.get("tasks", []), acc)
    return acc


def parse_roadmap():
    """Читает docs/state/ROADMAP.md → {"phases": [...]} в том же виде, что прежний roadmap.json.

    Две таблицы: «Фазы» (id|status|date|title) и «Задачи»
    (id|phase|parent|status|size|bugs|note|title). Дерево собирается по колонкам phase/parent
    с сохранением порядка строк.
    """
    lines = ROADMAP_MD.read_text(encoding="utf-8").splitlines()

    phase_rows = _table_rows(lines, "title |")  # первая таблица с колонкой title — «Фазы»
    # Шапка фаз: id | status | date | title (4 колонки). Шапка задач: 8 колонок.
    phases = []
    phase_by_id = {}
    for cells in phase_rows:
        cells = _fold_cells(cells, 4)
        if cells is None:
            continue
        pid, status, dt, title = cells
        node = {"id": pid, "title": title, "status": status or "planned", "tasks": []}
        if dt:
            node["date"] = dt
        phases.append(node)
        phase_by_id[pid] = node

    # Таблица задач: ищем шапку с колонкой parent.
    task_rows = _table_rows(lines, "parent |")
    task_by_id = {}
    order = []
    unparsed = []
    for cells in task_rows:
        first_cell = cells[0].strip() if cells else "?"
        cells = _fold_cells(cells, 8)
        if cells is None:
            unparsed.append(first_cell)
            continue
        tid, phase, parent, status, size, bugs, note, title = cells
        if not title and note:
            title = f"{tid}: {_short_title(note)}"
        node = {"id": tid, "title": title, "status": status or "planned"}
        if size:
            node["size"] = size
        if note:
            node["note"] = note
        if bugs:
            node["bugs"] = [b.strip() for b in bugs.split(",") if b.strip()]
        node["_phase"] = phase
        node["_parent"] = parent
        node["tasks"] = []
        task_by_id[tid] = node
        order.append(tid)

    # Сшивка дерева: parent пуст → под фазой; иначе → под задачей-родителем.
    # Строка не отбрасывается никогда. Роль без своей фазы (P6) получает секцию
    # в конце списка фаз; другая неизвестная фаза и строка без фазы — секцию и
    # ВНИМАНИЕ. До 2026-12-03 такие строки молча выпадали из деревьев вместе с
    # подзадачами (MCP-TOTAL, HTTP-AUTH-LIVE-1..3, LOAD-4…9), а их баги не
    # считались связанными.
    extra_phases = {}
    lost_parents = {}
    for tid in order:
        node = task_by_id[tid]
        parent = node.pop("_parent")
        phase = node.pop("_phase")
        if parent and parent in task_by_id:
            task_by_id[parent]["tasks"].append(node)
            continue
        if parent:
            lost_parents.setdefault(parent, []).append(tid)
        if phase not in phase_by_id:
            is_role = ROLE_ID.match(phase) is not None
            if phase not in extra_phases:
                title = (
                    f"Дорожки роли {phase} — вне фаз продукта"
                    if is_role
                    else f"Вне списка фаз: {phase or 'строки без фазы'}"
                )
                extra_phases[phase] = {"id": phase or NO_PHASE, "title": title, "status": "active", "tasks": []}
                if not is_role:
                    print(f"ВНИМАНИЕ: секция {extra_phases[phase]['id']}: фаза {phase!r} вне таблицы «Фазы»")
            phase_by_id[phase] = extra_phases[phase]
        phase_by_id[phase]["tasks"].append(node)
    phases.extend(extra_phases.values())
    if lost_parents:
        # Такие строки видны и раньше (корнем своей фазы); одна сводная строка
        # держит долг реестра на виду, не топя остальные предупреждения.
        sample = ", ".join(f"{p} ({len(t)})" for p, t in sorted(lost_parents.items())[:8])
        more = f" и ещё {len(lost_parents) - 8}" if len(lost_parents) > 8 else ""
        print(
            f"ВНИМАНИЕ: {sum(len(t) for t in lost_parents.values())} строк с ненайденным родителем "
            f"показаны корнями своих секций: {sample}{more}"
        )

    # Каждая строка таблицы должна попасть в дерево ровно один раз — шапка
    # docs/state/ROADMAP.md: «сверяйся с итоговой строкой генератора (всего задач: N)».
    # Расхождение — потерянная или повторная id.
    placed = _task_ids([t for ph in phases for t in ph["tasks"]], [])
    dup = sorted({t for t in order if order.count(t) > 1})
    if unparsed:
        print(f"ВНИМАНИЕ: строки не разобраны (мало колонок), в деревьях их нет: {', '.join(unparsed)}")
    if len(placed) != len(task_rows) or dup:
        print(
            f"ВНИМАНИЕ: в таблице задач {len(task_rows)} строк, в дереве {len(placed)}"
            + (f"; повторные id (в дереве остаётся последняя строка): {', '.join(dup)}" if dup else "")
        )

    # Уберём пустые "tasks", чтобы JSON совпадал с прежней формой (лист без подзадач не имеет ключа).
    def _strip_empty(node):
        for t in node.get("tasks", []):
            _strip_empty(t)
        if not node.get("tasks"):
            node.pop("tasks", None)

    for ph in phases:
        for t in ph["tasks"]:
            _strip_empty(t)

    return {"phases": phases}


def _bug_table_lines():
    """Строки обеих таблиц багов — открытых и архива.

    Режем ТОЛЬКО по '\\n': str.splitlines() режет ещё и по одиночному CR, а в
    описаниях багов сырые CR встречаются (строка BUG-792 была разорвана на
    четыре, и её описание в дереве обрывалось на полуслове — CLAUDE.md
    §Known gotchas про Python text mode).
    """
    for path in (BUGS_MD, BUGS_FIXED_MD):
        if not path.exists():
            continue
        # `Path.read_text(newline=...)` only exists since Python 3.13 — this
        # repo's scripts run under 3.12 too, so open() (which has always taken
        # `newline`) is the portable way to keep the CLAUDE.md §Known gotchas
        # "no universal-newline mode on docs/state/BUGS.md" rule.
        with path.open(encoding="utf-8", newline="") as f:
            for line in f.read().split("\n"):
                yield line


def parse_bugs():
    bugs = {}
    for line in _bug_table_lines():
        m = BUG_ROW.match(line)
        if not m:
            continue
        bug_id = m.group(1)
        cols = [c.strip() for c in m.group(2).split("|")]
        # cols: [статус, компонент, описание, (возможна доп. колонка file:line)]
        status_raw = cols[0] if len(cols) > 0 else ""
        component = cols[1] if len(cols) > 1 else "?"
        desc = cols[2] if len(cols) > 2 else ""
        desc = re.sub(r"\s+", " ", desc).strip()
        if len(desc) > MAX_DESC:
            desc = desc[:MAX_DESC].rstrip() + "…"
        status, fixed_date = parse_status(status_raw)
        # Дубликат — та же самая работа под вторым номером. Если оставить его в
        # индексе, дерево покажет два открытых бага там, где дефект один (а после
        # закрытия выжившего — один вечно открытый «хвост»). Строка остаётся в
        # docs/state/BUGS.md как указатель на выживший баг, но узлом дерева не становится.
        if status == "duplicate":
            continue
        bugs[bug_id] = {
            "status": status,
            "title": desc,
            "component": component,
            "date": fixed_date,
            # «должник» (KNOWN_DEBTORS): остаток-отклонение запаркован, задача считается
            # закрытой, хотя баг формально OPEN. Метку ставим, если "DEBTOR" встречается
            # где угодно в строке (в статусе «OPEN (DEBTOR)» или в тексте «Остаток DEBTOR»).
            "debtor": "DEBTOR" in line.upper(),
        }
    return bugs


def _parse_md_table_after(lines, start_idx):
    """Первая markdown-таблица, начиная с start_idx: (шапка, строки-ячейки)."""
    i, n = start_idx, len(lines)
    while i < n and not lines[i].strip().startswith("|"):
        i += 1
    if i >= n:
        return [], []
    header = [c.strip() for c in lines[i].strip().strip("|").split("|")]
    i += 2  # шапка + разделитель |---|
    rows = []
    while i < n and lines[i].strip().startswith("|"):
        rows.append([c.strip() for c in lines[i].strip().strip("|").split("|")])
        i += 1
    return header, rows


def parse_css_modules():
    """Читает docs/state/CSS-SPECS.md → {"T0": {"counts": {...}, "modules": [...]}, ...}.

    Источник — раздел "## Module Priority" (таблицы под заголовками "### Tier N — ...",
    до "## Full Property Inventory"). Модульный, а не per-property уровень: одна строка =
    один W3C-модуль, что совпадает по гранулярности с задачей docs/state/ROADMAP.md.
    """
    if not CSS_SPECS_MD.exists():
        return {}
    lines = CSS_SPECS_MD.read_text(encoding="utf-8").splitlines()
    n = len(lines)

    start = end = None
    for i, line in enumerate(lines):
        s = line.strip()
        if s.startswith("## ") and "Module Priority" in s:
            start = i
        elif start is not None and s.startswith("## "):
            end = i
            break
    if start is None:
        return {}
    if end is None:
        end = n

    tier_re = re.compile(r"^### Tier (\d)\b")
    tiers = {}
    i = start
    while i < end:
        m = tier_re.match(lines[i].strip())
        if m:
            tier_key = f"T{m.group(1)}"
            header, rows = _parse_md_table_after(lines, i + 1)
            status_idx = next((idx for idx, h in enumerate(header) if h.strip().lower() == "status"), None)
            counts = {"done": 0, "partial": 0, "todo": 0, "oos": 0}
            modules = []
            if status_idx is not None:
                for cells in rows:
                    if len(cells) <= status_idx:
                        continue
                    marker = cells[status_idx]
                    if "✅" in marker:
                        counts["done"] += 1
                    elif "🟡" in marker:
                        counts["partial"] += 1
                    elif "🚫" in marker:
                        counts["oos"] += 1
                    else:
                        counts["todo"] += 1
                    modules.append({"module": cells[0], "status": marker})
            tiers[tier_key] = {"counts": counts, "modules": modules}
        i += 1
    return tiers


def css_tier_signal(tier_key, css_tiers):
    """Сводный сигнал по тиру: 'done' | 'active' | 'open' | None (нет данных)."""
    info = css_tiers.get(tier_key)
    if not info:
        return None
    c = info["counts"]
    if c["todo"] == 0 and c["partial"] == 0:
        return "done"
    if c["done"] == 0 and c["partial"] == 0:
        return "open"
    return "active"


def apply_css_notes(nodes, css_tiers, warnings):
    """Для узлов с меткой AUTO:CSS-SPECS:T<N> в note — переписывает note живым счётчиком
    и кладёт node["css_signal"] для derive_status. Рекурсивно по дереву.
    """
    for node in nodes:
        m = AUTO_CSS_RE.search(node.get("note", ""))
        if m:
            tier_key = m.group(1)
            info = css_tiers.get(tier_key)
            if info is None:
                warnings.append(f"{node.get('id', '?')}: тир {tier_key} не найден в docs/state/CSS-SPECS.md")
            else:
                c = info["counts"]
                total = sum(c.values())
                node["note"] = (
                    f"{c['done']}✅ {c['partial']}🟡 {c['todo']}⬜ {c['oos']}🚫 "
                    f"из {total} модулей docs/state/CSS-SPECS.md (Tier {tier_key[1]})"
                )
                node["css_signal"] = css_tier_signal(tier_key, css_tiers)
        apply_css_notes(node.get("tasks", []), css_tiers, warnings)


def collect_linked(tasks, acc):
    for t in tasks:
        for b in t.get("bugs", []):
            acc.add(b)
        collect_linked(t.get("tasks", []), acc)


# Статусы, означающие «работа идёт / начата» — по любому из них родитель = active.
ACTIVE_ISH = {"active", "inprogress", "blocker", "wait"}


def bug_signal(bug_ids, bugs):
    """Сводный сигнал от связанных багов: 'done' | 'active' | 'open' | None.

    'done'   — все баги закрыты (FIXED) или запаркованы как должники (DEBTOR);
    'active' — есть баг IN PROGRESS;
    'open'   — остались реально открытые баги (нет завершающего сигнала);
    None     — у задачи нет привязанных багов (или они отсутствуют в docs/state/BUGS.md).
    """
    live = [bugs[b] for b in bug_ids if b in bugs]
    if not live:
        return None
    if all(i["status"] == "fixed" or i.get("debtor") for i in live):
        return "done"
    if any(i["status"] == "inprogress" for i in live):
        return "active"
    return "open"


def derive_status(node, bugs, warnings, infer_active=True):
    """Вычисляет эффективный статус задачи/фазы и вшивает его обратно в node["status"].

    Приоритет: подзадачи + связанные баги + CSS-тир (node["css_signal"], см. apply_css_notes).
    Если завершающих/активных сигналов нет — возвращается курируемый (ручной) статус из
    roadmap.json (для planned-фич без багов).

    infer_active=False (для фаз): не повышаем planned→active по частичному прогрессу,
    только авто-помечаем фазу 'done', когда ВСЕ её задачи готовы — веховую семантику не трогаем.
    """
    manual = node.get("status", "planned")
    child_eff = [derive_status(c, bugs, warnings, infer_active=True) for c in node.get("tasks", [])]
    bsig = bug_signal(node.get("bugs", []), bugs)
    csig = node.pop("css_signal", None)

    evidence = child_eff + ([bsig] if bsig is not None else []) + ([csig] if csig is not None else [])

    if not evidence:
        eff = manual
    elif all(e == "done" for e in evidence):
        eff = "done"
    elif infer_active and any(e == "done" or e in ACTIVE_ISH for e in evidence):
        eff = "active"
    else:
        eff = manual  # только open/planned/ready/opt без завершения → сохраняем ручной нюанс

    if manual == "done" and bsig == "open":
        warnings.append(f"{node.get('id', '?')} помечен 'done', но под ним есть открытые баги")

    node["status"] = eff
    return eff


def main():
    if not ROADMAP_MD.exists():
        sys.exit(f"нет {ROADMAP_MD}")
    if not BUGS_MD.exists():
        sys.exit(f"нет {BUGS_MD}")

    roadmap = parse_roadmap()
    bugs = parse_bugs()
    css_tiers = parse_css_modules()

    # CSS-агрегация: переписывает note живым счётчиком + кладёт css_signal (правит на месте)
    status_warnings = []
    for ph in roadmap["phases"]:
        apply_css_notes(ph.get("tasks", []), css_tiers, status_warnings)

    # авто-вывод статусов задач/фаз из живых багов + CSS-тиров + подзадач (правит on-place)
    for ph in roadmap["phases"]:
        derive_status(ph, bugs, status_warnings, infer_active=False)
    for w in status_warnings:
        print(f"ВНИМАНИЕ: {w}")

    # связанные баги
    linked = set()
    for ph in roadmap["phases"]:
        collect_linked(ph.get("tasks", []), linked)

    # проверка: ручные связи на несуществующие баги
    missing = sorted(b for b in linked if b not in bugs)
    if missing:
        print(f"ВНИМАНИЕ: в roadmap.json есть связи на отсутствующие в docs/state/BUGS.md баги: {', '.join(missing)}")

    # прочие баги по компоненту (только реально существующие, не привязанные)
    unlinked = {}
    for bug_id, info in bugs.items():
        if bug_id in linked:
            continue
        comp = info["component"]
        unlinked.setdefault(comp, []).append(bug_id)
    for comp in unlinked:
        unlinked[comp].sort()

    counts = {"open": 0, "fixed": 0, "inprogress": 0, "wontfix": 0}
    for info in bugs.values():
        counts[info["status"]] = counts.get(info["status"], 0) + 1

    data = {
        "generated": date.today().isoformat(),
        "counts": counts,
        "total_bugs": len(bugs),
        "phases": roadmap["phases"],
        "bugs": bugs,
        "unlinked": dict(sorted(unlinked.items())),
    }
    payload = json.dumps(data, ensure_ascii=False, indent=1)
    # Литерал "</" внутри JSON закрывает <script> раньше времени: regex ниже
    # обрывает блок на первом "</script>", и в файле остаётся новый payload плюс
    # хвост старого — у зрителя JSON перестаёт парситься целиком (так 2026-11-02
    # сломался блок из-за заметки COMPAT-HANG). `\/` — допустимый escape JSON,
    # данные не меняются, блок остаётся целым.
    payload = payload.replace("</", "<\\/")

    block = re.compile(
        r'(<script id="roadmap-data" type="application/json">)(.*?)(</script>)',
        re.DOTALL,
    )
    for html in HTML_FILES:
        if not html.exists():
            print(f"пропуск (нет файла): {html.name}")
            continue
        src = html.read_text(encoding="utf-8")
        if not block.search(src):
            print(f"пропуск (нет блока roadmap-data): {html.name}")
            continue
        new = block.sub(lambda mm: mm.group(1) + "\n" + payload + "\n" + mm.group(3), src)
        # newline="\n": Path.write_text на Windows переводит \n в \r\n, а в репозитории
        # eol=lf — иначе каждый прогон даёт полнодиф на весь JSON-блок.
        with html.open("w", encoding="utf-8", newline="\n") as f:
            f.write(new)
        print(f"обновлён: {html.name}")

    css_module_total = sum(sum(t["counts"].values()) for t in css_tiers.values())
    total_tasks = len(_task_ids([t for ph in roadmap["phases"] for t in ph.get("tasks", [])], []))
    print(
        f"Готово. Всего задач: {total_tasks}. Багов: {len(bugs)} (open {counts['open']}, fixed {counts['fixed']}), "
        f"связано вручную: {len(linked)}, прочих по компонентам: {sum(len(v) for v in unlinked.values())}. "
        f"CSS-модулей (Tier 0-4): {css_module_total} из {len(css_tiers)} тиров."
    )


if __name__ == "__main__":
    main()
