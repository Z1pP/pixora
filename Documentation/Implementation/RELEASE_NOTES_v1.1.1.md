# Pixora 1.1.1 — исправление консольных окон при запуске + Readiness Round 2

- **Дата:** 24.12.2026
- **Тег:** `v1.1.1`

## Главное исправление

**Устранено мигание консольных окон (5–7 шт.) при запуске нативного приложения Windows.** При старте `pixora-desktop-native.exe` (GUI-subsystem, без собственной консоли) `pixora-platform` проверяет приватность discovery-каталога/файла attached RPC через короткоживущие helper-процессы `whoami`, `icacls`, `cmd /u dir /q` и (в fallback) PowerShell. Раньше они запускались без флага скрытия, и Windows на мгновение создавала для каждого отдельное консольное окно.

Теперь все helper-процессы в `pixora-platform` запускаются с `CREATE_NO_WINDOW` (`0x08000000`), как и запуск Chromium в `app_window.rs`. Функциональность проверки владельца/DACL не изменилась; тесты `pixora-platform` (6), `p9_attached_rpc` (3) и native `--smoke` проходят.

## Включённые изменения Readiness Round 2

- **Security:** CSP и security-заголовки web-shell (`Content-Security-Policy`, `X-Frame-Options`, `Referrer-Policy`, `COOP`/`CORP`, `Permissions-Policy`); общий fixed-window rate limit attached RPC (600 запросов / 10 с по умолчанию, retryable `RATE_LIMITED`).
- **Reliability:** recovery journal хранит последний снимок + до 5 архивных ревизий на документ; восстановление/удаление ревизий в API и Recovery dialog; автосохранение документов с путём на диске (`autosave_enabled`, интервал 5–3600 с, по умолчанию 60 с).
- **Formats:** импорт анимированного GIF в `open_document` (RGBA8-кадры, длительности, disposal/transparency/diff frames, interlaced, лимиты, `GIF_FRAME_DELAY_DEFAULT`); обновлён MCP-каталог.
- **Accessibility:** дефолтные токены приведены к WCAG AA (тёмная и светлая темы, accent-fg, AI-кнопка); сохранены `high_contrast`, `large_targets`, `prefers-contrast`/`prefers-reduced-motion`.
- **Maintainability/QA:** SPA разделена на 8 модулей (`app-actions`/`app-menus`/`app-panels` добавлены к прежним), добавлен `scripts/check-ui.mjs` (syntax через `node:vm.Script`, manifest/order vs `web.rs`, offline-safety) в `check.ps1`/`check.sh`/CI; `p8_benchmarks` получил debug- и release-бюджеты, release-шаг добавлен в Ubuntu CI.

## Установщики и обновление

В релизе `v1.1.1` release workflow собирает и прикрепляет:
- `pixora-1.1.1-windows-amd64.zip`, `pixora-1.1.1-linux-x86_64.tar.gz`, `pixora-1.1.1-darwin-arm64.tar.gz`;
- `Pixora-1.1.1-windows-amd64-setup.exe` (NSIS, per-user, ярлыки, uninstaller), `pixora-1.1.1-linux-x86_64.deb`, `pixora-1.1.1-darwin-arm64.dmg`;
- `release-archives.sha256` (SHA-256 всех ассетов);
- в бандлах — `update.ps1`/`update.sh` для проверки обновлений и проверки SHA-256.

Все артефакты **unsigned**; Windows SmartScreen/macOS Gatekeeper могут предупреждать. Portable updater запускается вручную; фоновое/тихое автообновление и код-подпись/нотаризация остаются внешними.

## Проверки

- `scripts/check.ps1` — **All checks passed** (fmt, UI lint, clippy `-D warnings`, tests, doc).
- `cargo test --workspace --all-targets --locked` — **559 passed, 0 failed, 10 ignored**.
- `p8_benchmarks` — 6/6 PASS в debug и release.
- `p22_browser_smoke` — passed (split SPA, CSP, accessibility).
- `pixora-platform` — 6 passed; `p9_attached_rpc` — 3 passed; native `--smoke` прошёл в CI на Windows/Linux Xvfb/macOS.
- Сборка `v1.1.1` выполняется release workflow на Ubuntu/Windows/macOS (архивы, установщики, checksums).

## Ограничения

- Артефакты не подписаны; для публичного GA нужны сертификаты/нотаризация и подписанный канал автообновления.
- Остаточные P1: PNG writer 16-bit/Adam7 и адаптивные фильтры, параллельная/потоковая компрессия, фоновые задачи экспорта, live-события `tool_pointer`/playback/view-intent, `.pkg`/AppImage.
