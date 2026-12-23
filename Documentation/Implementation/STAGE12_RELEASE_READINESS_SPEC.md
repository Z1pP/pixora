# Stage 12 — Release readiness polish: single-instance native window + оценка готовности

> **Статус:** реализовано (ветка `feature/stage12-release-readiness`).
> **База:** Stage 11 (`main`, `29a6e2f`). **Связанные:** `P10_PLAN.md` (единый экземпляр — последующая полировка), `PRODUCT_READINESS_ASSESSMENT.md`, `STAGE12_RELEASE_READINESS_REPORT.md`.

## 1. Цель и границы

Закрыть отмеченное в P10 ограничение «единый экземпляр — последующая полировка», обновить упаковочные скрипты и зафиксировать честную оценку готовности продукта перед следующим релизным циклом.

- **Single-instance native:** `pixora-desktop-native` по умолчанию захватывает per-user OS advisory lock на файл; второй запуск печатает `Pixora Desktop is already running.` и завершается успешно, не открывая окно/сервер. Lock автоматически освобождается ОС при выходе/падении процесса (stale-lock не блокирует запуск).
- **CLI/env:** флаг `--allow-multiple` отключает lock; каталог lock-файла по умолчанию `<temp>/pixora-desktop`, override через `PIXORA_DESKTOP_SINGLE_INSTANCE_DIR` (изолированные профили/тесты).
- **Упаковка:** `scripts/package.ps1`/`package.sh` копируют в бандл `PRODUCT_READINESS_ASSESSMENT.md`; `P9_RELEASE_GUIDE.md` отражает состав бандла, флаг `--allow-multiple` и Stage 12.
- **Оценка готовности:** документ `PRODUCT_READINESS_ASSESSMENT.md` с матрицей готовности, блокерами GA, ограничениями и планом.

**Нецели:** инсталлятор/подпись, браузерный E2E, PNG 16-bit/Adam7, GIF dither/diff, фоновые задачи экспорта — перечислены как GA-блокеры/следующие шаги в оценке; изменение Application API/MCP-каталога/форматов.

## 2. Реализация single-instance

- `crates/pixora-desktop/src/single_instance.rs` (new):
  - `SingleInstanceLock::try_acquire(dir, file_name) -> io::Result<Option<Self>>` — `create_dir_all`, открытие lock-файла `read+write+create`, `File::try_lock()` (stable Rust ≥1.89): `Ok(())` → lock захвачен, `TryLockError::WouldBlock` → `Ok(None)`, прочие ошибки → `Err`;
  - `try_acquire_native()` — `default_dir()` (`PIXORA_DESKTOP_SINGLE_INSTANCE_DIR` или `<temp>/pixora-desktop`) + `pixora-desktop-native.lock`;
  - `write_pid(pid)` — best-effort pid в lock-файл для диагностики; `path()`; `Drop` вызывает `unlock()`; lock-файл не удаляется (безопасно: ОС снимает lock при завершении процесса).
  - Unit-тесты (2): второй захват блокируется до drop первого и успешен после (stale-файл не мешает); `write_pid` перезаписывает pid, разные имена файлов независимы.
- `crates/pixora-adapter-native/src/main.rs`:
  - `Cli.single_instance: bool = true`; `--allow-multiple` (без значения) выставляет `false`; inline-значение отклоняется;
  - в `run()` lock захватывается до создания `DesktopApp`/сервера/окна и удерживается до конца `run()`; занятость → stderr `pixora-desktop-native: Pixora Desktop is already running.` и `Ok(())` (exit 0); ошибка файловой системы → ошибка запуска (exit 2);
  - usage/help дополнен флагом, поведением single-instance и env override; unit-тест `cli_parses_loopback_defaults_and_version_help` расширен проверками `--allow-multiple`.
- `crates/pixora-desktop/src/lib.rs`: `pub mod single_instance; pub use single_instance::SingleInstanceLock;`.

## 3. Тесты и критерии приёмки

- `pixora-desktop` unit-тесты `single_instance::tests` (2) — lock/unlock/stale-safe/write-pid/независимые имена.
- `pixora-adapter-native` unit-тест CLI: default single-instance включён, `--allow-multiple` выключает, inline-значение отклоняется.
- Существующие тесты `pixora-desktop`/`pixora-adapter-native`/всего workspace зелёные; `scripts/check.ps1` — fmt/clippy `-D warnings`/tests `--locked`/doc; archtests 12/12; новых зависимостей/`unsafe` нет (используется std `File::try_lock`).
- `scripts/package.ps1`/`package.sh` включают `PRODUCT_READINESS_ASSESSMENT.md` (проверяется статически/через состав бандла).
- `PRODUCT_READINESS_ASSESSMENT.md`: вердикт (RC/Beta, ~7.7/10), матрица по 10 направлениям, закрытые Stages 1–12, 4 GA-блокера, post-GA план, вывод «можно/нельзя сейчас».

## 4. Открытые вопросы

Нет. Принятые решения: single-instance только для `pixora-desktop-native` (browser-режим `pixora-desktop` можно запускать параллельно); второй запуск завершается кодом 0 после сообщения в stderr; lock-файл не удаляется (stale-safe за счёт ОС); readiness-оценка — внутренняя, без внешних UX-исследований.
