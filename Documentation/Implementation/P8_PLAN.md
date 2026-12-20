# План этапа P8 — Desktop UI

- **Дата:** 19.12.2026
- **Статус:** завершён (задачи P8-01…P8-07 закрыты; отчёт — [`P8_CORE_REPORT.md`](P8_CORE_REPORT.md))
- **Основание:** [`../Architecture/21_DEVELOPMENT_ROADMAP.md`](../Architecture/21_DEVELOPMENT_ROADMAP.md) (§P8), `17_UI_ARCHITECTURE.md`, `19_TESTING_ARCHITECTURE.md`, `12_APPLICATION_API.md`, `18_PERFORMANCE_ARCHITECTURE.md` (B10/B12)
- **Предусловие:** P7 завершён (см. [`P7_CORE_REPORT.md`](P7_CORE_REPORT.md))
- **Итог:** фактические контракты, отклонения и ограничения — в [`P8_CORE_REPORT.md`](P8_CORE_REPORT.md) и [`IADR-0009`](adr/IADR-0009-p8-desktop-ui-decisions.md), краткое руководство пользователя — [`P8_USER_GUIDE.md`](P8_USER_GUIDE.md).

---

## 1. Цель и границы этапа

**Цель:** реализовать Desktop-приложение по `17_UI_ARCHITECTURE.md` поверх `PixoraApp` in-process: Canvas View на `get_render_tiles`, все 12 инструментов через Interactive Facade, панели Layers/Timeline/Palette/Properties/Status Bar, AI Activity с lease/takeover/staged preview/Undo AI, файловые диалоги поверх workspace roots, настройки, локализацию ru/en, темы, доступность, golden screenshots Canvas View и smoke-бенчмарки B10/B12.

**Стек и границы (из IADR-0009):**

- Новый workspace-крейт `pixora-desktop` (bin `pixora-desktop` + lib): только `pixora-app` + `pixora-observability` (dev — `pixora-testkit`); без `pixora-core`/`pixora-mcp`, без внешних зависимостей, без `unsafe`, без файлового I/O документов и `std::process::Command` в `src`.
- UI-контроллер `DesktopApp` живёт in-process, владеет `PixoraApp` и ui-principal `ui_desktop`; всё редактирование/IO/рендер-тайлы идут только через Application API.
- Так как внешние зависимости и `unsafe` запрещены, оконный shell реализован как локальный loopback web-shell: `WebServer` (`127.0.0.1`/`[::1]`) отдаёт встроенную SPA `app.html`; браузер — только представление, все действия идут в Rust-контроллер через `POST /api/*` с токеном `X-Pixora-Token` (токен в URL fragment `#token=...`).
- Canvas View — CPU-композитор: клиентский tile LRU + nearest-neighbor zoom/pan + детерминированные оверлеи + PNG через `pixora_app::encode_png_rgba`.

**Входит в P8:**

