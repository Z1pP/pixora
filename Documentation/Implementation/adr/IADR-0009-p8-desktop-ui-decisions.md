# IADR-0009 — Решения P8: Desktop UI (in-process контроллер + loopback web-shell, CPU Canvas View, AI Activity)

- **Статус:** Accepted (19.12.2026)
- **Этап:** P8 — Desktop UI
- **Основание:** `Documentation/Architecture/17_UI_ARCHITECTURE.md`, `19_TESTING_ARCHITECTURE.md`, `12_APPLICATION_API.md`, `21_DEVELOPMENT_ROADMAP.md` (§P8)
- **Связанные решения:** [IADR-0004](IADR-0004-p3-application-api-decisions.md) (Application API/lease), [IADR-0006](IADR-0006-p5-tool-engine-animation-rendering-cache.md) (tool sessions, render tiles), [IADR-0007](IADR-0007-p6-file-format-engine-decisions.md) (файлы/экспорт), [IADR-0008](IADR-0008-p7-full-mcp-decisions.md) (MCP-ограничения)

## 1. Контекст

P8 требует Desktop-приложение поверх `PixoraApp` in-process: Canvas View на `get_render_tiles` с клиентским LRU и оверлеями, все 12 инструментов через Interactive Facade, панели Layers/Timeline/Palette/Properties/Status Bar, AI Activity с lease/takeover/staged preview/Undo AI, файловые диалоги поверх workspace roots, настройки, локализацию, темы, доступность, golden screenshots и B10/B12.

Ограничения проекта: нулевые внешние зависимости, `#![forbid(unsafe_code)]`, `pixora-desktop` не может зависеть от `pixora-core`/`pixora-mcp` и использовать `std::process::Command`/файловый I/O документов в `src`; вся правда о документе — в `PixoraApp`.

## 2. Решения

### 2.1. Крейт и границы зависимостей

- Добавлен workspace-крейт `pixora-desktop` (`lib` + bin `pixora-desktop`).
- Зависимости: только `pixora-app` + `pixora-observability`; dev — `pixora-testkit`. Нет внешних крейтов, нет `pixora-core`, нет `unsafe`.
- `pixora-archtests` расширены: `desktop_crate_depends_only_on_app_observability_and_testkit` и `desktop_sources_use_application_api_only` (запрет `pixora_core`, `pixora_mcp`, `pixora_testkit`, `std::process::Command` в `src`); всего 11 тестов.
- Вся работа с документом, историей, файлами, экспортом, задачами и рендер-тайлами идёт через `PixoraApp::execute` из `DesktopApp`; `pixora-desktop` не содержит геометрии/пиксельных алгоритмов/форматов.

### 2.2. `DesktopApp` — in-process UI-контроллер

- `DesktopApp` владеет `PixoraApp` (или оборачивает переданный `from_app`), ui-principal’ом `ui_desktop` (scopes UI, включая `lease:revoke`), логгером `pixora-observability`, `UiState`, `TileCache` и id подписки на события.
- `UiState` хранит только presentation/cache: настройки, вкладки (`DocumentTab`: info, context, layers, timeline, palette, selection, history, playback, view, gesture, tool_preview, staged_preview, render-токены, `tiles_valid`), тосты, диалог, AI-сводку и `QueryCounters`.
- `load_document` делает полную загрузку вкладки; `refresh_after_commit` — инкрементальный reducer по `EventRecord.data.dirty`. `UiError` сохраняет стабильный `code`/`details`/`retryable`; локализация — по коду (`i18n::error_template`), не по английскому `message`.
- Команды/шорткаты (`command_catalog`, `execute_command`, `handle_shortcut`) проверяют доступность по lease/selection/history; ошибки структурированы и попадают в тосты.

### 2.3. Loopback web-shell вместо нативного окна

