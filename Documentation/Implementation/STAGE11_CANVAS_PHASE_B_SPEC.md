# Stage 11 — Desktop Canvas View: Phase B вне lock и latest-wins: техническая спецификация

> **Статус:** реализовано (ветка `feature/stage11-canvas-phase-b`).
> **База:** Stage 10 (`main`, `fb28db2`). **Связанные:** `STAGE10_UI_PHASE_B_PREVIEW_SPEC.md` (паттерн two-phase split/latest-wins для UI preview), `12_APPLICATION_API.md` §12, `17_UI_ARCHITECTURE.md` §7, `STAGE11_CANVAS_PHASE_B_REPORT.md`.

## 1. Цель и границы

Продолжить разблокировку Desktop UI после Stage 10: `canvas_raw` (raw RGBA для SPA Canvas View) и `canvas` (JSON + PNG) ранее выполнялись целиком под `Mutex<DesktopApp>`, включая CPU-композитор вьюпорта `compose_viewport` и PNG-кодирование. На больших вьюпортах/при зуме и перетаскивании это блокировало остальные UI-запросы, `state`/`poll` и attached MCP-вызовы.

Что делается:

- Web-shell маршрутизирует `/api/canvas_raw` и `/api/canvas` через двухфазный split: Phase A под короткой блокировкой (обновление view patch, проверка/подкачка тайлов через `get_render_tiles` и клиентский `TileCache`, снимок видимых тайлов/оверлеев/метаданных), Phase B без блокировки (`compose_viewport` + для PNG-режима `encode_viewport_png`/base64), Phase C под короткой блокировкой (`canvas_renders += 1` для реально скомпонованного рендера, финализация метаданных).
- Latest-wins для Canvas View по `(target, document_id)` (`Raw`/`Png` независимы): более новый запрос вытесняет старый; вытесненный до Phase B не компонуется (`render_if_current() -> None`), вытесненный во время/после Phase B отбрасывает готовый результат в Phase C (`superseded: true`, без пикселей/PNG и без инкремента `canvas_renders`).
- SPA `apiFrame` распознаёт JSON-ответ `{ok:true,data:{superseded:true,...}}` и возвращает `null`; `refreshCanvas` тихо выходит без ошибки/тоста; существующий `canvasRequestSeq` guard сохраняется.

**Нецели:** перенос `get_render_tiles` (Application API с внутренним `SceneTileCache`) за пределы блокировки; изменение `TileCache`/`compose_viewport`/оверлеев/формата кадра; изменение Application API/MCP-каталога (68 инструментов, 126 операций, 9 шаблонов, 8 промптов), формата `.pixora`/PNG; вытесняющая отмена внутри `compose_viewport`; реальный браузерный E2E.

## 2. Controller API (`pixora-desktop::controller`)

Публичные типы (реэкспортированы из `pixora_desktop`):

- `CanvasRenderTarget::{Raw, Png}`; `as_str()` → `canvas_raw` / `canvas`; тег `0/1` для ключа поколений.
- `PreparedCanvasRender` — owned Phase-A capture (`Send`):
  - `document_id() -> &str`, `target() -> CanvasRenderTarget`, `width() -> u32`, `height() -> u32`, `metadata() -> &JsonValue` (базовый meta без `frame_png_base64`);
  - `is_current() -> bool` — не был ли подготовлен более новый рендер того же target/document;
  - `render() -> RenderedCanvas` — pure Phase B: `compose_viewport(...)`, для `Png` также `encode_viewport_png` + base64; без доступа к контроллеру;
  - `render_if_current() -> Option<RenderedCanvas>` — `None` без композиции, если запрос уже вытеснен.
- `RenderedCanvas { rgba: Vec<u8>, frame_png_base64: Option<String> }` — результат Phase B.
- `FinishedCanvas { meta: JsonValue, rgba: Option<Vec<u8>> }` — результат Phase C; `rgba` = `None` для вытесненного запроса, `meta.superseded = true`.

Методы `DesktopApp`:

- `prepare_canvas_raw(params) -> Result<PreparedCanvasRender, UiError>` — Phase A для `canvas_raw` (`document_id` или active document; `NO_ACTIVE_DOCUMENT` без документа).
- `prepare_canvas(params) -> Result<PreparedCanvasRender, UiError>` — Phase A для `canvas` (PNG target).
- `finish_canvas_render(pending, rendered: Option<RenderedCanvas>) -> FinishedCanvas` — Phase C: проверяет `pending.is_current()` повторно; при актуальном `Some(rendered)` инкрементирует `counters.canvas_renders`, добавляет `frame_png_base64` для PNG, возвращает `rgba`; иначе (уже вытеснен или `None`) помечает `superseded: true`, возвращает `rgba: None` и не увеличивает счётчик.
- Синхронные обёртки с прежними сигнатурами/результатами: `render_canvas_frame(doc_id, params)` (PNG), `render_canvas_raw(params)` (metadata-prefixed RGBA), `render_canvas(params)` (JSON с `frame_png_base64`); внутри: `prepare_* → render() → finish_canvas_render` (в `&mut self` вытеснение невозможно).
- `canvas_generations: BTreeMap<(u8, String), Arc<AtomicU64>>` — поколения по `(target tag, doc_id)`; инкремент в конце успешной Phase A (ошибки Phase A поколение не меняют); очистка записей документа при `close_document`.

Сохраняемая семантика Phase A: `tab.view.apply_view_patch(params)` + `current_tool`/`grid_visible`/`onion_enabled`/`staged_preview`, проверка patch-ошибок, те же `get_render_tiles`/инкрементальные запросы и обновление `TileCache`/`last_*_token`/`tiles_valid`, снятие `selection_bounds`/`tool_preview_bounds`/grid/cursor/staged-оверлеев, метаданные (`document_id`, `frame_id`, `width`, `height`, `canvas_*`, `zoom/pan`, `scene_token`, `render_token`, `staged`, `tiles`, `cache`, bounds, `view`).

Учёт: `counters.tile_requests`/`get_render_tiles` — как раньше в Phase A; `counters.canvas_renders` увеличивается только для реально скомпонованных актуальных рендеров (вытесненные до/после Phase B не считаются). `cache.stats()` фиксируется в Phase A и соответствует снимку, по которому построены пиксели.

## 3. Latest-wins и формат ответов

- `Raw` и `Png` имеют независимые поколения; разные документы не вытесняют друг друга.
- Вытеснение до Phase B: `render_if_current()` → `None`, композиция/PNG не выполняются.
- Вытеснение во время Phase B: Phase C видит `!pending.is_current()`, отбрасывает `RenderedCanvas`, возвращает `FinishedCanvas { meta: {..., superseded: true}, rgba: None }`.
- HTTP-ответы:
  - `/api/canvas_raw` успех: `Content-Type: application/octet-stream`, тело `u32_be(meta_len) + meta_json + RGBA` — без изменений; ошибки Phase A: JSON `{ok:false,error}` с локализованным сообщением (как раньше); вытесненный запрос: HTTP 200 JSON `{ok:true,data:{...,"superseded":true}}` (без бинарных пикселей).
  - `/api/canvas` успех: `{ok:true,data:meta}` с `frame_png_base64`; вытесненный: `{ok:true,data:{...,"superseded":true}}` без `frame_png_base64`; ошибки: `{ok:false,error}`.
- Прямые вызовы `web_command("canvas", ...)` и синхронные методы возвращают прежнюю форму (вытеснения нет).
- При переполнении длины meta-заголовка (`> u32::MAX`) — `INTERNAL_ERROR` как раньше (практически недостижимо).

## 4. Web shell (`pixora-desktop::web`)

- `handle_web_request` до захвата `Mutex<DesktopApp>` перехватывает `canvas_raw` и `canvas`:
  - `handle_canvas_raw_request`: Phase A под lock (язык для ошибок читается там же) → Phase B `pending.render_if_current()` без lock → Phase C `finish_canvas_render` под lock → бинарный ответ или JSON `superseded`, либо локализованная ошибка.
  - `handle_canvas_json_request`: то же для PNG target; Phase B включает PNG-кодирование/base64; ответ `{ok:true,data}`.
- Прежняя специальная ветка `canvas_raw` внутри lock удалена; общий `web_command` больше не обслуживает canvas-эндпоинты через HTTP, но остаётся для прямых вызовов/тестов.

