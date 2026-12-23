# Stage 14 — Release readiness: версия 1.0.0, автоматизированный browser smoke E2E и верификация бандла

> **Статус:** реализовано (ветка `feature/stage14-release-e2e`).
> **База:** Stage 13 (`main`, `e7fe3e6`). **Связанные:** `PRODUCT_READINESS_ASSESSMENT.md`, `P9_RELEASE_GUIDE.md`, `STAGE14_RELEASE_E2E_REPORT.md`.

## 1. Цель и границы

Закрыть/продвинуть оставшиеся GA-блокеры из оценки готовности:

1. **Версионирование:** привести версию workspace-крейтов и бинарей к продуктовой `1.0.0` (ранее `0.1.0` при документации «Pixora 1.0»), убрать хардкод версии в тестах MCP.
2. **Автоматизированный browser smoke E2E:** dependency-free тест, который запускает установленный Chromium (Edge/Chrome/Chromium) в headless-режиме против реального loopback web-shell Desktop, управляет SPA через Chrome DevTools Protocol (сырой WebSocket, без внешних крейтов) и проверяет создание документа, рисование на canvas, сохранение и экспорт PNG.
3. **Пересборка и верификация релизного бандла:** собрать release-бинари `1.0.0`, пересобрать `dist/pixora-1.0.0-windows-amd64/`, проверить `SHA256SUMS.txt`, версии и HTTP-smoke release-бинаря; включить в бандл отчёты Stage 12/13.

**Нецели:** подпись кода и ОС-инсталляторы (внешний релизный пайплайн); запуск системного WebView (WebView2/WKWebView/WebKitGTK) в CI; автоматизация macOS runner’а; новые внешние зависимости/`unsafe` (тест использует только `std` и существующие dev-dependencies).

## 2. Версия 1.0.0

- `Cargo.toml`: `[workspace.package] version = "1.0.0"`; `Cargo.lock` обновлён для всех workspace-крейтов (`pixora-* 1.0.0`).
- Хардкод `"0.1.0"` в MCP-тестах заменён на `env!("CARGO_PKG_VERSION")`: `crates/pixora-mcp/src/attached.rs` (mock discovery), `tests/p4_stdio.rs` (`serverInfo.version`, `--version`), `tests/p9_attached.rs` (mock discovery).
- README/руководство по релизу используют `dist/pixora-1.0.0-<os>-<arch>/`; исторические отчёты P4/P8/P9/IADR сохраняют значения своих этапов.
- `scripts/package.ps1`/`package.sh` копируют в бандл также `STAGE12_RELEASE_READINESS_REPORT.md`, `STAGE13_FORMATS_REPORT.md`, `STAGE13_FORMATS_SPEC.md`; `P9_RELEASE_GUIDE.md` отражает состав бандла.

## 3. Browser smoke E2E (`crates/pixora-desktop/tests/p22_browser_smoke.rs`)

- **Браузер:** `pixora_desktop::app_window::resolve_browser()` (env `PIXORA_DESKTOP_BROWSER`, платформенные кандидаты Edge/Chrome/Chromium). Если браузер не найден — тест печатает `skipped` и завершается успешно (graceful skip для окружений без Chromium).
- **Запуск:** headless (`--headless=new`), `--disable-gpu`, `--no-sandbox`, `--disable-dev-shm-usage`, `--no-first-run`, `--disable-extensions`, `--remote-debugging-port=0`, уникальный `--user-data-dir` внутри `TempWorkspace`, `about:blank`; на Windows `CREATE_NO_WINDOW`. Поток читает stderr и ждёт строку `DevTools listening on ws://...` (таймаут 30 с).
- **CDP-клиент (без зависимостей):**
  - HTTP `GET /json/list` через `TcpStream` с разбором `Content-Length` (DevTools не закрывает соединение) и выбором page-target (`about:blank` приоритетно);
  - WebSocket handshake (`Sec-WebSocket-Key`, проверка `101`), маскированные клиентские фреймы, сборка fragmented-сообщений, ping→pong, close;
  - `WsClient::call(method, params)` / `evaluate(expression)` (`Runtime.evaluate`, `awaitPromise:true`, `returnByValue:true`), `Page.navigate`; ожидание DOM-условий с таймаутом; JS-исключения завершают тест сразу (без 30-секундного ретрая).
