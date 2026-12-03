#!/usr/bin/env bash
# Запускает `cargo test` только для затронутых (относительно базовой ветки)
# крейтов + их транзитивных обратных зависимостей, а не для всего workspace.
#
# Когда: строка матрицы гейтов для правок с изменением публичного API или
# нескольких крейтов (docs/how-to-work/commands.md §Gate discipline). Для одного крейта без
# pub-изменений хватает его собственных тестов: у зависимых нечему ломаться.
# Вместо `cargo test --workspace`: на 22 крейта это ~110 отдельных линковок
# тест-бинарей (~30 мин). Замеры и обоснование — память
# project_build_test_perf_findings.
#
# Использование:  bash scripts/scoped-test.sh [base-ref]   (по умолчанию base = main)
#
# Ограничение: lumen-driver зависит почти от всего, поэтому почти любая правка
# втягивает его тесты. Потолок «64 отдельных тест-бинаря» снят задачей BT-1
# (2026-06-21): driver-тесты консолидированы в один бинарь tests/all.rs
# (линковка 1м50с → 7.6с). Этот скрипт по-прежнему полезен, чтобы не тянуть
# несвязанные крейты.

export PATH="/c/Users/konstantin/.cargo/bin:$PATH"
cd "$(git rev-parse --show-toplevel)" || exit 1

base="${1:-main}"

# имя пакета из каталога с Cargo.toml; пусто/отказ — если манифест объявляет
# собственный [workspace]: такой крейт не член workspace Lumen (rmcp-spike,
# ADR-038 — спайк живёт со своим CARGO_TARGET_DIR), и `cargo test -p` его не
# берёт («package ID specification did not match any packages»). Текстовый
# grep замыкания иначе ловит даже упоминание имени в комментарии (ловилось на
# rmcp-spike: «Полный lumen-driver в спайк не берём»).
pkg_name() {
  grep -q '^\[workspace\]' "$1/Cargo.toml" && return 1
  sed -n 's/^name *= *"\(.*\)".*/\1/p' "$1/Cargo.toml" | head -1
}

# 1. затронутые пакеты: коммиты ветки относительно base + рабочее дерево + индекс
changed=$( { git diff --name-only "$base"...HEAD 2>/dev/null
             git diff --name-only
             git diff --name-only --cached; } | sort -u )

pkgs=""
for f in $changed; do
  d=$(dirname "$f")
  while [ "$d" != "." ] && [ ! -f "$d/Cargo.toml" ]; do d=$(dirname "$d"); done
  [ -f "$d/Cargo.toml" ] || continue
  # Только члены основного workspace (`members` в корневом Cargo.toml — это
  # crates/** плюс workspace-hack). У `fuzz/` собственный пустой [workspace],
  # так что правка в fuzz/** давала `-p lumen-fuzz` и весь гейт падал на
  # «package ID specification did not match any packages», не запустив ни
  # одного теста (поймано на фиксе BUG-787, 2026-08-20).
  case "$d" in
    crates/*|workspace-hack) : ;;
    *) continue ;;
  esac
  # Свой `[workspace]` в Cargo.toml — сознательно вне основного workspace
  # (fuzz/-урок BUG-787; вендорный crates/mcp/spike-rmcp из MCP-STD-S0):
  # `-p` по такому имени валит весь гейт.
  grep -q "^\[workspace\]" "$d/Cargo.toml" && continue
  name=$(pkg_name "$d")
  [ -n "$name" ] && pkgs="$pkgs $name"
done
pkgs=$(printf '%s\n' $pkgs | sed '/^$/d' | sort -u)

if [ -z "$(printf '%s' "$pkgs" | tr -d '[:space:]')" ]; then
  echo "Изменённых крейтов нет (правки только в доках/конфигах) — тесты не нужны."
  exit 0
fi

# 2. транзитивное замыкание обратных зависимостей (кто зависит от затронутых)
all="$pkgs"
frontier="$pkgs"
while [ -n "$(printf '%s' "$frontier" | tr -d '[:space:]')" ]; do
  new=""
  for p in $frontier; do
    for m in $(grep -rlE "(^|[^A-Za-z0-9_-])$p([^A-Za-z0-9_-]|\$)" crates --include=Cargo.toml 2>/dev/null); do
      # Тот же фильтр нечленов, что в первом цикле выше.
      grep -q "^\[workspace\]" "$m" && continue
      name=$(pkg_name "$(dirname "$m")")
      [ -n "$name" ] || continue
      case " $all " in
        *" $name "*) : ;;
        *) new="$new $name"; all="$all $name" ;;
      esac
    done
  done
  frontier="$new"
done
all=$(printf '%s\n' $all | sed '/^$/d' | sort -u)

args=""
for p in $all; do args="$args -p $p"; done

echo "Затронуто:  $(printf '%s ' $pkgs)"
echo "Тестирую (затронутые + обратные зависимости):"
printf '  %s\n' $all
echo "+ cargo test$args --no-fail-fast"
exec cargo test $args --no-fail-fast
