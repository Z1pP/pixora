# IADR-0012 — P10-02: нативное окно Desktop через `pixora-adapter-native` (`wry` + `tao`)

- **Статус:** Accepted (20.12.2026)
- **Этап:** P10 — Desktop App Window (post-1.0)
- **Основание:** [`P10_PLAN.md`](../P10_PLAN.md), [`IADR-0011`](IADR-0011-p10-desktop-app-window.md) §2.2, [`P9_CORE_REPORT.md`](../P9_CORE_REPORT.md) §5
- **Связанные решения:** `IADR-0011` (app-mode окно `--app-window`; оценка вариантов нативного окна), `IADR-0009` (Desktop UI как in-process контроллер + loopback web-shell), `IADR-0010` (границы крейтов и поставка)
- **Пересматривает:** решение §2.2 `IADR-0011` об отложенной реализации нативного окна (вариант B — WebView2/`wry` поверх текущей SPA) — владелец проекта подтвердил снятие ограничения «нулевые внешние зависимости» для отдельного нативного shell-крейта.

## 1. Контекст

После P10-01 Desktop получил отдельное окно через установленный Chromium (`pixora-desktop --app-window`, `wry` не требовался), но это по-прежнему окно браузера, а не нативное окно приложения с системным WebView. Ограничения проекта:

- `pixora-core`, `pixora-app`, `pixora-mcp`, `pixora-desktop` — без внешних зависимостей, `#![forbid(unsafe_code)]`, границы слоёв проверяются `pixora-archtests`;
- в окружении доступны crates.io и стандартный Rust toolchain 1.99; на Windows установлен WebView2 Runtime (входит в Edge/Windows 10/11).

Владелец проекта согласился разрешить внешние крейты для нативного окна (ответ «делай» на предложение спайка нативного окна).

## 2. Решение

### 2.1. Отдельный адаптерный крейт `pixora-adapter-native`

- **Крейт:** `crates/pixora-adapter-native`, слой Adapter (имя `pixora-adapter*` автоматически классифицируется archtest’ом как Adapter). Бинарь — `[[bin]] name = "pixora-desktop-native"`.
- **Зависимости:** только `pixora-app`, `pixora-desktop` (workspace) + внешние `tao = "0.38"` и `wry = "0.58"` (оба — `Apache-2.0 OR MIT`). Внешние зависимости изолированы в этом крейте: `pixora-core`, `pixora-app`, `pixora-mcp` и `pixora-desktop` остаются без внешних крейтов; `pixora-desktop` получил только новый метод `WebServer::serve_until(stop: Arc<AtomicBool>)` (poll-based accept-loop для встроенного хоста, без новых зависимостей). `Cargo.lock` дополнен транзитивными зависимостями `tao`/`wry` (включая `windows`, `webview2-com`, `http`, `cookie`, `url` и др.).
- **Безопасность кода:** новый крейт также объявляет `#![forbid(unsafe_code)]`; используется только безопасный API `tao`/`wry`. Archtest `native_crate_isolates_external_window_deps_and_stays_safe` фиксирует: normal-зависимости ровно `pixora-app`, `pixora-desktop`, `tao`, `wry`; нет `pixora-core`/`pixora-mcp`/`pixora-testkit`; `#![forbid(unsafe_code)]` присутствует. Итого archtests: **12/12**.

### 2.2. Устройство нативного окна

- **Поток запуска:** `pixora-desktop-native` создаёт `DesktopApp::new(Policy::production_defaults())`, включает crash-recovery journal (`--recovery-dir` / `PIXORA_RECOVERY_DIR` / `<temp>/pixora-desktop/recovery`), регистрирует workspace root (`--workspace` / текущий каталог), поднимает `WebServer::bind_loopback_with_attached` (loopback bind, UI-токен, attached AppHost RPC по умолчанию, `--no-mcp-attach` отключает) — тот же стек, что и `pixora-desktop`, без дублирования логики.
- **Сервер:** `WebServer` перемещается в фоновый поток `pixora-web-shell`, который крутит `serve_until(stop)`; в stdout печатаются строки `Pixora Desktop UI: <url>`, (если включён attach) `Pixora Desktop MCP attach: pixora-mcp --attach <instance_id>` и `Pixora Desktop native window: Pixora Desktop`. URL/attach-команда остаются доступны внешним инструментам (браузер, MCP-клиент).
- **Окно и WebView:** `tao::event_loop::EventLoop` + `WindowBuilder` (заголовок `Pixora Desktop`, 1440×900, минимум 800×600); `wry::WebViewBuilder::new().with_url(url)`:
  - Windows — WebView2 (Microsoft Edge WebView2 Runtime);
  - macOS — WKWebView;
  - Linux — WebKitGTK через `WebViewBuilderExtUnix::build_gtk(window.default_vbox())` (tao GTK-окно, X11/Wayland).
- **Ограничение навигации:** `with_navigation_handler` разрешает только URL внутри origin loopback-сервера (`http://<host>:<port>/…`, проверяется `is_allowed_navigation`) и `about:blank`; переходы на внешние сайты/`file:`/другие хосты блокируются. `with_new_window_req_handler` → `NewWindowResponse::Deny`; `with_general_autofill_enabled(false)`, `with_hotkeys_zoom(false)`.
- **Жизненный цикл:** событие `WindowEvent::CloseRequested` вызывает JS-хук страницы `window.pixoraRequestClose`: при несохранённых документах показывается подтверждение со списком вкладок, подтверждение приходит через `window.ipc.postMessage("pixora:close")` (IPC handler шлёт `EventLoopProxy` user-event); затем `ControlFlow::Exit`, `run_return()` возвращает управление, main выставляет `stop = true`, дожидается потока сервера (`join`), после чего `WebServer` (и `AttachedHost`) дропается штатно — discovery-файл attached RPC удаляется, процесс завершается с кодом 0. Если страница ещё не загрузила хук, close завершается через fallback. Ошибки создания окна/WebView также останавливают и join’ят серверный поток. Release-бинарь на Windows использует `windows_subsystem = "windows"` (GUI-subsystem, без консоли).
- **CLI:** `--workspace <dir>`, `--bind <127.0.0.1|[::1]>`, `--port <0..65535>`, `--token <≥16>`, `--no-mcp-attach`, `--recovery-dir <dir>`, `--version` (`pixora-desktop-native 0.1.0`), `--help`; ошибки аргументов → exit 2. `pixora-desktop --app-window` (P10-01) остаётся альтернативой/fallback.

