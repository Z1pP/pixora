# Отчёт этапа P8 — Desktop UI

- **Дата:** 19.12.2026
- **Статус:** завершён (задачи P8-01…P8-07 закрыты; ограничения зафиксированы в §5)
- **Основание:** [`P8_PLAN.md`](P8_PLAN.md), `Documentation/Architecture/17_UI_ARCHITECTURE.md`, `19_TESTING_ARCHITECTURE.md`, `12_APPLICATION_API.md`, `21_DEVELOPMENT_ROADMAP.md` (§P8)
- **Предусловие:** P7 завершён ([`P7_CORE_REPORT.md`](P7_CORE_REPORT.md), [`IADR-0008`](adr/IADR-0008-p7-full-mcp-decisions.md))
- **Решения и отклонения:** [`adr/IADR-0009-p8-desktop-ui-decisions.md`](adr/IADR-0009-p8-desktop-ui-decisions.md)
- **Руководство пользователя:** [`P8_USER_GUIDE.md`](P8_USER_GUIDE.md)

---

## 1. Что сделано

Desktop UI реализован как in-process контроллер `DesktopApp` поверх `PixoraApp` + локальный loopback web-shell (`app.html`): браузер показывает SPA, все действия идут через Rust-контроллер по `POST /api/*` с токеном `X-Pixora-Token` из URL fragment. Новый крейт `pixora-desktop` не имеет внешних зависимостей, `unsafe`, `pixora-core`/`pixora-mcp` и файлового I/O документов; вся правда о документе — в приложении.

### 1.1. Application Shell и store/reducer

- `src/state.rs`: `UiState`, `UiSettings` (тема, язык, UI scale 0.75–2.0, reduce motion, high contrast, grid/onion, подтверждения, workspace roots, MCP profile/confirmation policy/HTTP поля), `ToolOptions`, `ViewState` (zoom/pan/anchor/clamp, screen↔canvas), `DocumentTab` (info/context/layers/timeline/palette/selection/history/playback/view/gesture/tool_preview/staged_preview/токены/`tiles_valid`/`last_staged`), `Toast`, `DialogState`, `AiState`, `QueryCounters`, `UiError` (`code/message/details/retryable`, локализация по коду).
- `src/controller.rs`: `DesktopApp::from_app` поднимает ui-principal `ui_desktop`, запрашивает `get_capabilities` и `subscribe` (с `include_tasks`/`include_workspace`). `load_document` полностью загружает вкладку; `poll` обрабатывает события `subscribe/poll_events` (лимит ≤ `policy.limits.max_page_size`), `list_tasks` и `get_playback_state`.
- `refresh_after_commit` — инкрементальный reducer: пиксельные коммиты (`dirty_region`) не перечитывают layers/timeline; структурные изменения — перечитывают context/layers/timeline; изменения без `dirty_region` (теги, rename, свойства слоёв, cel-изменения) обновляют layers/timeline; `selection_changed`/`palette_changed` — только соответствующие кэши. `TransactionCommitted` без `dirty` (API не включает сводку в это событие) делает только `refresh_info` + инвалидацию тайлов, панели обновляет `DocumentCommitted`; повторы дедуплицируются по ревизии.
- `i18n.rs`: таблицы ru/en (меню, действия, панели, 12 инструментов, опции, статус, AI Activity, диалоги, темы, roots, подсказки) и шаблоны локализации ошибок по стабильным кодам (`WRITE_LEASE_HELD`, `LEASE_REVOKED`, `REVISION_CONFLICT`, `LAYER_LOCKED`, `UNSAVED_CHANGES`, `PATH_NOT_ALLOWED`, `NEEDS_CONFIRMATION`, `TASK_NOT_CANCELLABLE` и др.).
- `command_catalog` (команды меню/панелей + `tool.*` с шорткатами и причинами недоступности), `execute_command`, `handle_shortcut`, `snapshot` (полный JSON для SPA/тестов), `web_command` (фасад всех UI-эндпоинтов).

