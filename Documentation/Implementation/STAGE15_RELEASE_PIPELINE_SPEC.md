# Stage 15 — Release pipeline: CI-упаковка, архивы бандла и native window smoke

> **Статус:** реализовано (ветка `feature/stage15-release-pipeline`).
> **База:** Stage 14 (`main`, `3b31c17`). **Связанные:** `PRODUCT_READINESS_ASSESSMENT.md`, `P9_RELEASE_GUIDE.md`, `STAGE15_RELEASE_PIPELINE_REPORT.md`.

## 1. Цель и границы

Закрыть оставшиеся релизно-инженерные пробелы после Stage 14:

1. **CI-упаковка:** workflow `.github/workflows/release.yml` (workflow_dispatch и теги `v*`) собирает release-бандл на Ubuntu/Windows/macOS через `scripts/package.sh`/`package.ps1` и загружает `dist/` как артефакты.
2. **Архивы бандла:** `scripts/package.ps1` создаёт `dist/pixora-<version>-windows-<arch>.zip` (`Compress-Archive`), `scripts/package.sh` — `dist/pixora-<version>-<os>-<arch>.tar.gz` (`tar -czf`).
3. **Native window smoke:** режим `pixora-desktop-native --smoke` открывает реальное нативное окно с системным WebView, ждёт загрузку встроенной SPA (title `Pixora` + кнопка New) через IPC-сообщения и завершается с кодом 0/2; CI запускает его на Windows, Linux (Xvfb + WebKitGTK env) и macOS.

**Нецели:** подпись кода и ОС-инсталляторы (внешний пайплайн/сертификаты); полноценный интерактивный native E2E (интерактивный сценарий покрыт browser smoke `p22_browser_smoke`); автоматическое создание GitHub Release/загрузка в магазины; новые зависимости/`unsafe`.

## 2. Native `--smoke`

- CLI: флаг `--smoke` (без значения; inline-значение отклоняется), `Cli.smoke: bool`; usage/help дополнен.
- После создания окна и WebView в smoke-режиме:
  - выполняется `SMOKE_SCRIPT`: асинхронно (до 15 с, шаг 100 мс) проверяет `document.title === "Pixora"` и наличие `[data-action="dialog-new"]`; при успехе `window.ipc.postMessage("pixora:smoke-ok")`, при таймауте — `"pixora:smoke-fail"`;
  - IPC handler маршрутизирует `pixora:smoke-ok` → `NativeEvent::SmokeOk`, `pixora:smoke-fail` → `NativeEvent::SmokeFail` (закрытие — как раньше);
  - фоновый поток через `SMOKE_TIMEOUT_SECS = 20` отправляет `SmokeFail` (страховка от зависания);
  - event loop: `SmokeOk` → `smoke_ok=true`, `Exit`; `SmokeFail`/`CloseRequested` в smoke-режиме → `smoke_failed=true`, `Exit`; обычный `CloseRequested` вне smoke-режима сохраняет подтверждение несохранённых документов;
  - после остановки сервера: успех → stdout `Pixora Desktop native smoke: ok`, exit 0; иначе ошибка `native window smoke check failed (SPA did not load or timed out)` → exit 2.
- В smoke-режиме single-instance lock остаётся активным (CI передаёт `--allow-multiple` для изоляции/повторных запусков); recovery journal/workspace/attach работают как обычно (CI передаёт `--no-mcp-attach`).
- **WebView data directory:** `wry::WebContext::new(Some(dir))` + `WebViewBuilder::new_with_web_context`; каталог по умолчанию `<temp>/pixora-desktop/webview-data` (override `PIXORA_DESKTOP_WEBVIEW_DATA_DIR`), создаётся до окна; WebView2 больше не создаёт `<exe>.WebView2` рядом с бинарём (важно для read-only установки и чистоты бандла).

## 3. CI

- `.github/workflows/ci.yml`:
  - Linux apt-пакетам добавлен `xvfb`;
  - новый шаг `cargo build --locked -p pixora-adapter-native`;
  - `Native window smoke (Windows)`: `target\debug\pixora-desktop-native.exe --smoke --no-mcp-attach --allow-multiple --workspace <RUNNER_TEMP>/pixora-native-smoke --port 0`;
  - `Native window smoke (Linux, Xvfb)`: `GDK_BACKEND=x11`, `WEBKIT_DISABLE_COMPOSITING_MODE=1`, `WEBKIT_DISABLE_DMABUF_RENDERER=1`, `xvfb-run -a ./target/debug/pixora-desktop-native --smoke ...`;
  - `Native window smoke (macOS)`: прямой запуск debug-бинаря с `--smoke`.
- `.github/workflows/release.yml`:
  - триггеры `workflow_dispatch` и `push.tags: ["v*"]`;
  - matrix `ubuntu-latest`, `windows-latest`, `macos-latest`; checkout, Rust toolchain, cargo cache, Linux WebKit/GTK deps;
  - Windows: `./scripts/package.ps1`; Unix: `bash ./scripts/package.sh`;
  - `actions/upload-artifact@v4` (`name: pixora-${{ matrix.os }}`, `path: dist/`, `if-no-files-found: error`).

## 4. Упаковка и архивы

- `scripts/package.ps1`: после `SHA256SUMS.txt` создаёт `dist/pixora-<version>-windows-<arch>.zip` (`Compress-Archive -Force`), печатает `Archive: ...`.
- `scripts/package.sh`: после checksums создаёт `dist/pixora-<version>-<os>-<arch>.tar.gz` (`tar -czf -C "$OUT_DIR" <bundle>`), печатает `Archive: ...`.
- Состав бандла: 21 файл (3 бинаря, лицензии, README, P8/P9 guide, P9 report, IADR-0010/0011/0012, P10 plan, readiness, Stage 12/13/14/15 docs, `SHA256SUMS.txt`).

## 5. Тесты и критерии приёмки

- `pixora-adapter-native` unit-тесты (6): парсинг `--smoke`/inline-ошибка, наличие `SMOKE_SCRIPT`/IPC-констант, `resolve_webview_data_dir` (override/пустой/None), существующие проверки CLI/иконки/навигации.
- Локальный Windows smoke: `target\debug\pixora-desktop-native.exe --smoke --no-mcp-attach --allow-multiple --workspace <temp> --port 0` → stdout `Pixora Desktop native smoke: ok`, exit 0.
- CI: шаги native smoke на Windows/Ubuntu (Xvfb)/macOS; browser smoke `p22_browser_smoke` продолжает работать (graceful skip без Chromium).
- `scripts/package.ps1 -SkipBuild` создаёт zip-архив; `scripts/package.sh` (проверяется в CI на Ubuntu/macOS) создаёт tar.gz; checksums внутри бандла валидны.
- `scripts/check.ps1` — fmt/clippy `-D warnings`/tests `--locked`/doc; archtests 12/12; новых зависимостей/`unsafe` нет.

## 6. Открытые вопросы

Нет. Принятые решения: `--smoke` — отдельный CLI-флаг (не меняет обычный запуск); smoke проверяет загрузку SPA в системном WebView, интерактивный сценарий остаётся за browser smoke; Linux CI использует Xvfb и отключает compositing/DMABUF WebKitGTK; macOS smoke выполняется напрямую (при отсутствии GUI-сессии шаг может быть скорректирован в CI); подпись/инсталляторы остаются внешним пайплайном.