- Поскольку внешние GUI-крейты и `unsafe` запрещены, роль окна выполняет локальный HTTP-shell: `WebServer` слушает только `127.0.0.1`/`::1`, отдаёт встроенный `app.html` (`include_str!`) и принимает `POST /api/*` в формате `{ok:true,data}|{ok:false,error}`.
- Безопасность: `Host` обязателен и только loopback; `Origin` (если есть) только loopback; `/api/*` требует ровно один `X-Pixora-Token`, сравнение constant-time; токен генерируется на запуск (64 hex) и печатается в URL fragment `#token=...` (не в query); `Cache-Control: no-store`, `X-Content-Type-Options: nosniff`, без CORS; лимиты тела (1 МиБ) и заголовков (16 КиБ); статусы 200/204/400/401/403/404/405/413/415/431; таймауты сокета 10 с; `Connection: close`.
- SPA `app.html` — самодостаточные HTML/CSS/JS без внешних ресурсов: меню, вкладки, toolbar/tool options, Canvas `<img>` с PNG, Layers, Palette, Timeline (frames/tags/cel-сетка/playback/onion), Properties, AI Activity, Status Bar, тосты, модальные диалоги (new/open с File Browser/save as/export с preview/settings/confirm/recovery), темы (dark/light/system + high-contrast), ru/en i18n, aria-роли, видимый focus, reduce-motion.
- CLI: `pixora-desktop [--workspace <dir>] [--bind 127.0.0.1|[::1]] [--port 0..65535] [--token >=16] [--log-level warn|info|error] [--version] [--help]`; `--workspace` регистрируется как writable root; ошибки валидации — exit 2 в stderr; URL печатается в stdout.

### 2.4. Canvas View (CPU)

- `canvas.rs` содержит клиентский `TileCache` (LRU по байтам, бюджет 24 МиБ, ключ `(document_id, frame_id, tx, ty, render_token)`, `get`/`peek`/`insert`, инвалидация документа/кадра/региона по пересечению с dirty region, `retain_frames`, статистика hits/misses/evictions/bytes).
- `compose_viewport` — детерминированный CPU-композитор: тёмный backdrop вне холста, checkerboard 8×8 для прозрачных пикселей, source-over тайлов с nearest-neighbor (`zoom` — экранных пикселей на пиксель холста, `pan` — позиция (0,0)), оверлеи: сетка по canvas-шагам, пунктирная рамка выделения, рамка ToolPreview, курсор кисти, рамка AI staged. PNG кодируется `pixora_app::encode_png_rgba` (stored DEFLATE, детерминированно).
- Протокол загрузки тайлов: пока `tiles_valid` и все видимые координаты есть в кэше, `render_canvas_frame` не вызывает `get_render_tiles` (pan/zoom по кэшу бесплатны по API). При невалидности (события коммита/lease/staged, смена кадра/onion/staged) делается probe одного видимого тайла; если render-token не изменился, кэш переиспользуется, иначе кэш документа сбрасывается и видимый набор перезапрашивается. Pan в новые тайлы запрашивает только недостающие координаты; неожиданная смена токена ведёт к полному перезапросу видимого набора.
- DPI: SPA запрашивает viewport в устройственных пикселях (`devicePixelRatio`, clamp 1..2, максимум 4096) и отображает PNG с CSS-размером `width/dpr`; `image-rendering: pixelated`; координаты указателя переводятся через фактический размер viewport. Масштаб UI (`ui_scale`) задаётся отдельно через `rem`-базу.

### 2.5. Инкрементальный reducer и особенности dirty-сводки

- `EventRecord.data.dirty` не содержит отдельных флагов для тегов/переименования слоёв/свойств слоёв; `structure_changed` выставляется только для слоёв/кадров/плана структуры. Поэтому в `refresh_after_commit`:
  - `structure_changed=true` — перечитываются context, layers, timeline (+ history при `DocumentCommitted`), selection/palette по флагам;
  - без `dirty_region` и без `structure_changed` (теги, rename, свойства слоёв, cel-изменения) — перечитываются layers/timeline (или только недостающее); при `selection_changed` — только selection; при `palette_changed` — только palette;
  - пиксельные изменения (`dirty_region` есть) — только `get_document_info` + history (и инвалидация затронутых тайлов), без `get_layers`/`get_timeline`.