### 1.2. Canvas View (CPU) и клиентский кэш

- `src/canvas.rs`:
  - `TileCache` — LRU по байтам (бюджет 24 МиБ), ключ `(document_id, frame_id, tx, ty, render_token)`, `get`/`peek`/`insert`, `invalidate_document`/`invalidate_frame`/`invalidate_region` (по пересечению с dirty region и кадрами)/`retain_frames`, `stats` (tiles/bytes/hits/misses/evictions).
  - `compose_viewport` — детерминированный CPU-композитор: backdrop вне холста, checkerboard 8×8 для прозрачных пикселей, source-over тайлов с nearest-neighbor (`zoom` — экранных пикселей на пиксель холста), оверлеи: сетка по canvas-шагам, пунктирная рамка выделения, рамка ToolPreview, курсор кисти, рамка AI staged (2px). PNG — `pixora_app::encode_png_rgba` (stored DEFLATE).
  - `preview_bounds` для ToolPreview, `encode_viewport_png`.
- `render_canvas_frame`/`render_canvas`: пока `tiles_valid` и видимые тайлы в кэше — **0 вызовов `get_render_tiles`** (pan/zoom по кэшу). После инвалидации событиями/сменой кадра/onion/staged — probe одного видимого тайла; при том же render-token кэш переиспользуется, при новом — кэш документа сбрасывается и видимый набор перезапрашивается. Pan в новые тайлы запрашивает только отсутствующие координаты; неожиданная смена токена ведёт к полному перезапросу. Возвращаются `scene_token`/`render_token`/`staged`/`tiles`/`cache`/`selection_bounds`/`tool_preview_bounds`/PNG base64.
- SPA: `<img>` с PNG (`image-rendering: pixelated`), viewport в устройственных пикселях (`devicePixelRatio`, clamp 1..2, максимум 4096) с отображением в CSS-размере; wheel-zoom вокруг курсора, drag-pan средней кнопкой/`Alt`, pointer down/move/up (троттлинг move 30 мс), Escape-отмена.

### 1.3. Input System, инструменты и Interactive Facade

- `pointer_down/move/up/cancel` пересчитывают screen→canvas по `ViewState` и вызывают `begin_tool_session`/`tool_pointer`/`tool_end`/`tool_cancel`; параметры собираются из `ToolOptions` (size/opacity/ink/brush_shape/tolerance/contiguous/sample_merged/selection_operation/move_mode) и FG-цвета `EditingContext`.
- Поддержаны все 12 инструментов: `pencil`, `eraser`, `eyedropper`, `paint_bucket`, `line`, `rectangle`, `filled_rectangle`, `ellipse`, `filled_ellipse`, `selection`, `move` (auto→pixels при непустом выделении, иначе cel; явные `pixels`/`cel`), `zoom`.
- `zoom` не мутирует документ: локальный `ViewState::set_zoom_around` + `apply_view_intent`; `eyedropper` обновляет FG из `sample.picked`; отмена жеста (`pointer_cancel`/Escape) откатывает транзакцию жеста; повторный down/move без жеста даёт `SESSION_NOT_FOUND` с сохранением состояния.
- Модификаторы (`shift/alt/ctrl`) передаются в pointer-события; drag-pan и wheel-zoom обрабатываются в SPA; `handle_shortcut` покрывает все 12 инструментов и команды меню/таймлайна/истории.

### 1.4. Панели и команды

