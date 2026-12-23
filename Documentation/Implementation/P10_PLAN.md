# План этапа P10 — Desktop App Window (post-1.0)

> **Обновление Stage 15:** нативное окно получило режим `--smoke` (проверка загрузки SPA в системном WebView для CI на Windows/Linux/macOS); release workflow и архивы бандла добавлены в Stage 15.

- **Дата:** 20.12.2026
- **Статус:** завершён (P10-01 — app-mode окно `--app-window`; P10-02 — нативное окно `pixora-desktop-native`; P10-03 — проверки и поставка)
- **Основание:** [`P9_CORE_REPORT.md`](P9_CORE_REPORT.md) §5, [`adr/IADR-0010`](adr/IADR-0010-p9-integration-hardening-release.md) §3, [`../Architecture/20_EXTENSIBILITY.md`](../Architecture/20_EXTENSIBILITY.md)
- **Решения:** [`adr/IADR-0011`](adr/IADR-0011-p10-desktop-app-window.md) (app-mode окно), [`adr/IADR-0012`](adr/IADR-0012-p10-native-window-adapter.md) (нативное окно, пересматривает §2.2 IADR-0011)
- **Предусловие:** P0–P9 завершены (Pixora 1.0)

---

## 1. Цель и итог этапа

**Цель:** дать Desktop полноценный desktop-запуск — отдельное окно приложения и нативное окно ОС с системным WebView, — сохранив границы слоёв и гарантии для ядра/приложения/MCP.

**Итог:**

- **P10-01 (сделано):** app-mode окно через установленный Chromium (`pixora-desktop --app-window`) без внешних зависимостей.
- **P10-02 (сделано):** нативное окно ОС (`pixora-desktop-native`) — отдельный адаптерный крейт `pixora-adapter-native` на `wry` + `tao` (WebView2 на Windows, WKWebView на macOS, WebKitGTK на Linux), переиспользующий `pixora-desktop` (тот же `DesktopApp`, loopback `WebServer`, attached RPC, recovery journal, SPA). Внешние зависимости изолированы в этом крейте; `pixora-core`/`pixora-app`/`pixora-mcp`/`pixora-desktop` остаются без внешних зависимостей и с `#![forbid(unsafe_code)]`.
- **P10-03 (сделано):** archtests 12/12, полный прогон проверок, ручная проверка нативного окна на Windows, пересборка бандла с тремя бинарями и обновлённой документацией.

### 1.1. P10-01 — app-mode окно `--app-window` (детали)

- `crates/pixora-desktop/src/app_window.rs`: поиск Chromium (Edge → Chrome → Chromium; Windows `%ProgramFiles(x86)%`/`%ProgramFiles%`/`%LocalAppData%`, macOS `~/Applications`/`/Applications`, Linux `PATH`), запуск `--app=<loopback-url> --user-data-dir=<profile> --no-first-run --no-default-browser-check --window-size=1440,900`; `PIXORA_DESKTOP_BROWSER` (авторитетный override), `PIXORA_DESKTOP_APP_PROFILE_DIR` (по умолчанию `<temp>/pixora-desktop/app-profile`); fallback с предупреждением в stderr, если браузер не найден.
- CLI `pixora-desktop --app-window` (без значения; `--app-window=...` → exit 2); поведение по умолчанию (только печать URL) не меняется. Archtest разрешает `process::Command` только в `app_window.rs`.
- Тесты: 3 unit в `app_window.rs`; `crates/pixora-desktop/tests/p10_app_window.rs` (3: help/валидация, fallback без браузера, запуск с безвредным `where.exe`/`/bin/true`).

### 1.2. P10-02 — нативное окно `pixora-desktop-native` (детали)

- **Крейт:** `crates/pixora-adapter-native` (Adapter layer), бинарь `pixora-desktop-native`, зависимости: `pixora-app`, `pixora-desktop`, `tao 0.38`, `wry 0.58`; `#![forbid(unsafe_code)]` сохранён (безопасный API `tao`/`wry`).
- **`pixora-desktop`:** добавлен `WebServer::serve_until(stop: Arc<AtomicBool>)` (poll-based accept loop; без новых зависимостей).
- **Окно:** `tao` event loop + `WindowBuilder` («Pixora Desktop», 1440×900, минимум 800×600) + `wry::WebViewBuilder` (Windows WebView2; macOS WKWebView; Linux WebKitGTK через `build_gtk(window.default_vbox())`). Навигация ограничена origin loopback-сервера и `about:blank`, новые окна запрещены, autofill и hotkeys zoom отключены.
- **CLI:** `--workspace`, `--bind` (только `127.0.0.1`/`[::1]`), `--port`, `--token` (≥16), `--no-mcp-attach`, `--recovery-dir`, `--version`, `--help`; ошибки → exit 2. В stdout: URL, строка attach, `Pixora Desktop native window: Pixora Desktop`.
- **Жизненный цикл:** сервер в фоновом потоке `pixora-web-shell`; закрытие окна запрашивает у страницы подтверждение при несохранённых документах (`window.pixoraRequestClose`; подтверждение приходит через IPC `pixora:close`) → `ControlFlow::Exit` → `run_return()` завершается → `stop = true`, `join` потока, штатный `Drop` `WebServer`/`AttachedHost` (discovery-файл удаляется), exit 0. Ошибки создания окна/WebView также останавливают и join’ят сервер.
- **Тесты:** 5 unit-тестов в `main.rs` (`origin_prefix`, `is_allowed_navigation`, парсинг CLI, close-скрипт/IPC-константа, встроенная RGBA-иконка). Archtest `native_crate_isolates_external_window_deps_and_stays_safe` (нормальные зависимости ровно `pixora-app`, `pixora-desktop`, `tao`, `wry`; запрет `pixora_core`/`pixora_mcp`/`pixora_testkit`; наличие `#![forbid(unsafe_code)]`).
- **CI:** `.github/workflows/ci.yml` — для Linux добавлен шаг установки `libwebkit2gtk-4.1-dev`, `libgtk-3-dev`, `libsoup-3.0-dev`, `libjavascriptcoregtk-4.1-dev`, `pkg-config` (сборка `pixora-adapter-native`).
- **Поставка:** `scripts/package.ps1`/`package.sh` собирают три бинаря (`pixora-desktop`, `pixora-adapter-native`, `pixora-mcp`), копируют `pixora-desktop-native(.exe)` и `P10_PLAN.md`, `IADR-0011`, `IADR-0012` в бандл, сверяют версии и `--version` всех трёх бинарей.