- **P8-01 Application Shell:** вкладки документов, меню/палитра команд, горячие клавиши (все 12 инструментов + Ctrl+N/O/S/Shift+S/E/Z/Y, Delete, Space, `,`/`.`), обработка ошибок по кодам и локализованные тосты, стартовый экран, File Browser по workspace roots, настройки (тема/язык/UI scale/high contrast/reduce motion/grid/onion/roots/MCP profile).
- **P8-02 Canvas View:** `get_render_tiles`, клиентский `TileCache` (LRU по байтам, инвалидация document/frame/region/retain_frames), `ViewState` (zoom/pan/anchor/zoom clamp), CPU-композитор (`compose_viewport`) с checkerboard, nearest-neighbor, оверлеями сетки/выделения/ToolPreview/курсора/AI staged-рамки, PNG-рендер `render_canvas`/`render_canvas_frame`, инкрементальный сбор тайлов (pan/zoom по кэшу — 0 запросов `get_render_tiles`), DPI через `devicePixelRatio` в SPA.
- **P8-03 Input System + Interactive Facade:** нормализация screen↔canvas, pointer down/move/up/cancel → `begin_tool_session`/`tool_pointer`/`tool_end`/`tool_cancel`, модификаторы, Escape-отмена жеста, wheel zoom вокруг курсора, drag-pan, зум-инструмент (anchor-preserving), eyedropper → `update_context`, playback-контролы, клавиатурные сокращения.
- **P8-04 Панели:** Toolbar + Tool Options (size/opacity/ink/brush shape/selection op/move mode/tolerance/contiguous/sample merged), Layers (create group/image, select, rename, visibility, lock, opacity, blend, move, delete с подтверждением), Timeline (frames create/duplicate/delete/duration/select, теги create/update/delete, cel-сетка, playback play/pause/stop/step/speed/mode, onion skin), Palette (свотчи, FG/BG, swap, add/set/remove color, create palette), Properties, Status Bar (курсор, zoom, слой, кадр, ревизия/saved, lease, задачи).
- **P8-05 AI Activity + lease:** баннер AI-транзакции, блокировка редактирования `WRITE_LEASE_HELD` с retryable/локализованным тостом, `takeover` → `revoke_write_lease`, `staged_preview` (доверенное read-only превью для UI principal) и staged-тайлы/рамка на Canvas, `cancel_task`, `undo_ai` (только верхняя AI-запись), синхронизация с событиями (`Transaction*`, `DocumentLeaseChanged`, `Task*`), очистка staged при commit/rollback/expiry/takeover, recent AI actions.
- **P8-06 Диалоги, web-shell и безопасность:** new/open/save as/export (PNG/GIF/Sprite Sheet/JSON/ASE + preview)/settings/confirm/recovery (пустой журнал v1.0); loopback-only bind, Host/Origin проверки, constant-time токен, лимиты тела/заголовков, запрет CORS/кэша/sniffing, статусы 200/204/400/401/403/404/405/413/415/431; CLI `pixora-desktop`.
- **P8-07 Тесты, golden, B10/B12, документация:** unit + интеграционные тесты (`p8_shell`, `p8_canvas`, `p8_tools_parity`, `p8_ai_activity`, `p8_dialogs_web`, `p8_goldens`, `p8_benchmarks` ignored); golden PNG Canvas View (`p8_canvas_scene`, `p8_canvas_overlays`, `p8_canvas_ai_staged`); archtests для `pixora-desktop` (11 тестов); `P8_PLAN.md`, `P8_CORE_REPORT.md`, `IADR-0009`, `P8_USER_GUIDE.md`, обновление `Documentation/Implementation/README.md` и корневого `README.md`.

**Не входит в P8 (зафиксировано в отчёте и IADR-0009):**

- нативное GPU-окно/OWL-тулкит и GPU-презентация (используется loopback web-shell + CPU-блит в PNG; Canvas View учитывает DPI через `devicePixelRatio`);
- встроенный MCP endpoint/attached RPC (`--attach`/`--instance`, pipe/UDS) в Desktop: настройки показывают профиль/политику подтверждений, но endpoint по-прежнему поднимается отдельным `pixora-mcp --transport http`; P7-ограничения (legacy MCP, долгоживущие SSE, file-фоновые задачи и т.д.) сохраняются;
- журнал восстановления на диске (recovery dialog показывает пустой список v1.0);
- полноценная виртуализация списков (используются страницы API по `max_page_size`, SPA ограничивает отрисовку кадров/слоёв/cel-сетки);
- кастомная обработка IME и drag-and-drop в web-shell (штатное поведение браузера), автоматизация в реальном браузере (проверяются handler, реальный TCP/CLI и контракт SPA).

---

## 2. Задачи

### P8-01. Каркас `pixora-desktop`, store и reducer

- Создать `crates/pixora-desktop` (`Cargo.toml`, `lib.rs`, `state.rs`, `i18n.rs`), добавить в workspace и archtests (границы зависимостей, запрет `pixora-core`/`pixora-mcp`/`process::Command`).
- `UiState`/`UiSettings`/`ViewState`/`DocumentTab`/`ToolOptions`/`Toast`/`DialogState`/`AiState`/`QueryCounters`; `DesktopApp` поверх `PixoraApp` (ui-principal, подписка, capabilities, логирование, `TileCache`).
- `load_document` (полная загрузка вкладки) и `refresh_after_commit` (инкрементальный reducer по `dirty`: пиксельные коммиты не тянут layers/timeline; структурные — тянут; метаданные/теги/слои обновляют нужные панели).

### P8-02. Canvas View и оверлеи