- **Layers:** create (image/group), select, rename, visibility, opacity, blend mode, properties (`patch` locked/continuous/collapsed/clipping), move, delete с подтверждением (`NEEDS_CONFIRMATION` при `confirm=false`).
- **Timeline:** frames create/duplicate/delete (с подтверждением)/select/duration, теги create/update (top-level поля или `patch`)/delete, playback play/pause/stop/step/speed/mode, onion skin (настройки типа/позиции/кадров/opacity/loop_tag прокидываются в `get_render_tiles.options.onion_skin`), cel-сетка и статус в SPA.
- **Palette:** `create_palette`, `add/set/remove_palette_color` (remove с подтверждением), `select_palette_color` (для indexed — `palette_index`), `set_color` FG/BG, `swap_colors`, создание reference-палитры для rgba.
- **Selection/history:** `create_selection` (через инструмент/жест), `clear/invert/delete_selection_content` (с подтверждением), `move_selection`, `undo/redo`, `undo_ai`.
- **Properties/Status Bar:** свойства слоя/кадра/выделения/документа, cursor/zoom/layer/frame/revision/saved/lease/tasks — в `snapshot` и SPA.
- **Диалоги:** new/open (File Browser с roots, добавление root, навигация по папкам, фильтр расширений, root-jail)/save as (подтверждение перезаписи)/export (PNG/GIF/Sheet/ASE/JSON + preview + overwrite-подтверждение)/confirm/recovery (пустой журнал)/settings (тема, язык, UI scale, high contrast, reduce motion, grid, onion, подтверждения, roots; MCP profile/policy отображаются справочно).

### 1.5. AI Activity, lease, takeover, staged preview

- Lease читается из `get_document_info.lease.holder {kind, transaction_id, expires_at, label}` (исправлены `DocumentTab::lease_holder_kind`/`lease_transaction_id`).
- При AI lease (`mcp`/`system`) `ensure_editable`/`edit_blocked_reason` возвращают `WRITE_LEASE_HELD` (retryable, с деталями lease) для инструментов/editing/undo/redo/save; команда каталога `tool.pencil` и др. disabled с причиной; UI показывает баннер, локализованный тост и блокирует кнопки. Zoom/pan/playback/read-only панели остаются доступны.
- `takeover` → `revoke_write_lease(document_id, transaction_id, reason=user_takeover)`, очистка staged/предпросмотра, poll обрабатывает `TransactionLeaseRevoked/TransactionRolledBack/DocumentLeaseChanged`; агент получает `LEASE_REVOKED` на commit/staging.
- **Staged preview:** добавлен `PixoraApp::read_view_scoped(..., allow_ui_staged)` и параметр `include_staged=true` для `get_document_preview`/`get_render_tiles`. Только `PrincipalKind::Ui` может читать staged-состояние активной AI-транзакции (read-only); staging/запись остаются owner-only, MCP/прочие principal’ы без флага получают `TRANSACTION_NOT_OWNER` (существующие P3/P5 тесты зелёные). `DesktopApp::viewport_params`/`staged_preview` передают `transaction_id` + `include_staged=true` при AI lease; Canvas показывает staged-тайлы и magenta-рамку; takeover/rollback/expiry/commit сбрасывают staged и `tiles_valid`.
- `recent_actions` — записи истории с `origin.kind="mcp"`; `undo_ai` отменяет только верхнюю AI-запись (при верхней UI-записи — `INVALID_ARGUMENT`); `cancel_task`/`ai.stop_task`, список задач и ошибки `TaskFailed/TaskCancelled` в AI Activity; счётчики staged-операций (`staged_operation_count`, `last_staged_operation`) обновляются по `TransactionStaged`.
- `recovery_entries()` — пустой список v1.0.

### 1.6. Web-shell, безопасность, CLI