- `TransactionCommitted` в API не несёт `dirty` (в отличие от `DocumentCommitted`): при отсутствии `dirty` он делает только `refresh_info` + инвалидацию тайлов, а панели обновляет следующий `DocumentCommitted`; дедупликация по `revision`.
- Инвалидация тайлов: при structure/palette — весь документ; при `dirty_region` — только пересекающиеся тайлы затронутых кадров; cached pan/zoom тестируются счётчиками.

### 2.6. Инструменты и AI Activity

- Pointer-события `DesktopApp` (`pointer_down/move/up/cancel`) пробрасывают canvas-координаты (screen→canvas по `ViewState`) в `begin_tool_session`/`tool_pointer`/`tool_end`/`tool_cancel`; параметры инструмента собираются из `ToolOptions` (size/opacity/ink/brush shape/tolerance/contiguous/sample merged/selection op/move mode) и FG-цвета контекста. Отмена (Escape/`pointer_cancel`) откатывает транзакцию жеста. Zoom-инструмент сохраняет точку под якорем и отправляет `apply_view_intent`; eyedropper обновляет FG из `sample.picked`.
- AI lease читается из `get_document_info.lease.holder {kind, transaction_id, expires_at, label}`. При `kind in {mcp, system}` UI блокирует инструменты/editing/undo/redo/save (`WRITE_LEASE_HELD`, retryable, локализованный тост), оставляя zoom, pan, playback, read-only панели.
- **Расширение Application API для staged preview:** `PixoraApp::read_view_scoped(..., allow_ui_staged)` и параметр `include_staged=true` у `get_document_preview`/`get_render_tiles` разрешают **только** `PrincipalKind::Ui` читать staged-состояние активной AI-транзакции для read-only превью (staging/запись по-прежнему owner-only; MCP и прочие principal’ы без флага получают `TRANSACTION_NOT_OWNER`, что покрыто существующими P3/P5 тестами). `DesktopApp::viewport_params` и `staged_preview` передают `include_staged=true` при активном AI lease и `transaction_id`.
- `takeover` вызывает `revoke_write_lease` (UI имеет `lease:revoke`), очищает staged-состояние и после poll разблокирует редактирование; агент получает `LEASE_REVOKED` на commit/staging. Освобождение lease (commit/rollback/expiry/takeover) сбрасывает `staged_operation_count`/`last_staged_operation`/`staged_preview`; события `TransactionRolledBack/Revoked/Expired` дополнительно сбрасывают staged-тайлы и `tiles_valid`.
- `undo_ai` выполняет `undo`, только если `can_undo` и верхняя запись истории имеет `origin.kind="mcp"`; иначе `INVALID_ARGUMENT`/`NOTHING_TO_UNDO`. `recent_actions` — AI-записи активной ветки истории. `ai/tasks` обновляется из `list_tasks`; `cancel_task`/`ai.stop_task` работают через API (`TASK_NOT_CANCELLABLE` для завершённых).
- Журнал восстановления в v1.0 отсутствует: `recovery_entries()` возвращает пустой список, диалог показывает локализованное сообщение.

### 2.7. Локализация, темы, доступность

- `i18n.rs`: таблицы строк ru/en, ключи для меню/действий/панелей/инструментов/опций/статуса/AI/диалогов; шаблоны ошибок по стабильным кодам (`WRITE_LEASE_HELD`, `LEASE_REVOKED`, `REVISION_CONFLICT`, `LAYER_LOCKED`, `UNSAVED_CHANGES`, `PATH_NOT_ALLOWED` и др.); неизвестный код — fallback `message [CODE]`.
- Темы: dark/light/system (system применяется по `prefers-color-scheme` в SPA), high-contrast, reduce-motion; цвета UI отделены от цветов документа; шахматка прозрачности фиксированная (настраиваемость цветов/клетки — задел на P9).
- Доступность: aria-роли (`menubar`, `tablist`, `toolbar`, `dialog`, `status`, `alert`), aria-label/aria-pressed/aria-selected, focus-visible стили, клавиатурные шорткаты, тосты `aria-live="polite"`, подписи к иконкам, текстовые индикаторы visible/locked/lease (не только цвет).