- **Сценарий:**
  1. `WebServer::bind_loopback("127.0.0.1", 0, DesktopApp::new(Policy::for_tests()), None)` + workspace root `TempWorkspace`; `serve_until(stop)` в потоке; `Page.navigate` на URL с `#token=...`.
  2. Ожидание загрузки SPA: `[data-action="dialog-new"]`, `S`, `api`, `document.title == "Pixora"`.
  3. Создание документа через реальный диалог: клик `[data-action="dialog-new"]`, установка width/height 32, name «Browser Smoke», submit `button.primary`; ожидание `S.snap.document`, вкладки и `canvasImg.width > 1`.
  4. Рисование через UI-инструменты: `tool/select` `filled_rectangle`, `palette/color` `#FF0000`, `pointer/down` + `pointer/move` + `pointer/up` по координатам canvas (0.5,0.5)→(31.5,31.5) с учётом zoom/pan, `refreshState(true)`; сканирование `canvasImg.getContext('2d').getImageData` — найдено >100 красных пикселей (реальный browser canvas-рендер).
  5. Сохранение и экспорт через `fetch` SPA (`X-Pixora-Token`): `document/save` → `browser-smoke.pixora`, `document/export` format `png` → `browser-smoke.png`; с Rust-стороны проверяются файлы в workspace: сигнатура `PIXORA\r\n`, PNG декодируется (`RgbaImage::decode_png`), 32×32, углы `[255,0,0,255]`.
- **Очистка:** `BrowserSession::drop` останавливает сервер (`stop`, join), убивает и reaps браузер, удаляет profile dir; latch срабатывает и при panic.

## 4. Пересборка бандла и проверки

- `scripts/package.ps1` (release build `pixora-desktop`, `pixora-adapter-native`, `pixora-mcp`, offline через `CARGO_NET_OFFLINE=true`) → `dist/pixora-1.0.0-windows-amd64/`; версии всех трёх бинарей `1.0.0`; `SHA256SUMS.txt` пересчитан и сверен (`Get-FileHash` — все совпали).
- Smoke release-бинаря `pixora-desktop.exe --workspace <temp> --port 0 --no-mcp-attach`: чтение напечатанного URL/токена из stdout, `POST /api/state` с `X-Pixora-Token` → HTTP 200, `ok:true`; процесс остановлен.
- `scripts/check.ps1` — fmt/clippy `-D warnings`/tests `--locked`/doc; `cargo test` — **549 passed, 0 failed, 10 ignored** (89 сьютов); archtests 12/12.

## 5. Тесты и критерии приёмки

- `pixora-desktop/tests/p22_browser_smoke.rs` (1): полный сценарий выше; при отсутствии браузера — skip-сообщение; локально (Windows Edge) — 1 passed (~1 с).
- `pixora-mcp` тесты версии (`p4_stdio`, `attached` unit, `p9_attached`) используют `env!("CARGO_PKG_VERSION")` и проходят после bump до `1.0.0`.
- Сборка workspace с `--locked` после обновления `Cargo.lock`; archtests 12/12; новых зависимостей/`unsafe` нет.
- Бандл `dist/pixora-1.0.0-windows-amd64/`: 19 файлов (3 бинаря, лицензии, README, P8/P9 guide, P9 report, IADR-0010/0011/0012, P10 plan, readiness, Stage 12/13/14 docs, `SHA256SUMS.txt`), checksums OK.

## 6. Открытые вопросы

Нет. Принятые решения: версия `1.0.0`; browser smoke — обычный integration-тест (не ignored), с graceful skip при отсутствии Chromium; native WebView runtime на Linux/macOS остаётся отдельным ограничением (CI только собирает крейт), подпись/инсталлятор — внешний пайплайн; `dist/` не коммитится (`.gitignore`) и пересобирается скриптом поставки.