- `src/web.rs`: `WebConfig` (`token`, лимиты тела 1 МиБ / заголовков 16 КиБ), `WebRequest`/`WebResponse`, `handle_web_request`, `WebServer` (`bind`, `bind_loopback`, `serve_one`, `serve`, `url`, `local_addr`, `token`, `desktop`). Bind только `127.0.0.1`/`::1` (non-loopback → ошибка).
- Обработка: GET/HEAD только `/`, `/index.html`, `/favicon.ico`; `/api/*` только POST (иначе 405); `Host` обязателен и только loopback; `Origin` (если есть) только loopback; ровно один `X-Pixora-Token`, constant-time; query-токен игнорируется; `Content-Type` только `application/json*` (иначе 415); тело > лимита → 413; битый/не-объектный JSON → 400 `INVALID_JSON`; неизвестный endpoint/ошибка контроллера → 200 `{ok:false,error}`; заголовки `Cache-Control: no-store`, `X-Content-Type-Options: nosniff`, без CORS; `Connection: close`, таймауты 10 с, лимит строк/заголовков (431).
- `app.html` (встроен `include_str!`): SPA без внешних ресурсов — меню/вкладки/toolbar+options/canvas/layers/palette/timeline (playback, onion, cel-сетка)/properties/AI Activity/status bar/тосты/модальные диалоги; темы dark/light/system + high-contrast + reduce-motion; ru/en; aria-роли/подписи/focus-visible. `leaseInfo` нормализует `lease.holder`; DPI через `devicePixelRatio`.
- `src/main.rs`: CLI `pixora-desktop [--workspace] [--bind] [--port] [--token] [--log-level] [--version] [--help]`; валидация (loopback, токен ≥16, порт, уровень логов) → exit 2 в stderr; `--workspace` регистрируется как writable root; URL с `#token=...` в stdout.

### 1.7. Archtests

- `crates/pixora-archtests/tests/dependency_rules.rs`: `pixora-desktop` добавлен в обязательные крейты; новые тесты:
  - `desktop_crate_depends_only_on_app_observability_and_testkit` — normal-зависимости ровно `pixora-app` + `pixora-observability`, dev — `pixora-testkit`, без внешних крейтов и `pixora-core`;
  - `desktop_sources_use_application_api_only` — в `crates/pixora-desktop/src` запрещены `pixora_core`, `pixora_mcp`, `pixora_testkit`, `std::process::Command`.
- Итого archtests: **11/11**.

---

## 2. Закрытие задач P8-01…P8-07

| Задача | Содержание | Результат |
|---|---|---|
| **P8-01** | Крейт `pixora-desktop`, store/reducer, i18n, настройки, команды/шорткаты, диалоги | `state.rs`, `i18n.rs`, `controller.rs` (`load_document`, `refresh_after_commit`, `command_catalog`, `execute_command`, `handle_shortcut`, `snapshot`), `p8_shell.rs` (6) |
| **P8-02** | Canvas View: tile LRU, CPU-композитор, zoom/pan, оверлеи, PNG, инкрементальный сбор тайлов, DPI | `canvas.rs`, `render_canvas_frame`/`fetch_tiles`, SPA Canvas (`devicePixelRatio`), `p8_canvas.rs` (4), `p8_goldens.rs` (3) |
| **P8-03** | Input System + Interactive Facade: pointer-жесты, 12 инструментов, zoom/eyedropper, cancel/rollback | `controller.rs` (`pointer_*`, `select_tool`, `update_tool_options`, `takeover`/`undo_ai`/`staged_preview`), `p8_tools_parity.rs` (4) |
| **P8-04** | Панели Layers/Timeline/Palette/Properties/Status Bar и команды | команды контроллера + SPA, `p8_shell.rs`, `p8_dialogs_web.rs` (web facade) |
| **P8-05** | AI Activity/lease/takeover/staged preview/Undo AI/задачи | `controller.rs` + `pixora-app` `read_view_scoped`/`include_staged`, `p8_ai_activity.rs` (2) |
| **P8-06** | Web-shell, SPA, диалоги, CLI, безопасность | `web.rs`, `app.html`, `main.rs`, `p8_dialogs_web.rs` (3), unit-тесты `web.rs` (2) |
| **P8-07** | Тесты, golden, B10/B12, archtests, документация | `p8_*.rs`, `tests/goldens/p8_canvas_*.png` (3), `p8_benchmarks.rs` (ignored), archtests +2 (11/11), `P8_PLAN.md`, этот отчёт, `IADR-0009`, `P8_USER_GUIDE.md`, README |

---

## 3. Карта созданных/изменённых файлов P8