### 1.3. Ограничения P10 (сохраняются)

- Нативное окно использует системный WebView (WebView2 Runtime на Windows — входит в Windows 10/11 с Edge; WKWebView на macOS; WebKitGTK на Linux), а не собственный GPU-UI (вариант C `IADR-0011` не реализовывался).
- Linux/macOS-рантайм нативного окна локально не проверялся (Windows-прогон + CI-сборка); возможны особенности WebKitGTK/GTK в конкретных дистрибутивах.
- `pixora-desktop-native.exe` в release на Windows — GUI-subsystem бинарь (без консольного окна при запуске из Проводника; для `--version`/`--help` из терминала нужен redirect stdout, как в `scripts/package.ps1`); иконка приложения добавлена (окно, панель задач, favicon SPA и встроенный Windows-ресурс exe); единый экземпляр — реализован в Stage 12 (`SingleInstanceLock`, `--allow-multiple`, `PIXORA_DESKTOP_SINGLE_INSTANCE_DIR`).
- Сборка `pixora-adapter-native` требует crates.io (или кэша/вендоринга) и системных GTK/WebKitGTK-пакетов на Linux; `Cargo.lock` включает внешние зависимости. Остальные крейты (`pixora-core`, `pixora-app`, `pixora-mcp`, `pixora-desktop`) по-прежнему собираются без сети.
- Остаточные ограничения 1.0 (`P9_CORE_REPORT.md` §5) не меняются: stored DEFLATE, unsigned-бандл без ОС-инсталлятора, отсутствие автоматизированного браузерного E2E, один снимок recovery-журнала, ограничения P6/P7.

---

## 2. Задачи (закрытие)

| Задача | Содержание | Результат |
|---|---|---|
| **P10-01** | App-mode окно `--app-window` | `app_window.rs`, CLI/env, archtest-исключение только для `app_window.rs`, `p10_app_window.rs` (3) + unit (3), документация, бандл |
| **P10-02** | Нативное окно ОС (WebView2/WKWebView/WebKitGTK) | `crates/pixora-adapter-native` (`wry` + `tao`), `WebServer::serve_until`, archtest (12/12), CI Linux-пакеты, unit-тесты (5), иконка приложения, ручная проверка Windows (окно «Pixora Desktop», `HTTP 200`, WebView2-процессы, закрытие окна с подтверждением несохранённых документов → чистый exit и удаление discovery-файла) |
| **P10-03** | Проверки и поставка | `scripts/check.ps1` — **All checks passed**; `cargo test --workspace --all-targets --locked` — **442 passed, 0 failed, 9 ignored** (63 сьюта); archtests **12/12**; `cargo doc` без ошибок; `scripts/package.ps1` — бандл `dist/pixora-0.1.0-windows-amd64/` с `pixora-desktop.exe`, `pixora-desktop-native.exe`, `pixora-mcp.exe`, документацией и `SHA256SUMS.txt` (хэши сверены), обновлён `dist/pixora-0.1.0-windows-amd64.zip` |

---

## 3. Ссылки

- Решения: [`adr/IADR-0011-p10-desktop-app-window.md`](adr/IADR-0011-p10-desktop-app-window.md), [`adr/IADR-0012-p10-native-window-adapter.md`](adr/IADR-0012-p10-native-window-adapter.md)
- Предыдущий этап: [`P9_CORE_REPORT.md`](P9_CORE_REPORT.md), [`IADR-0010`](adr/IADR-0010-p9-integration-hardening-release.md)
- Пост-1.0 направления: [`P9_CORE_REPORT.md`](P9_CORE_REPORT.md) §5, [`../Architecture/20_EXTENSIBILITY.md`](../Architecture/20_EXTENSIBILITY.md)