- `canvas.rs`: `TileKey`/`TileData`/`TileCache` (LRU по байтам, get/peek/insert, инвалидация документа/кадра/региона, `retain_frames`, stats), `CanvasOverlays`, `compose_viewport` (backdrop/checker, nearest-neighbor source-over, grid, selection dashed, tool preview, brush cursor, staged border), `encode_viewport_png`.
- `controller.rs`: `render_canvas_frame`/`render_canvas` с протоколом `tiles_valid`: полностью закэшированный кадр — 0 запросов; после событий — probe одного тайла, при смене render-token — перезагрузка видимого набора; при pan в новый регион — только недостающие тайлы.
- SPA Canvas: `<img>` с PNG, pointer/wheel/drag-pan, `devicePixelRatio`, масштаб UI отдельно от zoom холста.

### P8-03. Инструменты и ввод

- `pointer_down/move/up/cancel` → API tool sessions; маппинг Tool Options в параметры `begin_tool_session`; цвета FG/BG из `EditingContext`; `select_tool`, `update_tool_options`.
- Zoom-инструмент: `apply_view_intent` + локальный `ViewState` с сохранением точки под якорем; eyedropper обновляет FG из `sample.picked`; отмена жеста (Escape/`pointer_cancel`) откатывает staged-изменения.

### P8-04. Панели и команды

- Команды слоёв/кадров/тегов/палитры/выделения/history/playback/undo-redo; подтверждения destructive-операций (`NEEDS_CONFIRMATION` при `confirm=false`).
- `command_catalog` с доступностью по lease/saved/selection; `execute_command`, `handle_shortcut`; тосты с кодами ошибок.

### P8-05. AI Activity, lease, staged preview

- Парсинг lease из `get_document_info.lease.holder`; `ensure_editable`/`edit_blocked_reason` → `WRITE_LEASE_HELD`; `takeover`; `staged_preview`; `cancel_task`; `undo_ai`; сброс staged-состояния при освобождении lease/rollback/expiry/takeover.
- В `pixora-app`: `read_view_scoped` + параметр `include_staged=true` для `get_document_preview`/`get_render_tiles`, разрешённый только `PrincipalKind::Ui` (read-only превью активной AI-транзакции; запись/staging остаются owner-only, MCP/иные principal’ы без флага получают `TRANSACTION_NOT_OWNER`).

### P8-06. Диалоги, web-shell, CLI

- `web.rs`: `WebConfig`/`WebRequest`/`WebResponse`/`WebServer`, `handle_web_request`, loopback-only bind, Host/Origin, constant-time token, `X-Pixora-Token`, лимиты, статусы, TCP `serve_one`/`serve`, встроенный `app.html`.
- `app.html`: SPA (меню, вкладки, toolbar/tool options, canvas, layers, palette, timeline, properties, AI Activity, status bar, тосты, модальные диалоги new/open/save-as/export+preview/settings/confirm/recovery, темы, i18n, aria/focus, polling).
- `main.rs`: `pixora-desktop [--workspace] [--bind] [--port] [--token] [--log-level] [--version] [--help]`; проверка loopback/длины токена; печать URL с `#token=...`.

### P8-07. Тесты, golden, бенчмарки, документация

- `tests/p8_shell.rs` (6): вкладки/панели/snapshot, настройки/локализация/темы, команды/шорткаты/доступность, слои/кадры/теги/палитра/выделение, workspace save/open/export/close/File Browser, диалоги/roots/recovery.
- `tests/p8_canvas.rs` (4): LRU/инвалидация, compositor/оверлеи/PNG, ViewState, `render_canvas` + инкрементальные счётчики.
- `tests/p8_tools_parity.rs` (4): parity всех рисующих инструментов с прямыми примитивами (pixels/undo), selection/move/eyedropper/zoom, cancel/rollback и ошибки переходов, все шорткаты инструментов.
- `tests/p8_ai_activity.rs` (2): lease/баннер/блокировка/staged preview/Canvas border/takeover/revoke; commit/recent actions/undo_ai/rollback/expiry/задачи.
- `tests/p8_dialogs_web.rs` (3): безопасность web-shell и SPA-контракт; loopback TCP + CLI smoke (включая запуск реального процесса); web command facade для всех панелей/диалогов/экспорта/roots/settings.
- `tests/p8_goldens.rs` (3): golden PNG сцены, оверлеев и AI staged; `tests/goldens/p8_canvas_*.png`.
- `tests/p8_benchmarks.rs` (ignored): B10 (compose 512 с оверлеями, pan/zoom `render_canvas` по кэшу) и B12 (export preview PNG, export PNG artifact, staged preview PNG).
- Документация: этот план, `P8_CORE_REPORT.md`, `IADR-0009`, `P8_USER_GUIDE.md`, обновления `Documentation/Implementation/README.md` и корневого `README.md`.