```
Cargo.toml                                      # + crates/pixora-desktop
crates/pixora-desktop/Cargo.toml                # NEW: зависимости только pixora-app + pixora-observability (dev testkit)
crates/pixora-desktop/src/lib.rs                # NEW: forbid(unsafe), модули/re-экспорты
crates/pixora-desktop/src/state.rs              # NEW: UI store, settings, ViewState, ToolOptions, DocumentTab, AiState, счётчики
crates/pixora-desktop/src/i18n.rs               # NEW: ru/en строки и шаблоны ошибок по кодам
crates/pixora-desktop/src/canvas.rs             # NEW: TileCache LRU, compose_viewport, оверлеи, PNG
crates/pixora-desktop/src/controller.rs         # NEW: DesktopApp (команды, reducer, tools, canvas, AI Activity, dialogs, web_command)
crates/pixora-desktop/src/web.rs                # NEW: loopback HTTP handler + TCP сервер + тесты
crates/pixora-desktop/src/app.html              # NEW: встроенная SPA (canvas, панели, диалоги, темы, i18n, DPI)
crates/pixora-desktop/src/main.rs               # NEW: CLI pixora-desktop
crates/pixora-desktop/tests/common/mod.rs       # NEW: TestUi/агентские хелперы
crates/pixora-desktop/tests/p8_shell.rs         # NEW: shell/store/команды/панели/workspace (6)
crates/pixora-desktop/tests/p8_canvas.rs        # NEW: LRU/compositor/ViewState/render_canvas + инкрементальность (4)
crates/pixora-desktop/tests/p8_tools_parity.rs  # NEW: parity всех инструментов, zoom/eyedropper, cancel (4)
crates/pixora-desktop/tests/p8_ai_activity.rs   # NEW: lease/баннер/staged/takeover/undo_ai/rollback/expiry/tasks (2)
crates/pixora-desktop/tests/p8_dialogs_web.rs   # NEW: безопасность web-shell, TCP, CLI smoke, web facade (3)
crates/pixora-desktop/tests/p8_goldens.rs       # NEW: golden Canvas View (3)
crates/pixora-desktop/tests/goldens/p8_canvas_scene.png      # NEW golden 256x256 (262 488 Б)
crates/pixora-desktop/tests/goldens/p8_canvas_overlays.png   # NEW golden 192x192 (147 726 Б)
crates/pixora-desktop/tests/goldens/p8_canvas_ai_staged.png  # NEW golden 192x192 (147 726 Б)
crates/pixora-desktop/tests/p8_benchmarks.rs    # NEW: ignored B10/B12 (6 замеров)
crates/pixora-app/src/app.rs                    # read_view_scoped + allow_ui_staged (только чтение для PrincipalKind::Ui)
crates/pixora-app/src/ops_preview.rs            # include_staged=true → read_view_scoped
crates/pixora-app/src/ops_render.rs             # include_staged=true → read_view_scoped
crates/pixora-archtests/tests/dependency_rules.rs # + desktop в required; +2 archtest (11)

Documentation/Implementation/P8_PLAN.md
Documentation/Implementation/P8_CORE_REPORT.md
Documentation/Implementation/P8_USER_GUIDE.md
Documentation/Implementation/adr/IADR-0009-p8-desktop-ui-decisions.md
Documentation/Implementation/README.md
README.md
```

---

## 4. Реализованные контракты (кратко)

### 4.1. Web-shell API

