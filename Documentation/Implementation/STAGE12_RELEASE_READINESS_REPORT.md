# Stage 12 — Release readiness polish: single-instance native window + оценка готовности: отчёт

> **Статус:** реализовано, проверено локально; PR `feature/stage12-release-readiness`.
> **Спецификация:** [`STAGE12_RELEASE_READINESS_SPEC.md`](STAGE12_RELEASE_READINESS_SPEC.md). **Оценка готовности:** [`PRODUCT_READINESS_ASSESSMENT.md`](PRODUCT_READINESS_ASSESSMENT.md).

## 1. Итог

- **Single-instance для `pixora-desktop-native`:** новый модуль `pixora-desktop::single_instance` (`SingleInstanceLock`) на std `File::try_lock()` (advisory lock ОС, stale-safe, без `unsafe`/внешних зависимостей). Нативный лаунчер по умолчанию удерживает per-user lock на всё время работы; второй запуск печатает `Pixora Desktop is already running.` и выходит с кодом 0. Флаг `--allow-multiple` отключает lock; каталог переопределяется `PIXORA_DESKTOP_SINGLE_INSTANCE_DIR`.
- **Упаковка:** `scripts/package.ps1` и `scripts/package.sh` включают `PRODUCT_READINESS_ASSESSMENT.md` в бандл; `P9_RELEASE_GUIDE.md` обновлён (состав бандла, single-instance/`--allow-multiple`, Stage 12).
- **Оценка готовности продукта:** [`PRODUCT_READINESS_ASSESSMENT.md`](PRODUCT_READINESS_ASSESSMENT.md) — вердикт **Release Candidate/Beta (~7.7/10)**, матрица по 10 направлениям, закрытые post-1.0 Stages 1–12, 4 GA-блокера (пересборка/верификация бандла, автоматизированный браузерный/WebView E2E и native runtime на Linux/macOS, подпись и ОС-инсталлятор, PNG 16-bit/Adam7 + GIF dither/diff), post-GA план и вывод по использованию.
- **Совместимость:** Application API, MCP-каталог (68 инструментов, 126 операций, 9 шаблонов, 8 промптов), форматы `.pixora`/PNG/ASE/GIF, SPA и web-shell не менялись; новых зависимостей/`unsafe` нет.

## 2. Файлы

- `crates/pixora-desktop/src/single_instance.rs` (новый): `SingleInstanceLock` (`try_acquire`, `try_acquire_native`, `default_dir`, `write_pid`, `path`, `Drop`), константы env/имени файла, 2 unit-теста.
- `crates/pixora-desktop/src/lib.rs`: модуль + реэкспорт `SingleInstanceLock`.
- `crates/pixora-adapter-native/src/main.rs`: `--allow-multiple`/`Cli.single_instance`, захват lock в `run()` до `DesktopApp`/сервера/окна, сообщение второго запуска, usage/help, проверки парсинга в unit-тесте.
- `scripts/package.ps1`, `scripts/package.sh`: копирование `PRODUCT_READINESS_ASSESSMENT.md` в бандл.
- Документация: `PRODUCT_READINESS_ASSESSMENT.md`, `STAGE12_RELEASE_READINESS_SPEC.md`, этот отчёт, `Documentation/Implementation/README.md`, `README.md`, `P9_RELEASE_GUIDE.md`, `P10_PLAN.md` (заметка о закрытии single-instance).

## 3. Проверки

- `scripts/check.ps1` — **All checks passed** (fmt, clippy `-D warnings`, `cargo test --workspace --all-targets --locked`, doc).
- `cargo test`: **542 passed, 0 failed, 10 ignored** (86 сьютов; Stage 11: 540 passed / 10 ignored / 86 сьютов: +2 unit-теста в `pixora-desktop::single_instance`; существующий CLI-тест `pixora-adapter-native` расширен проверками `--allow-multiple`); archtests **12/12**.
- `pixora-adapter-native` unit-тесты: 5 passed; CLI `--allow-multiple`/inline-ошибка проверены.
- Упаковочные скрипты обновлены и проверены статически; полная пересборка `dist/` не входит в PR и указана как GA-блокер №1 в оценке готовности (предсобранный `dist/` от 20.12.2026 устарел относительно Stages 4–12).

## 4. Ограничения

- Single-instance не выполняет фокусировку/активацию уже запущенного окна (второй процесс просто завершается); фокус существующего окна — последующая UX-полировка, требует платформенных API.
- Lock общий на пользователя (не на workspace): два окна для разных workspace требуют `--allow-multiple` или отдельного `PIXORA_DESKTOP_SINGLE_INSTANCE_DIR`.
- Оценка готовности — внутренняя (код/тесты/док/ручные прогоны), без внешних бета-тестов и юзабилити-исследований.
- Остальные ограничения Stages 9–11/P10/P9/P6/P7 сохраняются; GA-блокеры перечислены в `PRODUCT_READINESS_ASSESSMENT.md` §4.
