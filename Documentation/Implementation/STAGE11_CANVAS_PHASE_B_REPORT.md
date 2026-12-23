# Stage 11 — Desktop Canvas View: Phase B вне lock и latest-wins: отчёт о реализации

> **Статус:** реализовано, проверено локально; PR `feature/stage11-canvas-phase-b`.
> **Спецификация:** [`STAGE11_CANVAS_PHASE_B_SPEC.md`](STAGE11_CANVAS_PHASE_B_SPEC.md).

## 1. Итог

- **Canvas View Phase B вне `Mutex<DesktopApp>`:** `/api/canvas_raw` и `/api/canvas` в web-shell проходят через two-phase split: Phase A (`DesktopApp::prepare_canvas_raw` / `prepare_canvas`) обновляет view patch, проверяет/подкачивает тайлы и снимает видимые тайлы/оверлеи/метаданные под короткой блокировкой; Phase B (`PreparedCanvasRender::render_if_current` — `compose_viewport`, для PNG-таргета также `encode_viewport_png` + base64) выполняется без блокировки; Phase C (`finish_canvas_render`) под короткой блокировкой инкрементирует `canvas_renders` и финализирует метаданные. Перетаскивание/зум/большие вьюпорты больше не блокируют `state`/`poll`, редактирование UI и attached MCP-вызовы.
- **Latest-wins по `(target, document_id)`:** `Raw`/`Png` имеют независимые поколения; вытесненный до Phase B запрос не компонуется, вытесненный во время/после Phase B отбрасывает готовый результат (`superseded: true`, без пикселей/PNG и без инкремента `canvas_renders`).
- **Совместимость:** синхронные `render_canvas_frame`/`render_canvas_raw`/`render_canvas` и `web_command("canvas")` сохраняют сигнатуры, формат metadata-prefixed RGBA/JSON/PNG и ошибки; Canvas golden’ы (`p8_goldens`), `p8_canvas`, `p8_dialogs_web` зелёные. `get_render_tiles` и клиентский `TileCache` остаются в Phase A под lock.
- **SPA:** `apiFrame` возвращает `null` на JSON `{ok:true,data:{superseded:true}}`; `refreshCanvas` тихо игнорирует `null`/устаревший `canvasRequestSeq` без тоста об ошибке.
- **Контракт:** 68 MCP-инструментов, 126 операций, 9 шаблонов, 8 промптов, формат `.pixora`/PNG — без изменений; новых зависимостей/`unsafe` нет.

## 2. Файлы

- `crates/pixora-desktop/src/controller.rs`: типы `CanvasRenderTarget`, `RenderedCanvas`, `FinishedCanvas`, `PreparedCanvasRender` (`is_current`/`render`/`render_if_current`), `canvas_generations`, `next_canvas_generation`; Phase A выделена в `prepare_canvas_render`; публичные `prepare_canvas_raw`, `prepare_canvas`, `finish_canvas_render`; синхронные `render_canvas_frame`/`render_canvas_raw`/`render_canvas` переведены на общие helper’ы (`finish_sync_canvas`); очистка поколений в `close_document`.
- `crates/pixora-desktop/src/web.rs`: `handle_canvas_raw_request`, `handle_canvas_json_request` (Phase A → Phase B без lock → Phase C), перехват `/api/canvas_raw` и `/api/canvas` до захвата mutex; удалена старая canvas-ветка внутри lock.
- `crates/pixora-desktop/src/app.html`: обработка `superseded` в `apiFrame` и `if (!frame || seq !== canvasRequestSeq) return;` в `refreshCanvas`.
- `crates/pixora-desktop/src/lib.rs`: реэкспорт новых типов.
- `crates/pixora-desktop/tests/p20_canvas_phase_b.rs` (новый, 3 теста).
- Документация: `STAGE11_CANVAS_PHASE_B_SPEC.md`, этот отчёт, `Documentation/Implementation/README.md`, `README.md`, `Documentation/Implementation/P9_RELEASE_GUIDE.md`, `Documentation/Architecture/12_APPLICATION_API.md`, `Documentation/Architecture/17_UI_ARCHITECTURE.md`, заметка в `STAGE10_UI_PHASE_B_PREVIEW_REPORT.md`.

## 3. Проверки

- `scripts/check.ps1` — **All checks passed** (fmt, clippy `-D warnings`, `cargo test --workspace --all-targets --locked`, doc).
- `cargo test`: **540 passed, 0 failed, 10 ignored** (86 сьютов; Stage 10: 537 passed / 10 ignored / 85 сьютов: +3 теста, +1 сьют); archtests **12/12**.
- `cargo test -p pixora-desktop --offline --test p20_canvas_phase_b`: 3 passed (HTTP/controller parity и ошибки, superseding/отбрасывание in-flight Phase B, наблюдение свободного mutex во время композиции 1536×1536).
- Полный `pixora-desktop` прогон: 55 passed, 0 failed, 1 ignored (p8_benchmarks); golden-тесты Canvas/onion/AI staged совпадают пиксельно.
- Ручной ignored `cargo test -p pixora-desktop --test p8_benchmarks -- --ignored --nocapture` (debug, без CI-порогов): compose_viewport 512 overlays median ~32.0 мс, pan/zoom render_canvas 256 cached ~15.5–15.6 мс; семантика/пиксели сохранены, ключевой эффект — отсутствие удержания общего AppHost mutex на время композиции/PNG.

## 4. Ограничения

- `get_render_tiles` (Application API с внутренним `SceneTileCache`) и обновление клиентского `TileCache`/`tab.view` остаются в Phase A под `Mutex<DesktopApp>`; вне lock вынесены CPU-композиция вьюпорта и PNG-кодирование.
- Отмена вытесненного рендера кооперативная между фазами: уже начавшийся `compose_viewport`/PNG доходит до конца, после чего результат отбрасывается (без `canvas_renders` и без пикселей/PNG в ответе); прерывания внутри композитора нет.
- Вытесненный `canvas_raw` отвечает JSON `{ok:true,data:{superseded:true,...}}` вместо бинарного кадра (SPA `apiFrame` возвращает `null`); если нестандартный клиент вызывает `/api/canvas_raw` напрямую, он должен проверять `Content-Type`/`superseded`.
- Автоматизированного браузерного E2E по-прежнему нет: SPA-изменения покрыты статическими проверками guard-маркеров в `p20_canvas_phase_b` и ручным сценарием.
- Остальные ограничения Stage 10/9/P10/P6/P7 не меняются.