- `POST /api/<endpoint>` с `X-Pixora-Token`; тело — JSON-объект (пустое тело допускается); ответ `{"ok":true,"data":...}` или `{"ok":false,"error":{code,message,localized_message,retryable,details?}}` (HTTP 200 для ошибок приложения).
- Эндпоинты: `state`, `poll`, `canvas`, `command`, `key`, `tool/select`, `tool/options`, `view/update`, `pointer/down|move|up|cancel`, `document/new|open|save|close|activate|export|export_preview`, `layer/select|create|delete|rename|move|visibility|opacity|blend|properties`, `frame/select|create|duplicate|delete|duration`, `tag/create|update|delete`, `palette/select|color|swap|add|remove|set_color|create`, `selection/clear|invert|delete_content|move`, `history/undo|redo`, `playback/play|pause|stop|step|speed|mode`, `settings/update|reset`, `roots/list|add|remove|files`, `ai/takeover|cancel_task|undo|staged_preview`, `dialog/open|close`, `toast/dismiss`, `recovery/list`.
- Безопасность/статусы: 200/204/400 (`INVALID_JSON`)/401 (`UNAUTHORIZED`)/403 (`FORBIDDEN` host/origin)/404/405 (`METHOD_NOT_ALLOWED`)/413 (`PAYLOAD_TOO_LARGE`)/415 (`UNSUPPORTED_MEDIA_TYPE`)/431; заголовки `Cache-Control: no-store`, `X-Content-Type-Options: nosniff`; CORS отсутствует; токен никогда не возвращается в теле/HTML.

### 4.2. CLI

- `pixora-desktop [--workspace <dir>] [--bind 127.0.0.1|[::1]] [--port 0..65535] [--token <≥16>] [--log-level warn|info|error] [--version] [--help]`.
- Успешный старт: `Pixora Desktop UI: http://127.0.0.1:<port>/#token=<token>` в stdout; ошибка → сообщение в stderr, exit 2. `--version` → `pixora-desktop 0.1.0`.

### 4.3. Canvas/тайлы

- `get_render_tiles` вызывается только при отсутствии валидного кэша/недостающих тайлах; при `tiles_valid=true` и наличии всех видимых координат — 0 вызовов (pan/zoom по кэшу).
- `TileCache` бюджет 24 МиБ, ключ включает render-token; инвалидация по document/frame/region; оверлеи детерминированы (golden).

### 4.4. AI Activity

- Lease `{holder:{kind, transaction_id, expires_at, label}}`; `WRITE_LEASE_HELD` (retryable) блокирует редактирование; `takeover` → `LEASE_REVOKED` для агента; `staged preview` — read-only через `include_staged=true` только для UI principal; `undo_ai` только для верхней AI-записи; сброс staged-счётчиков при освобождении lease.

---

## 5. Отклонения и ограничения

1. **Loopback web-shell вместо нативного GPU-окна:** следствие запрета внешних зависимостей и `unsafe`; Canvas View использует CPU-компоновку и PNG-блит, DPI учитывается в SPA (`devicePixelRatio`). Автоматизации в реальном браузере нет: проверяются `handle_web_request`, реальный TCP-сервер, реальный процесс CLI и контракт `app.html`; ручной браузерный smoke — в P9.
2. **`include_staged=true` — расширение Preview/Render API** для `PrincipalKind::Ui` (read-only staged preview активной AI-транзакции). Без флага поведение owner-only сохранено (P3/P5 тесты `TRANSACTION_NOT_OWNER` зелёные).
3. **Встроенный MCP endpoint / attached RPC не подключён к Desktop:** настройки отображают `mcp_profile`, `mcp_confirmation_policy`, `mcp_http_*`, но endpoint запускается отдельным `pixora-mcp --transport http`; `--attach`/`--instance` и встроенный AppHost RPC остаются ограничением (P7/P8), интеграция/упаковка — P9. Legacy MCP, долгоживущие SSE, синхронные файловые экспорт/импорт и фоновые file-задачи — ограничения P7 сохраняются.
4. **Recovery journal пуст (v1.0):** диалог восстановления показывает пустой список; дисковый autosave/recovery — P9.
5. **Инкрементальность:** эвристика по `dirty` (см. IADR-0009 §2.5); пиксельные коммиты не тянут layers/timeline (тест), но комбинированный коммит «пиксели + изменение свойств слоя» в одном `DocumentCommitted` может обновить панель слоёв только при следующем структурном коммите.
6. **Виртуализация/IME/drag-and-drop:** панели опираются на страницы API (`max_page_size`), SPA ограничивает отрисовку кадров/слоёв/cel-сетки; IME/drag-and-drop — штатное поведение браузера; кастомных обработчиков нет.
7. **Производительность:** CPU-компоновка и stored-DEFLATE PNG в debug-профиле дают десятки миллисекунд на кадр (см. §6); оптимизации PNG/компоновки/рендера и профилирование под нагрузкой — P9. Шахматка прозрачности фиксированная (настраиваемые цвета/клетка — задел).
8. **P6/P7 ограничения сохраняются:** PNG без 16-bit/Adam7, GIF только экспорт, stored DEFLATE, синхронные экспорт/импорт и т.д. (см. `P6_CORE_REPORT.md` §5, `P7_CORE_REPORT.md` §5).

