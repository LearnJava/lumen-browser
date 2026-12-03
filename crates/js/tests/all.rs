//! Single consolidated integration-test binary for lumen-js (BT-1 pattern).
//! See `cases/mod.rs` for rationale and the per-test submodules.

// `panic!` — штатный способ провалить тест. Исключение `allow-panic-in-tests`
// из clippy.toml сюда не достаёт: оно освобождает только тело `#[test]`-функции,
// а не хелперы тестового крейта. Подробности — docs/how-to-work/lint-policy.md §10.
#![allow(clippy::panic, clippy::unwrap_used)]

mod cases;
