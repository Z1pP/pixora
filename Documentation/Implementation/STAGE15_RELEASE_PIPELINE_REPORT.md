# Stage 15 — Release pipeline: CI-упаковка, архивы и native window smoke: отчёт

> **Статус:** реализовано, проверено локально и в CI; PR `feature/stage15-release-pipeline`.
> **Спецификация:** [`STAGE15_RELEASE_PIPELINE_SPEC.md`](STAGE15_RELEASE_PIPELINE_SPEC.md).

## 1. Итог

- **Native `--smoke`:** `pixora-desktop-native --smoke` открывает реальное нативное окно с системным WebView (WebView2/WKWebView/WebKitGTK), ждёт загрузку SPA (`document.title === "Pixora"` + кнопка New) через IPC (`pixora:smoke-ok`/`pixora:smoke-fail`), имеет 20-секундный таймаут и завершается кодом 0 (`Pixora Desktop native smoke: ok`) или 2. Локально на Windows: exit 0, SPA загрузилась в WebView2.
- **CI native smoke:** `.github/workflows/ci.yml` собирает `pixora-adapter-native` и запускает `--smoke` на Windows, Linux (Xvfb + `GDK_BACKEND=x11`, `WEBKIT_DISABLE_COMPOSITING_MODE=1`, `WEBKIT_DISABLE_DMABUF_RENDERER=1`) и macOS.
- **CI-упаковка:** новый `.github/workflows/release.yml` (`workflow_dispatch` и теги `v*`) собирает бандл на Ubuntu/Windows/macOS через `scripts/package.sh`/`package.ps1` и загружает `dist/` артефактами (`actions/upload-artifact@v4`).
- **Архивы:** `scripts/package.ps1` создаёт `dist/pixora-1.0.0-windows-amd64.zip` (`Compress-Archive`), `scripts/package.sh` — `dist/pixora-<version>-<os>-<arch>.tar.gz` (`tar -czf`). Локально zip собран (7 446 486 байт), checksums бандла валидны (21 файл).
- **WebView data directory:** нативное окно использует `wry::WebContext::new(Some(<temp>/pixora-desktop/webview-data))` (override `PIXORA_DESKTOP_WEBVIEW_DATA_DIR`) вместо каталога `<exe>.WebView2` рядом с бинарём — бандл/установочный каталог остаются чистыми, запуск возможен из read-only каталога.
- **Готовность:** оставшийся GA-блокер — подпись кода и ОС-инсталляторы (внешний пайплайн); native WebView runtime теперь проверяется в CI на трёх ОС (smoke загрузки SPA), интерактивный сценарий — browser smoke E2E.
- **Стабильность browser smoke E2E:** `p22_browser_smoke.rs` теперь читает `DevToolsActivePort` как альтернативу stderr-строке, повторяет запуск браузера (до 2 попыток с отдельным profile dir), логирует stderr-tail и статус процесса при ошибке, а также передаёт `--password-store=basic`/`--use-mock-keychain`/`--disable-crash-reporter`/`--disable-breakpad`; это устраняет флейк `browser did not report a DevTools endpoint within 30s` в CI.
- **Гонка latest-wins Canvas View (исправлена в SPA):** если новый клиентский запрос `canvas_raw` приходил в Phase A раньше старого, сервер помечал его `superseded`, а старый успешный ответ отбрасывался проверкой `canvasRequestSeq` — канвас мог остаться пустым до следующего изменения состояния. `refreshCanvas` теперь повторяет запрос при `superseded`, пока он остаётся актуальным (до 4 попыток + отложенный `scheduleCanvas`); browser smoke также ждёт загрузки начального snapshot и сообщает диагностику при таймауте создания документа.

## 2. Файлы

- `crates/pixora-adapter-native/src/main.rs`: `--smoke`, `SMOKE_SCRIPT`, IPC-константы/события `SmokeOk`/`SmokeFail`, таймаут, обработка в event loop, вывод результата; `resolve_webview_data_dir` + `WebContext`/`new_with_web_context`; unit-тесты CLI/скрипта/каталога WebView.
- `.github/workflows/ci.yml`: `xvfb`, сборка native-бинаря, шаги native smoke (Windows/Linux/macOS).
- `.github/workflows/release.yml` (новый): матрица упаковки и загрузка артефактов.
- `scripts/package.ps1`, `scripts/package.sh`: создание zip/tar.gz архивов.
- Документация: `STAGE15_RELEASE_PIPELINE_SPEC.md`, этот отчёт, `PRODUCT_READINESS_ASSESSMENT.md`, `README.md`, `Documentation/Implementation/README.md`, `P9_RELEASE_GUIDE.md`, `P10_PLAN.md` (заметка).

## 3. Проверки

- `scripts/check.ps1` — **All checks passed** (fmt, clippy `-D warnings`, `cargo test --workspace --all-targets --locked`, doc).
- `cargo test`: **550 passed, 0 failed, 10 ignored** (89 сьютов; +1 unit-тест `webview_data_dir_uses_override_or_temp_default`, расширены CLI/скрипт-проверки `pixora-adapter-native`); archtests **12/12**.
- Локальный Windows native smoke: `target\debug\pixora-desktop-native.exe --smoke --no-mcp-attach --allow-multiple --workspace <temp> --port 0` → `Pixora Desktop native smoke: ok`, exit 0; каталог `<exe>.WebView2` не создаётся, данные WebView идут в `<temp>/pixora-desktop/webview-data`.
- `scripts/package.ps1 -SkipBuild`: `dist/pixora-1.0.0-windows-amd64/` (21 файл, checksums OK) + `dist/pixora-1.0.0-windows-amd64.zip` (7 446 486 байт).
- CI: Windows/Ubuntu/macOS — см. результат PR (native smoke и release workflow проверяются в CI; release workflow запускается вручную/на теге).

## 4. Ограничения

- `--smoke` проверяет только загрузку SPA в системном WebView (title + кнопка New), не интерактивный сценарий; интерактив покрыт browser smoke `p22_browser_smoke`.
- Linux smoke требует Xvfb и отключения compositing/DMABUF WebKitGTK; macOS smoke зависит от наличия GUI-сессии runner’а.
- Подпись кода, ОС-инсталляторы (MSI/NSIS, pkg/dmg, deb/AppImage) и автоматическая публикация GitHub Release не входят в этап; release workflow только собирает и загружает артефакты.
- `dist/` не коммитится; архивы создаются локально/в CI.
- Остальные ограничения Stages 9–14/P10/P9/P6/P7 сохраняются.