---

## 6. Проверки и бенчмарки

### 6.1. Автотесты

- `cargo fmt --all -- --check` — чисто.
- `cargo clippy --workspace --all-targets --locked -- -D warnings` — чисто.
- `cargo test --workspace --all-targets --locked` — **419 passed, 0 failed, 9 ignored**.
  - `pixora-desktop`: **24 passed + 1 ignored** (unit `web.rs` 2; `p8_shell` 6; `p8_canvas` 4; `p8_tools_parity` 4; `p8_ai_activity` 2; `p8_dialogs_web` 3; `p8_goldens` 3; `p8_benchmarks` 1 ignored).
  - `pixora-archtests`: **11/11** (+2 P8-теста).
  - Остальные крейты (core/app/mcp/observability/testkit) — без регрессий; `pixora-app` включает новый путь `read_view_scoped`/`include_staged`.
- `cargo doc --workspace --no-deps --locked` — без ошибок.
- `scripts/check.ps1` — **All checks passed** (fmt, clippy, tests, doc).
- Golden PNG созданы и повторно проверены (Matched): `p8_canvas_scene.png`, `p8_canvas_overlays.png`, `p8_canvas_ai_staged.png`.

### 6.2. Smoke-бенчмарки B10/B12

Команда: `cargo test -p pixora-desktop --test p8_benchmarks -- --ignored --nocapture`. Debug test profile, 19.12.2026, числа зависят от окружения (не CI-порог):

| Бенчмарк | Итерации | median | p95 |
|---|---|---|---|
| `p8_b10_compose_viewport_512_overlays` (компоновка 512×512 + оверлеи) | 40 | 37.84 мс | 40.59 мс |
| `p8_b10_pan_render_canvas_256_cached` (pan по кэшу, 0 запросов `get_render_tiles`) | 40 | 33.19 мс | 39.95 мс |
| `p8_b10_zoom_render_canvas_256_cached` (zoom по кэшу, 0 запросов) | 40 | 38.74 мс | 40.99 мс |
| `p8_b12_export_preview_png_256` (preview frame PNG 256×256) | 25 | 45.93 мс | 54.33 мс |
| `p8_b12_export_png_artifact_256` (export_png artifact 256×256) | 15 | 52.67 мс | 55.02 мс |
| `p8_b12_staged_preview_png_256` (staged preview в транзакции) | 15 | 97.73 мс | 105.06 мс |

B10 tile cache stats после pan/zoom: `{"bytes":1048576,"tiles":64,"hits":746,"misses":0,"evictions":0,"max_bytes":25165824}` — pan/zoom не вытесняли тайлы и не вызывали `get_render_tiles`; B12 staged preview ожидаемо дороже (рендер без кэша + staging-операции).

---

## 7. Открытые вопросы / следующий шаг

- **P9 — Integration · Hardening · Release:** полный регресс S01–S28, fuzz/soak, оптимизация PNG/компоновки/рендера по B10–B12, встроенный MCP endpoint/attached-режим и упаковка Desktop, ручной браузерный E2E smoke, дисковый recovery journal, синхронизация архитектурной документации с фактическими отклонениями (включая `include_staged` и web-shell).
- Открытых дефектов уровня блокеров в P8 нет; все тесты и `scripts/check.ps1` зелёные.