### 2.3. Тесты, CI и поставка

- **Unit-тесты** в `crates/pixora-adapter-native/src/main.rs`: `origin_prefix` для IPv4/IPv6 loopback URL; `is_allowed_navigation` (свой origin/`about:blank` разрешены, чужой origin/`file:` запрещены); парсинг CLI (loopback-дефолты, `--help`/`--version`, отказ `--bind 0.0.0.0`, `--no-mcp-attach=1`, пустой `--recovery-dir`); close-хук (`pixoraRequestClose`, fallback, IPC-константа `pixora:close`); встроенная RGBA-иконка 128×128.
- **Ручная проверка на Windows:** `pixora-desktop-native.exe --workspace workspace --port 0` — процесс жив, `MainWindowTitle = "Pixora Desktop"`, `GET /` → `HTTP 200` (77 217 байт), запущены процессы WebView2 (`msedgewebview2`), discovery-файл attached RPC создан; после `CloseMainWindow()` процесс завершился, discovery-файл удалён (штатный `Drop`). Визуальная часть (рендер SPA внутри WebView2) проверяется пользователем в открытом окне.
- **CI:** в `.github/workflows/ci.yml` добавлен шаг установки Linux-зависимостей WebKitGTK/GTK для сборки `pixora-adapter-native` (`libwebkit2gtk-4.1-dev`, `libgtk-3-dev`, `libsoup-3.0-dev`, `libjavascriptcoregtk-4.1-dev`, `pkg-config`). Локально проверен Windows; Linux/macOS-сборка нативного крейта покрывается CI-матрицей.
- **Поставка:** `scripts/package.ps1`/`package.sh` собирают `pixora-adapter-native` (`--locked`) и кладут в бандл `pixora-desktop-native(.exe)` + `P10_PLAN.md`, `IADR-0011`, `IADR-0012`; smoke `--version` проверяет все три бинаря; `SHA256SUMS.txt` покрывает все файлы бандла.

## 3. Отклонения и ограничения

1. **Снятие ограничения «нулевые внешние зависимости» — только для `pixora-adapter-native`.** Остальные крейты (core/app/mcp/desktop) остаются dependency-free; `forbid(unsafe_code)` сохранён во всех собственных крейтах. Сборка нативного крейта требует доступа к crates.io (или кэша/вендоринга) и системных пакетов WebKitGTK/GTK на Linux; `pixora-desktop`/`pixora-mcp` по-прежнему собираются без сети.
2. **WebView-рендерер, а не собственный GPU-UI:** окно нативное (ОС-окно + системный WebView), но контент — та же SPA; WebView2 Runtime требуется на Windows (присутствует в Windows 10/11 с Edge), WKWebView — на macOS, WebKitGTK — на Linux (пакеты дистрибутива). Вариант C из `IADR-0011` (полностью нативный GPU-UI на `winit`/`wgpu`) не реализовывался.
3. **Linux-рантайм нативного окна не проверялся вручную** (только Windows-прогон и CI-сборка); возможны особенности WebKitGTK/GTK на конкретных дистрибутивах.
4. **Консольная подсистема (закрыто в post-1.0):** release-бинарь `pixora-desktop-native.exe` на Windows собирается с `windows_subsystem = "windows"` (GUI-subsystem) и не открывает консольное окно при запуске из Проводника; для `--version`/`--help` из терминала stdout нужно перенаправлять (так делает `scripts/package.ps1`). Иконка приложения добавлена (окно/панель задач через `tao::window::Icon`, favicon `/favicon.svg`, Windows-ресурс `assets/pixora.res`); единый экземпляр — последующая полировка.
5. **Бандл вырос:** в `dist/pixora-0.1.0-windows-amd64/` добавлен третий бинарь (`pixora-desktop-native.exe`, release-сборка с `wry`/`tao`), а `Cargo.lock` — внешние зависимости; размер бандла/zip увеличился.
6. **`--app-window` остаётся:** если WebView2/WebKitGTK недоступен или пользователь предпочитает Chromium-окно, `pixora-desktop --app-window` (P10-01) работает как раньше.

## 4. Последствия

- Пользователь получает настоящий desktop-запуск: `pixora-desktop-native.exe --workspace <dir>` открывает окно «Pixora Desktop» с системным WebView без браузерных вкладок/адресной строки; UI, MCP-attach и recovery journal — те же, что у `pixora-desktop`.
- Границы слоёв и гарантии для ядра/приложения/MCP/desktop-контроллера сохранены; внешняя зависимость локализована в одном адаптерном крейте и покрыта archtest’ом.
- Дальнейшие шаги: визуальный smoke на Linux/macOS, единый экземпляр, при желании — GPU-композитор (вариант C `IADR-0011`).

## 5. Ссылки

- План: [`P10_PLAN.md`](../P10_PLAN.md)
- Предыдущее решение: [`IADR-0011`](IADR-0011-p10-desktop-app-window.md)
- Отчёт P9 и ограничения 1.0: [`P9_CORE_REPORT.md`](../P9_CORE_REPORT.md) §5
