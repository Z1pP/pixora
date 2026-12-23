# Stage 14 — Release readiness: версия 1.0.0, browser smoke E2E и верификация бандла: отчёт

> **Статус:** реализовано, проверено локально; PR `feature/stage14-release-e2e`.
> **Спецификация:** [`STAGE14_RELEASE_E2E_SPEC.md`](STAGE14_RELEASE_E2E_SPEC.md).

## 1. Итог

- **Версия 1.0.0:** `[workspace.package] version = "1.0.0"`, `Cargo.lock` синхронизирован; MCP-тесты и mock discovery используют `env!("CARGO_PKG_VERSION")` вместо `"0.1.0"`; release-бинари и бандл теперь `1.0.0`.
- **Автоматизированный browser smoke E2E (`crates/pixora-desktop/tests/p22_browser_smoke.rs`):** dependency-free тест запускает установленный Chromium (Edge/Chrome/Chromium) в headless-режиме против реального `WebServer`/DesktopApp, подключается по Chrome DevTools Protocol через собственный минимальный WebSocket-клиент, проходит реальный SPA-диалог создания документа 32×32, рисует `filled_rectangle` через UI-инструменты и проверяет красные пиксели в canvas 2D, затем сохраняет `.pixora` и экспортирует PNG через `fetch` с токеном; проверяет сигнатуру `PIXORA\r\n` и декодирует PNG через `RgbaImage::decode_png` (32×32, красные углы). При отсутствии браузера тест корректно пропускается; очистка останавливает сервер, убивает браузер и удаляет профиль.
- **Релизный бандл пересобран и проверен локально:** `dist/pixora-1.0.0-windows-amd64/` (3 бинаря `1.0.0`, README, лицензии, P8/P9 guide, P9 report, IADR-0010/0011/0012, P10 plan, readiness, Stage 12/13 documents, `SHA256SUMS.txt`); все checksums сверены, release `pixora-desktop.exe` smoke-пройден (`POST /api/state` → HTTP 200 `ok:true`). Упаковочные скрипты дополнены отчётами Stage 12/13.
- **Оценка готовности обновлена:** browser E2E автоматизирован, версия/бандл приведены в порядок; общая оценка ~8.4/10, оставшиеся GA-блокеры — подпись/ОС-инсталлятор и кросс-платформенный native WebView runtime (Linux/macOS).

## 2. Файлы

- `Cargo.toml`, `Cargo.lock`: версия workspace `1.0.0`.
- `crates/pixora-mcp/src/attached.rs`, `crates/pixora-mcp/tests/p4_stdio.rs`, `tests/p9_attached.rs`: версия из `CARGO_PKG_VERSION`.
- `crates/pixora-desktop/tests/p22_browser_smoke.rs` (новый): зависимый только от `std`/`pixora-app`/`pixora-testkit` browser smoke E2E (HTTP `/json/list`, raw WebSocket, CDP, сценарий SPA).
- `scripts/package.ps1`, `scripts/package.sh`: в бандл добавлены `STAGE12_RELEASE_READINESS_REPORT.md`, `STAGE13_FORMATS_REPORT.md`, `STAGE13_FORMATS_SPEC.md`.
- Документация: `STAGE14_RELEASE_E2E_SPEC.md`, этот отчёт, `PRODUCT_READINESS_ASSESSMENT.md`, `README.md`, `Documentation/Implementation/README.md`, `P9_RELEASE_GUIDE.md`, заметка в `P9_CORE_REPORT.md`.

## 3. Проверки

- `scripts/check.ps1` — **All checks passed** (fmt, clippy `-D warnings`, `cargo test --workspace --all-targets --locked`, doc).
- `cargo test`: **549 passed, 0 failed, 10 ignored** (89 сьютов; Stage 13: 548 / 10 / 88: +1 browser smoke тест, +1 сьют); archtests **12/12**.
- `cargo test -p pixora-desktop --offline --test p22_browser_smoke`: 1 passed (~1 с, Windows Edge headless; без браузера skip).
- `scripts/package.ps1` (release build, offline): `pixora-desktop 1.0.0`, `pixora-desktop-native 1.0.0`, `pixora-mcp 1.0.0`; bundle `dist/pixora-1.0.0-windows-amd64`, 19 файлов, `SHA256SUMS.txt` сверен — `CHECKSUMS_OK`.
- Release smoke: `pixora-desktop.exe --workspace <temp> --port 0 --no-mcp-attach` → `POST /api/state` с токеном из URL → HTTP 200, `ok=true`.

## 4. Ограничения

- Browser smoke использует Chromium-подобный браузер (Edge/Chrome/Chromium); в окружении без него тест пропускается. Системный WebView нативного окна (WebView2/WKWebView/WebKitGTK) в CI не запускается; native runtime вручную проверен только на Windows.
- CDP-клиент в тесте — минимальный (без TLS/fragmentation beyond basic); предназначен для локального loopback smoke, не для общего использования.
- `dist/` в `.gitignore`: бандл пересобран и проверен локально, но не коммитится; для релиза его нужно пересобрать на релизной машине/CI. Подпись и ОС-инсталляторы остаются внешним пайплайном.
- Остальные ограничения Stages 9–13/P10/P9/P6/P7 сохраняются.