## 5. SPA (`app.html`)

- `apiFrame`: если ответ не `application/octet-stream`, парсит JSON; при `ok === true && data.superseded` возвращает `null` (без исключения); `ok:false` с `error` по-прежнему бросает ошибку; иначе — `Invalid frame response`.
- `refreshCanvas`: `if (!frame || seq !== canvasRequestSeq) return;` — вытесненный/устаревший кадр не обновляет canvas метаданные/pixels и не показывает ошибку.
- Новые строки локализации не требовались.

## 6. Тесты и критерии приёмки

Новый файл `crates/pixora-desktop/tests/p20_canvas_phase_b.rs` (3 теста):

1. `http_canvas_endpoints_use_phase_b_split_and_match_direct_renders`:
   - документ 100×80 с красным квадратом 10×10; прямой `render_canvas` и `/api/canvas` дают идентичный `frame_png_base64` (PNG 100×100: red (0,0)/(39,39), checkerboard (40,40)), совпадают `width/height/tiles/document_id`, нет `superseded`;
   - прямой `render_canvas_raw` и `/api/canvas_raw` дают идентичные пиксели и метаданные (`document_id`, размеры, `tiles`, `canvas_width/height`, `render_token`; нет `frame_png_base64`/`superseded`), префикс длины meta корректен;
   - после priming тайлов HTTP-рендеры не делают новых `tile_requests`; `canvas_renders` растёт на 2;
   - ошибки: пустой DesktopApp → `NO_ACTIVE_DOCUMENT` для обоих эндпоинтов; `zoom=0` → `INVALID_ARGUMENT`; SPA содержит маркеры `json.data.superseded` и `if (!frame || seq !== canvasRequestSeq) return;`.
2. `canvas_superseding_skips_or_discards_stale_phase_b_renders`:
   - `PreparedCanvasRender: Send`, `RenderedCanvas: Send`; raw: второй prepare вытесняет первый (`!is_current`, `render_if_current() == None`), finish первого → `superseded:true`, `rgba: None`, `canvas_renders` не растёт; актуальный второй → `rgba` 100×100×4, счётчик +1;
   - raw in-flight: Phase B первого выполнен (`Some`), затем второй prepare; finish первого с готовым результатом → результат отброшен (`rgba: None`, `superseded:true`), счётчик не вырос; finish второго → +1;
   - PNG: независимые поколения raw/png; второй `prepare_canvas` вытесняет первый; первый finish → `superseded:true` без `frame_png_base64`; второй Phase B содержит `frame_png_base64` (`iVBOR...`), finish вставляет его в meta, `rgba: Some`.
3. `web_canvas_runs_phase_b_without_holding_controller_lock`:
   - документ 256×256, `canvas_raw` с viewport 1536×1536 в отдельном потоке через `handle_web_request`; главный поток в цикле `try_lock` наблюдает окно: `tab.view.viewport_width == 1536` и `tile_requests` уже увеличены (Phase A), `canvas_renders` ещё не увеличен (Phase C не завершена), worker ещё не завершён, mutex свободен → Phase B вне lock; после join: raw frame 1536×1536×4, `canvas_renders +1`, `tile_requests +1`.

Регрессия и критерии:

- Все существующие тесты `pixora-desktop`, включая `p8_canvas`, `p8_goldens` (Canvas golden), `p8_dialogs_web` (`raw_canvas_endpoint_serves_metadata_prefixed_rgba`), `p8_shell`, `p8_tools_parity`, зелёные; `render_canvas*` и `web_command("canvas")` возвращают прежние PNG/JSON/RGBA.
- `scripts/check.ps1` — fmt, clippy `-D warnings`, tests `--locked`, doc — зелёные; archtests 12/12; новых зависимостей/`unsafe` нет; контракт 68 tools / 126 ops / 9 шаблонов / 8 промптов не менялся.

## 7. Открытые вопросы

Нет. Принятые решения: latest-wins per `(target, document_id)`; вытесненный запрос → `superseded:true` (raw — JSON-envelope, SPA возвращает `null`); `get_render_tiles`/кэш тайлов остаются в Phase A под lock; отмена внутри Phase B не вытесняющая; `canvas_renders` считает только скомпонованные актуальные рендеры.
