---
name: lumen-health-check
description: >
  Периодическая ревизия здоровья кодовой базы Lumen (роль P5): workspace-clippy,
  аудит заглушек (todo!/unimplemented!/висящие // CSS:), чистка влитых веток и
  осиротевших worktree, дрейф документации (битые ссылки, docs/plan/lumen-plan.md), аудит зависимостей,
  поиск дублирующих полей ComputedStyle. Делает безопасную механическую чистку,
  крупные находки оформляет задачами для P1–P4.
when_to_use: >
  Фразы-триггеры: "health check", "прогон здоровья", "health", "ревизия кода",
  "чистка веток", "аудит заглушек", "дрейф доков", "аудит зависимостей",
  "проверь здоровье проекта", "code health". Также когда пользователь говорит
  «ты программист 5» / «ты P5».
model: claude-sonnet-4-6
allowed-tools: Bash Read Edit Grep Glob
---

# Lumen Health Check — ревизия здоровья кодовой базы (роль P5)

$ARGUMENTS — таргет свипа. Допустимо: `full` (по умолчанию), `clippy`, `stubs`,
`branches`, `docs`, `deps`, `dupes`. Если не передан — выполни `full`.

**Перед любым cargo** (Windows + Git Bash):
```bash
export PATH="$HOME/.cargo/bin:$PATH"
```

Принцип роли: **аудит + безопасная механическая чистка + заведение задач.**
Крупный рефакторинг, меняющий API/поведение, НЕ делать — оформить пунктом в
`docs/state/STATUS-P1.md`/`docs/state/STATUS-P2.md`/`docs/state/STATUS-P4.md` или строкой `OPEN` в `docs/state/BUGS.md`.

---

## target: `clippy`

Единственное санкционированное использование `--workspace` (P5-исключение из
правила «всегда -p»). Полный свип ловит конфликты, которые per-crate проверки
скрывают после мержа нескольких сессий.

```bash
cargo clippy --workspace --all-targets -- -D warnings
```

Отчёт: только `error[...]` блоки (message + file:line + help). `warning[...]`
блоки пропустить. Тривиальные фиксы (неиспользованный импорт, лишний `&`) в
**своём** крейте можно сделать сразу; всё остальное — задача владельцу крейта.

Тем же заходом — **крейты, выпавшие из проектных правил**. Правила яруса 0 живут
в `[workspace.lints]` корневого `Cargo.toml` и действуют только на тех членов,
чей `Cargo.toml` содержит `[lints] workspace = true`; без этой секции крейт молча
не проверяется, а сборка остаётся зелёной (`docs/how-to-work/lint-policy.md` §3):

```bash
for f in crates/*/Cargo.toml crates/engine/*/Cargo.toml; do
  grep -q '^\[lints\]' "$f" || echo "БЕЗ [lints]: $f"
done
```

Ожидаемый вывод — пусто. `workspace-hack/Cargo.toml` в проверку не входит:
генерируется `cargo-hakari`, кода не содержит.

---

## target: `stubs`

Аудит заглушек и висящих хэндофов.

```bash
grep -rn "todo!()\|unimplemented!()\|unreachable!()" crates/ --include=*.rs
grep -rn "// CSS:" crates/ --include=*.rs
grep "OPEN" docs/state/BUGS.md
```

- `todo!()`/`unimplemented!()` в production-коде — потенциальная паника. Каждую
  оценить: ожидаемая заглушка (стаб для P4) или забытый хвост → задача владельцу.
- `// CSS:` — хэндоф для P4. Сверь со `docs/state/STATUS-P4.md`: есть ли там указатель
  `crates/...:line` на этот хэндоф. Висящий комментарий без указателя → добавить указатель в P4.
- `OPEN` в docs/state/BUGS.md — напомнить, что висит на P3.

---

## target: `branches`

Чистка веток и worktree. **Только безопасные удаления.**

```bash
git branch --merged main          # влиты в main — безопасно удалять
git branch -vv | grep ': gone]'   # upstream удалён
git worktree list                 # осиротевшие / зомби-worktree
bash scripts/worktree-pool.sh gc  # каталоги в .claude/worktrees/, которых git не знает
```

`git worktree list` не видит пустые каталоги без регистрации (остаются после
неудачного `worktree remove` на Windows) — их находит только `gc`.
`gc --fix` убирает их и делает `git worktree prune`; ad-hoc worktree с невлитыми
коммитами и слоты с влитой веткой он лишь перечисляет.

Безопасная чистка (делать сразу, в своём worktree/коммите):
```bash
git worktree prune                              # убрать записи о пропавших worktree
git branch -d <влитая-ветка>                    # ТОЛЬКО для --merged
git worktree remove .claude/worktrees/<name>    # для пустых/завершённых
```

**Запрещено:** `git branch -D` (force) для невлитых веток, удаление чужих
активных worktree. Если worktree чужой и непустой — оставить, сообщить пользователю.
Зомби-worktree (path не совпадает с веткой) — см. `docs/how-to-work/git-workflow.md` §Never leave a worktree on `main`,
не форсить.

---

## target: `docs`

Дрейф автогенерируемых доков и статус-маркеров.

```bash
python scripts/gen_symbols.py     # ~2 с; файл gitignored, коммитить нечего
python scripts/gen_roadmap.py     # ~0.5 с; перезаписывает карты локально — не коммитить
```

- `SYMBOLS.md` **не версионируется** с 2026-08-31 — дрейфовать ему негде, и
  отдельный коммит `chore: регенерировать SYMBOLS.md` больше не нужен.
  `docs/roadmap-*.html` версионируются (рукописные вьюверы); с 2026-12-03 их данные
  обновляет робот `Roadmap maps` после каждого вливания, сессии их не коммитят.
  Отставание больше не норма: карта старше последнего изменения `docs/state/`
  значит, что робот не отработал — смотри `gh run list --workflow roadmap-maps.yml`.
  После локального прогона верни файлы:
  `git checkout -- docs/roadmap-B-twotrees.html docs/roadmap-svg-cleaves.html`.
  Проверяем, что оба генератора отрабатывают без ошибки (то же делает джоб
  `doc-drift` в CI) и что дерево не обрезано:
  `grep -c '"id":' docs/roadmap-B-twotrees.html` — резкое падение числа значит,
  что строку таблицы в `docs/state/ROADMAP.md` разорвали переносом.
- Сверь статус-маркеры в `docs/plan/lumen-plan.md` (✅🟡⬜) с реальностью кода для недавно
  закрытых задач (по `git log --oneline -20`). Расхождение → поправить маркер.
- Проверь, что указатели в `docs/state/STATUS-PN.md` не ведут на уже завершённые задачи
  (статус `done` в `docs/state/ROADMAP.md` / `FIXED` в `docs/state/BUGS.md` / влитая ветка `p<N>-…`) —
  такой указатель надо удалить.

---

## target: `deps`

Аудит зависимостей (политика «No new dep without justification», CLAUDE.md).

```bash
cargo tree -d                     # дублирующиеся версии одной крейт-зависимости
```

- Дубли версий — кандидат на унификацию (задача, не правка P5).
- Сверь свежие `[dependencies]` в `git log -p -- '**/Cargo.toml'` (последние
  коммиты): есть ли в теле коммита «Why this dependency: …». Нет — отметить как
  нарушение политики, сообщить пользователю.

---

## target: `dupes`

Поиск дублирования от параллельных сессий (P1/P2/P4 трогают пересекающиеся файлы).
Дорогой свип — в `full` не входит, только по запросу.

- `ComputedStyle` (lumen-layout/src/style.rs): поля с похожим смыслом, добавленные
  разными сессиями. Грепни родственные имена:
  ```bash
  grep -n "pub " crates/engine/layout/src/style.rs | grep -iE "<тема>"
  ```
- Похожие функции в `box_tree.rs` / `display_list.rs`, реализованные дважды.
- Находки оформи пунктом «рефакторинг: объединить X и Y» в `docs/state/STATUS-P1.md`/`P2.md`.
  P5 не сливает поля сам — это меняет поведение, делает владелец.

---

## target: `full` (по умолчанию)

Запусти по очереди: `clippy` → `stubs` → `branches` → `docs` → `deps`.
`dupes` НЕ включать (дорогой, по отдельному запросу).

Выдай **единый сводный отчёт**:

```
## Health check <YYYY-MM-DD>

### clippy        <OK | N ошибок>
### stubs         <N todo!, M висящих // CSS!, K OPEN-багов>
### branches      <N влитых к удалению, M зомби-worktree>
### docs          <check_doc_links: новые битые? | дрейф маркеров: …>
### deps          <дубли версий: … | недокументированные deps: …>

### Сделано безопасно
- <удалённые ветки, тривиальные clippy-фиксы>

### Заведено задач
- docs/state/BUGS.md: BUG-NNN …
- docs/state/STATUS-PN.md: указатель `docs/state/ROADMAP.md:NN` / `file:line` …
- docs/state/STATUS-P4.md: указатель `crates/...:line` …
```

После отчёта спроси пользователя, какие из заведённых задач оформлять/чинить
дальше — сам крупный рефакторинг не начинай.

---

## Границы (важно)

- **НЕ** пиши фичи (P1/P2), **НЕ** чини визуальные баги (P3), **НЕ** реализуй
  CSS-свойства (P4). P5 = гигиена.
- Код правь только в своём крейте и только тривиальный clippy-фикс. Всё, что
  меняет API/поведение — задача владельцу.
- Удаляй только `--merged` ветки. Никакого force.
- Коммиты — в worktree `.claude/worktrees/p5-*`, ветка `p5-health-<дата>`.