---

## 3. DoD P8 (фактическое закрытие)

1. **Application Shell и панели:** вкладки, команды/шорткаты, стартовый экран/File Browser, toolbar/options, Layers/Timeline/Palette/Properties/Status Bar, диалоги и настройки — закрыто (`p8_shell`, `p8_dialogs_web`, unit-тесты `web.rs`).
2. **Canvas View:** `get_render_tiles` + клиентский LRU, zoom/pan, nearest, оверлеи, PNG CPU-блит, DPI-масштаб, инкрементальная загрузка тайлов — закрыто (`p8_canvas`, `p8_goldens`).
3. **Все 12 инструментов и parity UI ↔ API:** синтетические pointer-потоки через `DesktopApp` сравниваются с прямыми примитивами по пикселям/выделению/истории; cancel/rollback; zoom/eyedropper — закрыто (`p8_tools_parity`).
4. **AI Activity/lease/takeover/staged preview/Undo AI:** сценарии S02/S04/S05/S12/S24 (UI-часть) — закрыто (`p8_ai_activity`).
5. **Инкрементальность:** счётчики запросов подтверждают отсутствие `get_layers`/`get_timeline` на пиксельном коммите и отсутствие `get_render_tiles` при pan/zoom по кэшу — закрыто (`p8_canvas`).
6. **Golden и B10/B12:** 3 golden PNG Canvas View; smoke-замеры B10/B12 сняты и зафиксированы в отчёте §6.
7. **Безопасность и CLI:** loopback-only, Host/Origin, токен только в заголовке/fragment, лимиты/статусы, реальный TCP и запуск процесса `pixora-desktop` — закрыто (`p8_dialogs_web`).
8. **Ограничения и отклонения:** browser shell вместо нативного окна, отсутствие встроенного MCP endpoint/attached RPC, пустой recovery journal, виртуализация/IME/drag-and-drop в объёме SPA — явно задокументированы в `P8_CORE_REPORT.md` §5 и `IADR-0009`.
9. **Проверки:** `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --all-targets --locked`, `cargo doc --workspace --no-deps --locked`, `scripts/check.ps1` — зелёные; archtests 11/11.

---

## 4. Риски и меры

| Риск | Влияние | Мера |
|---|---|---|
| Рассинхрон UI-кэша и AppHost | Устаревшие панели/холст | События `subscribe/poll_events` + revision-дедупликация; `refresh_after_commit` по `dirty`; инвалидация тайлов и `tiles_valid`; тесты инкрементальности |
| Устаревший render-token без события | Показ старых тайлов | Инвалидация при событиях; probe одного тайла при невалидности; сверка token при доборе недостающих тайлов |
| Блокировка UI из-за AI lease | Потеря правок/конфликты | `ensure_editable`/`edit_blocked_reason` → `WRITE_LEASE_HELD` с `retryable` и тостом; takeover → revoke; staged превью read-only; тесты S04/S05 |
| Утечка токена web-shell | Доступ к локальному API | Bind только loopback; токен в fragment и `X-Pixora-Token`; query-токен игнорируется; Host/Origin; постоянное сравнение; тесты отсутствия токена в теле/логах/URL |
| Тяжёлый CPU-блит и PNG в debug | Медленный отклик | LRU тайлов, 0 API-запросов на cached pan/zoom, B10/B12 замеры; оптимизация PNG/компоновки — P9 |
| Расхождение web-shell и контроллера | Неработающие действия в браузере | Общий `web_command` facade + контрактные проверки SPA и TCP/CLI; ручной smoke в браузере — в P9 |

---

## 5. Ссылки

- Отчёт: [`P8_CORE_REPORT.md`](P8_CORE_REPORT.md)
- Решения: [`adr/IADR-0009-p8-desktop-ui-decisions.md`](adr/IADR-0009-p8-desktop-ui-decisions.md)
- Руководство пользователя: [`P8_USER_GUIDE.md`](P8_USER_GUIDE.md)
- Предыдущий этап: [`P7_CORE_REPORT.md`](P7_CORE_REPORT.md), [`IADR-0008`](adr/IADR-0008-p7-full-mcp-decisions.md)
- Следующий этап: P9 — Integration · Hardening · Release (`21_DEVELOPMENT_ROADMAP.md`)