## 3. Отклонения от архитектуры/плана

1. **Нативное окно/GPU-презентация заменены loopback web-shell + CPU PNG-блитом.** Причины: нулевые внешние зависимости, `unsafe` запрещён, нет GUI-крейта; Canvas View при этом использует `get_render_tiles`, клиентский LRU, zoom/pan, оверлеи, DPI и CPU-блит.
2. **`include_staged` — явное расширение Preview/Render API для UI principal.** Без него UI не мог отобразить staged-превью AI-транзакции, не нарушая owner-only доступ (P3-тесты требуют `TRANSACTION_NOT_OWNER` для UI без флага). Флаг разрешён только `PrincipalKind::Ui` и только на чтение.
3. **Инкрементальность опирается на эвристику по `dirty`**, так как сводка не флагует изменения тегов/свойств слоёв; пиксельные коммиты при этом не перечитывают layers/timeline (подтверждено счётчиками). Комбинированный коммит «пиксели + метаданные слоя» в одном `DocumentCommitted` может не обновить панель слоёв до следующего структурного изменения (редкий случай, UI-инструменты так не делают).
4. **Встроенный MCP endpoint/attached RPC не подключён к Desktop.** Настройки показывают `mcp_profile`/`mcp_confirmation_policy`/`mcp_http_*`, но HTTP endpoint по-прежнему запускается отдельным процессом `pixora-mcp --transport http`; attached-режим и встроенный AppHost endpoint остаются ограничением P7/P8 (P9 — интеграция/упаковка).
5. **Виртуализация и IME/drag-and-drop — минимальные:** панели используют страницы API (`max_page_size`), SPA ограничивает отрисовку кадров/слоёв/cel-сетки; IME/перетаскивание — штатное поведение браузера; автоматизации в реальном браузере нет (тесты покрывают handler, реальный TCP/CLI и контракт SPA).

## 4. Последствия и ограничения

- `pixora-desktop` — единственный UI-адаптер; `pixora-app` получил один узкий read-only параметр для trusted UI (`read_view_scoped` + `include_staged`), не меняющий owner-only запись и MCP-контракт.
- Web-shell — локальный (loopback), однопользовательский, с одним токеном на запуск; не заменяет полноценную аутентификацию ОС и не предназначен для сетевого доступа.
- `TileCache` ограничен 24 МиБ (LRU); тайлы staged-транзакций не кэшируются в SceneTileCache AppHost (как и в P5), но попадают в клиентский кэш под staged render-token и сбрасываются при инвалидации.
- CPU-компоновка и PNG в debug-профиле не оптимизированы под реальное время (B10/B12 smoke-числа зафиксированы в `P8_CORE_REPORT.md` §6); оптимизации PNG/компоновки/рендера — P9.
- Golden PNG Canvas View (`tests/goldens/p8_canvas_*.png`) детерминированы; при изменении рендера/оверлеев обновляются `PIXORA_UPDATE_GOLDENS=1`.
- Ограничения P6/P7 (синхронные file-экспорт/импорт, stored DEFLATE, PNG без 16-bit/Adam7, GIF только экспорт, legacy MCP выключен, долгоживущие SSE, recovery journal) сохраняются.

## 5. Ссылки

- План и отчёт: [`P8_PLAN.md`](../P8_PLAN.md), [`P8_CORE_REPORT.md`](../P8_CORE_REPORT.md), [`P8_USER_GUIDE.md`](../P8_USER_GUIDE.md)
- Индекс реализации: [`README.md`](../README.md)
- Архитектура: `17_UI_ARCHITECTURE.md`, `12_APPLICATION_API.md`, `13_MCP_ARCHITECTURE.md`, `19_TESTING_ARCHITECTURE.md`
