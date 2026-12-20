# Отчёт этапа P5 — Full Tool Engine · Animation · Rendering cache

- **Дата:** 19.12.2026
- **Статус:** завершён (задачи P5-01…P5-10 закрыты, DoD P5 выполнен)
- **Основание:** [`P5_PLAN.md`](P5_PLAN.md), `Documentation/Architecture/07_TOOL_ENGINE.md`, `08_ANIMATION_ENGINE.md`, `05_RENDERING_ENGINE.md`, `12_APPLICATION_API.md`, `18_PERFORMANCE_ARCHITECTURE.md`, `19_TESTING_ARCHITECTURE.md`, `21_DEVELOPMENT_ROADMAP.md` (§P5)
- **Предусловие:** P4 завершён ([`P4_CORE_REPORT.md`](P4_CORE_REPORT.md), [`IADR-0005`](adr/IADR-0005-p4-mcp-vertical-slice-decisions.md))
- **Решения и отклонения:** [`adr/IADR-0006-p5-tool-engine-animation-rendering-cache.md`](adr/IADR-0006-p5-tool-engine-animation-rendering-cache.md)

---

## 1. Что сделано

Реализован полный объём P5: все 12 интерактивных инструментов через `ToolSession` с parity программным примитивам, анимационное ядро и playback-API, onion skin через общий планировщик соседних кадров, preview-кэш тайлов, `get_render_tiles` и ViewState; API-операции без файловых форматов завершены и покрыты тестами.

### 1.1. Инструменты и `ToolSession`

- **`pixora-core::tools`:** экспортирован `snap_to_angle(from, to)` (45° snap, доминирующая ось/диагональ); расширены JSON-схемы дескрипторов (`brush`, `size`, `shape`, `modifiers`, `angle_snap`, `pressure_size`).
- **`mutations/draw.rs`:** `parse_brush(params, default_size)` понимает `brush {size|width, shape}` (square/circle/pixel, размер 1..=64 с проверкой `Brush::validate`), а также legacy top-level `size`/`width`/`shape`; `op_draw_line`/`op_draw_polyline` используют его. Добавлена API-операция **`erase_stroke`** — freehand-стирание кистью по `points` с `opacity`, `clip_to_selection`, запретом `opacity != 255` для Indexed и фон/opacity-правилами как у `erase_area`; зарегистрирована в `mutations`, `OPERATIONS` и `get_capabilities`.
- **`ops_tools.rs` (переписан):**
  - события: `tool_pointer` принимает как плоские `{kind|type, x, y, pressure?, modifiers?}`, так и вложенный `event {...}`; `begin_tool_session` принимает начальный `pointer`/`event` (по умолчанию `down`) и сразу возвращает preview/`view_intent`;
  - валидация порядка: первый событие — `down`, события после `up` запрещены; ошибка удаляет сессию, откатывает транзакцию и освобождает lease; `pressure` проверяется в `0.0..=1.0`; `tool_cancel` и `pointer {type:"cancel"}` откатывают сессию;
  - `derive_primitive` (interactive → существующие mutation-операции, единый код с программными примитивами):
    - pencil: `shift`/`line_mode` → `draw_line`; одиночная позиция → `draw_pixel` (кисть 1/pixel) или штамп `draw_polyline [p,p]`; иначе `draw_polyline` с кистью;
    - eraser → `erase_stroke`;
    - line: `angle_snap`/`shift` → `snap_to_angle`, затем `draw_line` с кистью;
    - rectangle/filled_rectangle/ellipse/filled_ellipse → `draw_rectangle`/`draw_ellipse` (rect по двум точкам, `filled` для filled-вариантов, `width` из кисти);
    - paint_bucket: `sample_merged` → `fill_area` с `source: "visible_composite"`;
    - selection: явный `shape` + `operation` передаётся в `create_selection` без потери `shape` (исправлена коллизия с ключом формы кисти), drag → прямоугольник;
    - move: `mode: cel` → `move_layer_content`, `mode: pixels` → `move_selection` (dx/dy из двух точек или явных `dx`/`dy`);
    - zoom/eyedropper — read-only без lease; zoom формирует `ViewIntent` (`{type:"zoom", direction, factor|delta|set, anchor}`), eyedropper в `tool_end` возвращает `sample` (`sample_color`).
  - штрихи (pencil/eraser) дедуплицируют последовательные одинаковые координаты (`unique_positions`), чтобы `up` после `move` или повторные события не штамповали пиксель дважды (иначе opacity/erase применялись бы повторно);
  - preview содержит `tool_id`, `kind` (`stroke|shape|view|pick`), `bounds`, `point_count`, `data.{last, primitive, derived}`; `tool_end` возвращает `primitive`, `revision`, `undo_entry_id`, `result`.
- **`ops_preview.rs`:** committed-preview идёт через `RenderService` (scene/preview кэш), staged-preview — напрямую без кэшей.

### 1.2. Анимационное ядро (`pixora-core::animation`)

- `Timeline { frames, tags }` из `&Document`, `TimelineFrame`/`TimelineTag`, `fps_estimate`, поиск кадра/тега.
- `PlaybackMode::{Once, Loop, LoopTag, AllFrames}`, `PlaybackPlan::build` (AllFrames игнорирует тег; Once/Loop — явный тег или весь документ; LoopTag — явный тег или авто-выбор), `cycle_sequence` (Forward/Reverse/PingPong/PingPongReverse; ping-pong без дублирования граничных кадров), `select_tag` (явный тег; иначе минимальный диапазон → меньший start → поздний в списке), `range()`, `position_of()`, `initial_direction()`.
- `PlaybackState`, `start_state`, `planner_advance`, `PlaybackStatus::{Stopped, Playing, Paused, Finished}`, `PlaybackStep`.
- `PlaybackSession`: монотонные мс от `Clock`; скорость `0.05..=16`; `tick` с catch-up бюджетом (`DEFAULT_MAX_CATCHUP_STEPS = 8`, хард-лимит 4096 шагов) и коалесингом последнего кадра событием `"catch_up"`; `pause`/`resume`/`stop`/`step`/`set_speed`/`set_loop_mode`; `reconcile_timeline` обрабатывает изменения длительностей, удаление/вставку кадров/тегов, сравнивает и индекс, и `FrameId` (эмитит `timeline_changed` события); `step` только не во время `Playing`, ограничен тегом/документом.
- `neighbor_frames` (loop_tag внутри активного/явного тега или линейный клип; painter order: дальние prev → ближние prev → дальние next → ближние next), `FrameNavigator` (first/last/next/prev/goto_id/tag boundaries), `export_sequence` (`FrameSelection::{All, Tag, Indices}`, направления/повторы, `GIF_DELAY_ROUNDED`, `TAG_REPEAT_ZERO_AS_ONE`, лимит 1 000 000 кадров).

### 1.3. Playback API и ViewState

- `ops_playback.rs`:
  - `playback_play`: `mode` (default `loop`), `tag_id?`, `speed` (default 1.0), `start_frame_id`/`start_frame_index` (также алиасы `frame_id`/`frame_index`, по умолчанию активный кадр контекста); `subtags` → `UNSUPPORTED_PARAMETER`; ошибки `TAG_NOT_FOUND`/`FRAME_NOT_FOUND`/`VALUE_OUT_OF_RANGE`/`INVALID_ARGUMENT`; при `Playing` — `CONFLICT details.reason="playback_already_active"`; при `Paused` без явного старта — возобновление той же сессии (`state_changed/resume`, опционально speed/mode);

    при `Finished/Stopped` или явном старте — новая сессия;
  - `playback_pause`: тик до `now`, пауза, события `frame_changed` (если успели) + `state_changed/paused`; повторная пауза идемпотентна; на `Finished`/без runtime — `CONFLICT no_playback`;
  - `playback_stop`: удаляет runtime, возвращает `stopped` + `state_changed/stop`; без runtime — `CONFLICT no_playback`;
  - `playback_step`: `direction next|prev` (обязателен), `tag_id?`; во время `Playing` — `CONFLICT playback_playing`; без runtime создаёт paused-сессию с активного кадра контекста; шаг в пределах тега/документа, синхронизирует кадр контекста;
  - `playback_set_speed`: валидирует `speed`, тикает playing-сессию, при ошибке восстанавливает runtime, синхронизирует кадр контекста;
  - `playback_set_loop_mode`: валидирует mode/tag до изъятия runtime, переключает план с сохранением текущего кадра, эмитит `state_changed/mode_changed`;
  - `get_playback_state`: тикает активную сессию и возвращает `{playback, events}`; без runtime синтезирует `stopped` на активном кадре контекста;
  - ответ `playback`: `document_id, context_id, status, mode, speed, current_frame_id, current_frame_index, current_frame_duration_ms, direction, tag_id, loop, passes_total, passes_done, sequence_length, position, frame_count, total_duration_ms, active_layer_id, no_change`; `events`: `frame_changed{frame_id,index,index,reason}`, `state_changed{status,reason}`, `finished`;
  - `apply_view_intent`: `{type:"zoom", direction? in|out|set, factor?, delta?, set?|zoom?, fit?, pan?{x|dx,y|dy}}`; `factor` по умолчанию 1.25; `delta` — двоичный exponent (`zoom *= 2^delta`), `fit` сбрасывает `zoom=1, pan=0`, `pan` аддитивен; clamp `0.05..=64`; `view_state {zoom, pan{x,y}}` хранится на контекст.
- `app.rs`: `playbacks: BTreeMap<ContextId, PlaybackRuntime>`, `view_states: BTreeMap<ContextId, ViewState>`; очистка при истечении контекстов (`housekeeping`) и `close_document`; `render_cache_stats()`/`render_cache_limits()`.

### 1.4. Рендер-кэш, onion skin и `get_render_tiles`

- **`render/cache.rs`:** `scene_token(snapshot, frame)` — FNV-1a 16 hex по версиям дерева/порядка кадров/палитры/слоёв/cel и `ContentId`; изменения контента/структуры меняют токен.
- **`render/preview_cache.rs`:** `PreviewTileCache` (по умолчанию TTL 5000 мс, отдельный byte budget `Policy.cache.preview_tile_bytes`, LRU); ключ `(document_id, frame_id, tile, options_hash)`; `PreviewTileDeps = scene deps + options_hash + per-frame deps всех кадров`; статистика `PreviewCacheStats` (`hits/misses/inserts/evictions/stale_invalidations/expired/explicit_invalidations/skipped_oversize/entries/bytes`); `invalidate_dirty` консервативно инвалидирует документ при structural/palette/multi-frame изменениях; `compute_preview_tile_deps` учитывает cel’ы всех кадров, пересекающие тайл.
- **`render/service.rs`:** `RenderService` хранит `Clock`; `preview_options_hash` включает background/reference/pass-through и все поля `OnionSkinOptions`; `preview_token` объединяет scene token + options hash + теги; `get_scene_tile`, `get_preview_tile`, `render_tile_uncached`; `render()` для plain-сцены использует `SceneTileCache`, для onion — `render_tiled_preview` через `PreviewTileCache` (scene cache не затрагивается); `render_direct` — без кэша.
- **`render/compositor.rs`:** `compute_onion_ghosts` использует `animation::neighbor_frames`, поэтому onion и playback разделяют семантику тегов/границ/loop_tag; лимит `max_onion_ghosts` проверяется в `RenderRequest::validate_onion`.
- **`ops_render.rs` (`get_render_tiles`):** обязательный `document_id`; `frame_id`/`frame_index` или активный кадр контекста; `tiles[{tx,ty}]` (до 256, дедупликация) или `region` (row-major `ty`→`tx`, лимит 256 тайлов); `options{background, include_reference_layers, allow_pass_through, onion_skin}`; `transaction_id` владельца → staged-тайлы через `read_view` + `render_tile_uncached` без записи в кэш; каждый тайл `{tx,ty,x,y,width,height,rgba_base64,token}` (edge-тайлы клипятся холстом); `scene_token`, `render_token` (для не-дефолтных scene-опций — композит `<scene>:<hash>`; для onion — `preview_token`; для staged — `staged:<tx>:<state_hash>:<options_hash>`), `preview`, `staged`, `revision`, `frame_id/index`, `tile_size:64`, `cache{scene,preview}`, `warnings`, `no_change`.

### 1.5. Frame ops, теги, linked cels

- **Исправлены copy-режимы `duplicate_frame` и `create_frame(source.mode=copy)`:** новый cel теперь получает `content_id` скопированного контента (ранее оставался `ContentId` источника, а новый контент оставался осиротевшим — копия фактически была linked до первой правки).
- Linked cels в Pixora разделяют только `ContentId` (placement независим); редактирование целевого cel’а создаёт новый `ContentId` только для него (CoW), остальные связанные cel’ы сохраняют старый контент; `continuous`-слой при `duplicate_frame(mode=auto)` получает linked cel’ы, обычные — copy.
- Покрыты `create/duplicate/delete/reorder_frames`, `set_frame_duration(s)` (`all`/`range`/`items`), `create/update/delete_animation_tag`, `get_timeline`, `get_animation_info` (включая `tag.frame_ids` по направлению), `get_frame_info` (кадр/теги/cels), `normalize_tags`, `include_in_tags`, `NEEDS_CONFIRMATION`, `LAST_FRAME`, `TAG_RANGE_INVALID`, `TAG_NOT_FOUND`.

### 1.6. Тесты, golden и бенчмарки

- **Core:** `p5_animation.rs` (6 тестов: планы/циклы/состояния, select_tag, session с виртуальными часами/скоростью/паузой/шагом/коалесингом, sync таймлайна, neighbor_frames+FrameNavigator, export_sequence) и `p5_render_cache.rs` (3 теста: scene tokens/кэш/регион/сборка тайлов; preview-кэш onion vs direct/TTL/изоляция/invalidation; unit-тесты LRU/TTL/stale/explicit invalidation).
- **App:** `p5_tools.rs` (6), `p5_animation_api.rs` (5), `p5_render_api.rs` (2), `p5_goldens.rs` (3 теста).
- **Golden PNG (5 новых):** `p5_rgba_tools.png` (128×128, все 12 инструментов, две кисти/модификаторы/слои/перемещения), `p5_indexed_tools.png` (192×192), `p5_gray_tools.png` (192×192, checker-фон, partial erase), `p5_onion_red_blue.png` (192×192), `p5_onion_merge_checker.png` (192×192).
- **Обновление P3:** интерактивный eraser теперь freehand (`erase_stroke`), поэтому parity-блок в `p3_tools.rs` сравнивает с `erase_stroke`, а golden `p3_spritesheet_frames.png` регенерирован (`PIXORA_UPDATE_GOLDENS=1 cargo test -p pixora-app --test p3_tool_goldens p3_spritesheet_and_sessions_golden`); отличие — 9 пикселей в локальной области (3,2) из-за свободного штриха вместо прямоугольного стирания.
- **Бенчмарки:** `p5_benchmarks.rs` (ignored, 15 замеров B5/B7/B9/B11).

---

## 2. Закрытие задач P5-01…P5-10

| Задача | Содержание | Результат |
|---|---|---|
| **P5-01** | Кисти, чернила, `erase_stroke`, `snap_to_angle` | `mutations/draw.rs::parse_brush`, `op_erase_stroke`; `tools/geometry.rs::snap_to_angle`; схемы дескрипторов; регистрация в `mutations`, `OPERATIONS`, `get_capabilities` |
| **P5-02** | 12 интерактивных инструментов через `ToolSession` | `ops_tools.rs` (nested/flat события, preview, `derive_primitive`, порядок/отмена/ошибки, dedup штрихов, fixed selection shape); тесты `p5_tools.rs` (6) |
| **P5-03** | Анимационное ядро | `pixora-core/src/animation/mod.rs`; тесты `p5_animation.rs` (6) |
| **P5-04** | Onion/рендер-ядро/preview-кэш | `render/{cache,preview_cache,service,compositor}.rs`; `p5_render_cache.rs` (3); `p5_goldens.rs` onion goldens |
| **P5-05** | `get_render_tiles` и диагностика кэша | `ops_render.rs`, `app.rs` (`render_cache_stats/limits`), preview через `RenderService`; `p5_render_api.rs` (2) |
| **P5-06** | Playback API и ViewState | `ops_playback.rs`, `app.rs` (`PlaybackRuntime`/`ViewState`, cleanup, dispatch); `p5_animation_api.rs` (5) |
| **P5-07** | Frame ops/теги/linked cels | исправление copy `ContentId` в `mutations/animation.rs`; тесты `frames_durations_reorder_and_delete`, `frames_reorder_queries_delete_and_tag_updates`, `duplicate_frame_linked_cels_and_continuous_layers`, `tags_and_animation_queries` |
| **P5-08** | Тесты P5, golden, обновление P3 | `p5_animation.rs`, `p5_render_cache.rs`, `p5_tools.rs`, `p5_animation_api.rs`, `p5_render_api.rs`, `p5_goldens.rs`; `p3_tools.rs` (eraser parity) и `p3_spritesheet_frames.png` |
| **P5-09** | B5/B7/B9/B11 smoke | `p5_benchmarks.rs` (15 ignored-замеров); результаты — §6.1 |
| **P5-10** | Интеграция, проверки, отчёт, IADR, README | `.\scripts\check.ps1` — **All checks passed**; этот отчёт, `P5_PLAN.md`, `IADR-0006`, обновлены индексы и корневой README |

---

## 3. Карта созданных/изменённых файлов P5

```
crates/pixora-core/src/animation/mod.rs                 # NEW: Timeline/PlaybackPlanner/PlaybackSession/FrameNavigator/neighbor_frames/export_sequence
crates/pixora-core/src/lib.rs                           # + pub mod animation
crates/pixora-core/src/render/preview_cache.rs          # NEW: PreviewTileCache, deps по всем кадрам, TTL/LRU/stats
crates/pixora-core/src/render/cache.rs                  # + scene_token (FNV-1a 16 hex), fnv helpers
crates/pixora-core/src/render/service.rs                # Clock в RenderService, preview cache path, get_preview_tile, render_tile_uncached, tokens/hashes
crates/pixora-core/src/render/compositor.rs             # compute_onion_ghosts -> animation::neighbor_frames
crates/pixora-core/src/render/mod.rs                    # exports preview_cache/session items
crates/pixora-core/src/tools/geometry.rs                # + snap_to_angle
crates/pixora-core/src/tools/mod.rs                     # + snap_to_angle export
crates/pixora-core/src/tools/registry.rs                # схемы: brush/size/shape/modifiers/angle_snap/pressure_size
crates/pixora-core/tests/p5_animation.rs                # NEW: 6 тестов ядра анимации
crates/pixora-core/tests/p5_render_cache.rs             # NEW: 3 теста кэша/токенов/onion

crates/pixora-app/src/ops_render.rs                     # NEW: get_render_tiles, cache stats/limits
crates/pixora-app/src/ops_playback.rs                   # NEW: playback_* / get_playback_state / apply_view_intent
crates/pixora-app/src/ops_tools.rs                      # переписан: события/preview/derive_primitive/brush/modifiers/selection
crates/pixora-app/src/ops_preview.rs                    # committed preview через RenderService, pub(crate) parse_background/parse_onion_value
crates/pixora-app/src/ops_document.rs                   # OPERATIONS + erase_stroke/playback/render; cleanup playback/view при close
crates/pixora-app/src/app.rs                            # playbacks/view_states, PlaybackRuntime/ViewState, dispatch, housekeeping, cache getters
crates/pixora-app/src/mutations/draw.rs                 # parse_brush, circle/square/pixel в line/polyline, op_erase_stroke
crates/pixora-app/src/mutations/animation.rs            # исправление copy ContentId в create_frame/duplicate_frame
crates/pixora-app/src/mutations/mod.rs                  # erase_stroke dispatch
crates/pixora-app/src/lib.rs                            # mod ops_render/ops_playback
crates/pixora-app/tests/p5_render_api.rs                # NEW: 2 теста get_render_tiles/cache/onion/staged/errors/view_state
crates/pixora-app/tests/p5_tools.rs                     # NEW: 6 тестов всех инструментов/parity/ошибок/прав
crates/pixora-app/tests/p5_animation_api.rs             # NEW: 5 тестов capabilities/frame ops/тегов/linked/playback/view
crates/pixora-app/tests/p5_goldens.rs                   # NEW: 3 теста, 5 golden PNG
crates/pixora-app/tests/p5_benchmarks.rs                # NEW: ignored B5/B7/B9/B11 (15 замеров)
crates/pixora-app/tests/goldens/p5_rgba_tools.png       # NEW
crates/pixora-app/tests/goldens/p5_indexed_tools.png    # NEW
crates/pixora-app/tests/goldens/p5_gray_tools.png       # NEW
crates/pixora-app/tests/goldens/p5_onion_red_blue.png   # NEW
crates/pixora-app/tests/goldens/p5_onion_merge_checker.png # NEW
crates/pixora-app/tests/p3_tools.rs                     # eraser parity обновлён на erase_stroke
crates/pixora-app/tests/goldens/p3_spritesheet_frames.png # регенерирован под freehand eraser

Documentation/Implementation/P5_PLAN.md                 # этот план (статус: завершён)
Documentation/Implementation/P5_CORE_REPORT.md          # этот отчёт
Documentation/Implementation/adr/IADR-0006-p5-tool-engine-animation-rendering-cache.md
Documentation/Implementation/README.md                  # статус этапов, IADR-0006
README.md                                               # статус, структура, P5, команды, P6
```

---

## 4. Реализованные контракты (кратко)

### 4.1. Новые/расширенные операции Application API

| Операция | Вход (основное) | Ответ (`data`) |
|---|---|---|
| `erase_stroke` | `document_id`, `points[{x,y}]`, `brush? {size?,shape?}`/`size`/`shape`, `opacity?`=255, `layer_id?`, `frame_id?`/`frame_index?`, `clip_to_selection?`=true | `changed`, `no_change`, `warnings` (+ `revision`/`undo_entry_id` от auto-tx) |
| `get_render_tiles` | `document_id`, `frame_id?`/`frame_index?`, `tiles[{tx,ty}]` ≤256 **или** `region{x,y,width,height}`, `options{background?,include_reference_layers?,allow_pass_through?,onion_skin?}`, `context_id?`, `transaction_id?` | `document_id, revision, frame_id, frame_index, tile_size:64, staged, preview, scene_token, render_token, tiles[{tx,ty,x,y,width,height,rgba_base64,token}], cache{scene,preview}, warnings, no_change` |
| `playback_play` | `document_id`, `context_id?`, `mode?`=`loop`, `tag_id?`, `speed?`=1.0, `start_frame_id?`/`start_frame_index?` (алиасы `frame_id`/`frame_index`) | `playback{...}, events[]` |
| `playback_pause` / `playback_stop` | `document_id`, `context_id?` | `playback{status:"paused"\|"stopped",...}, events[state_changed]` |
| `playback_step` | `document_id`, `context_id?`, `direction:"next"\|"prev"`, `tag_id?` | `playback{status:"paused",...}, events[frame_changed?]` |
| `playback_set_speed` | `document_id`, `context_id?`, `speed` | `playback`, `events[]` (тик при playing) |
| `playback_set_loop_mode` | `document_id`, `context_id?`, `mode?`, `tag_id?` | `playback`, `events[state_changed/mode_changed, ... ]` |
| `get_playback_state` | `document_id`, `context_id?` | `playback`, `events[]` (синтез `stopped` без runtime) |
| `apply_view_intent` | `context_id` (или `document_id`), `intent{type:"zoom", direction?, factor?, delta?, set?/zoom?, fit?, pan?}` | `context_id, document_id, view_state{zoom, pan{x,y}}, no_change` |

`get_capabilities.operations` содержит все перечисленные операции; `get_render_tiles`/`playback_*`/`apply_view_intent` — UI-локальные операции (в MCP v1.0 не экспортированы; MCP-срез P4 не расширялся).

### 4.2. `ToolSession` (12 инструментов)

- `begin_tool_session`: `document_id`, `tool_id`, параметры инструмента (`color`, `opacity`, `ink`, `brush/size/shape`, `angle_snap`, `pressure_size`, `mode`, `sample_merged`, `shape`/`operation`, `layer_id`, `frame_id`, `direction`/`factor`/`set` для zoom), `pointer?`/`event?`; мутирующие инструменты открывают staging-транзакцию (lease), `zoom`/`eyedropper` lease не берут.
- `tool_pointer`: `session_id` + плоские поля или `event{type|kind, x, y, pressure?, modifiers?}`; ответ `{session_id, tool_id, state, preview, no_change}` + `view_intent?`; `cancel` → `{state:"cancelled", rolled_back, revision, no_change:true}`.
- `tool_end`: `{session_id, tool_id, state:"committed", primitive, document_id, transaction_id, revision, undo_entry_id, no_change, result}` для мутирующих; для zoom — `view_intent`, для eyedropper — `sample`.
- `tool_cancel`: `{state:"cancelled", rolled_back, revision, no_change:true}`.

### 4.3. Кэш/токены

- Scene token: 16-hex FNV-1a; не зависит от preview-опций; меняется при изменении дерева/порядка кадров/палитры/слоёв/cel/контента.
- Preview token: scene token + `preview_options_hash` + теги; используется для onion-тайлов.
- `render_token`: `scene_token` для дефолтных scene-опций (`transparent`, reference=false, pass-through=true), композит `<scene>:<options_hash>` при иных scene-опциях, `preview_token` для onion, `staged:<tx>:<state_hash>:<options_hash>` для staged.
- `PreviewCacheStats` / `CacheStats` доступны в `get_render_tiles.cache` и `PixoraApp::{render_cache_stats, render_cache_limits}`.

---

## 5. Отклонения, решения и ограничения P5

Полный перечень решений — в [`IADR-0006`](adr/IADR-0006-p5-tool-engine-animation-rendering-cache.md); кратко:

1. **Eraser изменён с bounding-rect на freehand-штрих.** Интерактивный Eraser теперь всегда порождает `erase_stroke` (кисть по полилинии), а не `erase_area`; это соответствует `07_TOOL_ENGINE.md` (свободное стирание кистью). Обновлены parity-тест P3 и golden `p3_spritesheet_frames.png` (9 пикселей). `erase_area` остаётся для прямоугольного стирания.
2. **`erase_stroke` — API-расширение.** Отдельной операции в архитектурном списке не было; добавлена как аналог `draw_polyline` для стирания с правилами `erase_area`; включена в `OPERATIONS`/capabilities. В MCP-срезе не экспортируется (P7).
3. **`pressure_size` не масштабирует кисть динамически.** Параметр принимается/валидируется, давление `0..=1` проверяется и сохраняется в точках сессии, но размер кисти на точку пока не вычисляется (ограничение зафиксировано; динамический размер — P9/UI-полировка). Модификаторы `shift`/`angle_snap` работают.
4. **Preview-кэш отделён от scene-кэша.** Onion-рендер идёт через `PreviewTileCache` (TTL 5000 мс, свой byte budget, deps по всем кадрам), а не через `SceneTileCache`; scene-кэш не загрязняется preview-тайлами. `invalidate_dirty` для preview консервативен (документ-wide при structural/palette/multi-frame изменениях).
5. **Staged-тайлы не кэшируются.** `get_render_tiles` с `transaction_id` рендерит тайлы через `render_tile_uncached` и не пишет их в scene/preview кэш; токен включает `transaction_id` и hash состояния.
6. **`GroupTileCache` не реализован.** Профилирование B9 отложено на P6/P9; pass-through/isolation/clipping/zIndex обслуживаются существующим `Compositor`/планом рендера.
7. **Оптимизации preview-листа (`packed`, `trim`, `power_of_two`, `extrude`) остаются P6.** В P5 preview-лист использует прежние раскладки P3; onion и кэш тайлов к листу не применялись.
8. **Playback-события возвращаются в ответах API, не через EventBus.** `playback_*`/`get_playback_state` возвращают `events[]` вызывающему (UI/клиент); шина событий документа не пополняется playback-событиями (это эфемерное view-состояние). `PlaybackSession` использует `Clock::monotonic_ms()`; тесты используют `VirtualClock`.
9. **`playback_play` на `Paused` возобновляет сессию.** Конфликт `playback_already_active` возникает только при `Playing`; `Paused` без явного старта возобновляется (`state_changed/resume`, можно сменить speed/mode), с явным `start_frame_*` — стартует заново. Это даёт паузу/возобновление без отдельной операции `playback_resume`.
10. **`playback_step` без активной сессии создаёт paused-сессию от активного кадра контекста** и сохраняет её runtime (шаг меняет view-состояние, не документ). `playback_step` при `Playing` → `CONFLICT playback_playing`.
11. **`apply_view_intent` и `delta`.** `delta` трактуется как двоичный exponent (`factor = 2^delta`, умножение zoom); `factor` без `direction` также умножает zoom; `fit` сбрасывает zoom к базовому `1.0` и pan к `(0,0)` (реального viewport/fit-to-window в headless API нет). `anchor` принимается в intent, но в headless ViewState не влияет на zoom/pan.
12. **Onion skin limit/ошибки.** Лимит `Policy.preview.max_onion_ghosts` проверяется в `RenderRequest::validate_onion`; `loop_tag` использует авто-выбор тега по специфичности (`select_tag`) или явный `scope_tag_id`/`tag_id`.
13. **Linked cels: CoW-разрыв только целевого cel’а.** Редактирование linked cel’а создаёт новый `ContentId` только у него; соседние связанные cel’ы не меняются; `edit_linked` не поддерживается (как и в архитектуре v1.0). `continuous` влияет только на `duplicate_frame(mode=auto)`.
14. **MCP-срез P4 не расширялся.** 22 инструмента и контрактные тесты `p4_*` остались зелёными; новые операции доступны через `PixoraApp` и `get_capabilities`. Полный каталог 59 инструментов и MCP-обёртки для playback/render tiles — P7.
15. **PTR-давление/модификаторы в MCP.** Интерактивные сессии доступны через API (`begin_tool_session` и др.); в MCP-срезе P4 их нет (P7). `pressure` в MCP не передаётся.
16. **`get_render_tiles` лимиты.** До 256 тайлов за вызов (дедупликация сохраняет порядок); `region` расширяется в row-major `ty`→`tx`; неизвестные поля `options`/`tiles` отклоняются; `tile_size` фиксирован 64. `rgba_base64` — сырые RGBA8 байты тайла (edge-тайл меньше 64×64).

---

## 6. Результаты проверок

Полный локальный прогон `.\scripts\check.ps1` (Windows PowerShell, stable Rust) — **All checks passed**:

| Проверка | Результат |
|---|---|
| `cargo fmt --all -- --check` | зелёная |
| `cargo clippy --workspace --all-targets -- -D warnings` | зелёная (0 предупреждений) |
| `cargo test --workspace --all-targets --locked` | **312 passed, 0 failed, 6 ignored** |
| `cargo doc --workspace --no-deps --locked` | зелёная |
| `pixora-archtests` | **9/9** (слои/циклы/зависимости core, `pixora-app`, `pixora-mcp` + чистота исходников) |

Детализация тестов:

- `pixora-core`: unit **138**; `p1_model_ir` **8** (+1 ignored); `p1_model_validation` **11**; `p2_history` **16**; `p2_render` **11**; `p5_animation` **6**; `p5_render_cache` **3** → **193 passed + 1 ignored**;
- `pixora-app`: unit **3**; `p3_api` **6**; `p3_tools` **7**; `p3_tool_goldens` **5**; `p5_render_api` **2**; `p5_tools` **6**; `p5_animation_api` **5**; `p5_goldens` **3**; `p3_benchmarks` и `p5_benchmarks` — 0 → **37 passed + 2 ignored**;
- `pixora-mcp`: unit **6**; `p4_parity` **1**; `p4_protocol` **3**; `p4_resources` **3**; `p4_security` **4**; `p4_stdio` **2**; `p4_tasks` **3**; `p4_benchmarks` — 0 (+1 ignored) → **22 passed + 1 ignored**;
- `pixora-observability`: **11**;
- `pixora-testkit`: unit **38**; `golden_fixture` **1**; `p2_render_goldens` **1**; `p1_benchmarks`/`p2_benchmarks` — 0 (+1 ignored каждый) → **40 passed + 2 ignored**;
- `pixora-archtests`: **9**.

`pixora-core` по-прежнему без зависимостей (`[dependencies]` пуст), `#![forbid(unsafe_code)]`; `pixora-app` зависит только от `pixora-core` (dev — `pixora-testkit`); `pixora-mcp` — только `pixora-app` + `pixora-observability` (dev — `pixora-testkit`), без `pixora-core` и файлового/сетевого I/O; `Cargo.lock` новых внешних пакетов не содержит.

### 6.1. Smoke-бенчмарки P5 (B5/B7/B9/B11, debug-профиль, без CI-порогов)

Запуск: `cargo test -p pixora-app --test p5_benchmarks -- --ignored --nocapture` (Windows, 19.12.2026; числа зависят от машины и не являются обещаниями производительности):

| Бенчмарк | Итераций | min, нс | median, нс | p95, нс | Комментарий |
|---|---:|---:|---:|---:|---|
| `p5_b5_pointer_move_preview_d2` | 40 | 68 800 | 107 400 | 138 000 | `tool_pointer move` (preview) на D2 (256×256, 3 слоя, 8 кадров) |
| `p5_b5_gesture_staging_10_events_d2` | 12 | 737 800 | 762 300 | 786 500 | begin + 10 pointer events (preview) + cancel, без commit |
| `p5_b5_gesture_commit_10_events_d2` | 8 | 30 599 700 | 30 800 100 | 31 185 500 | полный жест (10 событий) + commit `draw_polyline` на D2 |
| `p5_b7_fill_area_25pct_256` | 20 | 21 711 700 | 22 305 100 | 27 296 700 | `fill_area` 128×128 (25%) на 256×256 |
| `p5_b7_fill_area_50pct_256` | 20 | 44 318 100 | 45 411 700 | 46 515 300 | `fill_area` 256×128 (50%) на 256×256 |
| `p5_b7_fill_area_100pct_256` | 10 | 90 454 900 | 92 389 500 | 96 376 000 | `fill_area` всего 256×256 |
| `p5_b7_fill_area_100pct_512` | 4 | 401 589 000 | 455 095 300 | 459 000 700 | `fill_area` всего 512×512 |
| `p5_b9_edit_plus_cold_tile_d2` | 24 | 15 312 100 | 20 831 100 | 24 718 400 | `draw_pixel` + холодный рендер тайла 64×64 (D2) |
| `p5_b9_hit_tile_d2` | 60 | 590 900 | 599 800 | 628 700 | get_render_tiles тайла из scene-кэша (hit) |
| `p5_b9_edit_plus_full_frame_tiles_d2` | 8 | 46 400 200 | 74 837 400 | 76 382 300 | правка + все 16 тайлов кадра 256×256 |
| `p5_b9_edit_plus_cold_tile_1024_d3` | 8 | 109 153 100 | 180 282 800 | 295 326 500 | `draw_pixel` + холодный тайл на D3 (1024×1024, 10 слоёв, 24 кадра) |
| `p5_b11_playback_tick_200_frames_d6` | 60 | 95 400 | 113 300 | 227 400 | advance 100 мс + `get_playback_state` (200 кадров, 4 слоя) |
| `p5_b11_frame_preview_no_onion_d2` | 30 | 38 291 500 | 58 371 500 | 76 110 900 | `get_document_preview` кадра D2 (scale 1), scene-кэш тёплый |
| `p5_b11_frame_preview_onion_warm_d2` | 30 | 37 668 000 | 61 476 600 | 63 829 200 | тот же preview с onion (red_blue_tint, prev/next 1), preview-кэш тёплый |
| `p5_b11_onion_preview_after_ghost_edit_d2` | 10 | 56 042 200 | 67 591 800 | 70 597 600 | `draw_pixel` в соседний кадр + onion preview (кэш инвалидируется) |

Наблюдения:

- **B5:** preview pointer-move очень дешёвый (~0.107 мс/событие, растёт с числом точек из-за копирования списка в preview/derive); staging 10 событий ~0.76 мс; commit жеста ~30.8 мс в debug-профиле — доминирует применение `draw_polyline` с кистью 2 на полном cel’е 256×256 (CoW-копирование тайлов + commit/история); это кандидат на оптимизацию в P9 (батчинг/локальные границы paint-региона).
- **B7:** заливка масштабируется примерно линейно площади (25% ~22 мс, 50% ~45 мс, 100% 256×256 ~92 мс, 100% 512×512 ~455 мс в debug), т.е. основной объём — обход пикселей и формирование `PixelDraft`; отмена/Undo O(1) по ссылкам контента.
- **B9:** hit тайла ~0.6 мс (включая base64/JSON ответа); холодный тайл на D3 с 10 слоями ~180 мс median (10 слоёв × композит + редактирование `draw_pixel`), полный кадр D2 (16 тайлов после правки) ~75 мс. После серии B9-замеров scene-кэш D2: `entries=16, bytes=262144, hits=121, inserts=115, misses=115, explicit_invalidations=99` — правки инвалидируют только затронутые тайлы, остальные переиспользуются.
- **B11:** playback tick на 200 кадрах ~0.113 мс (построение `Timeline` + планировщик + события); onion preview в тёплом кэше сопоставим с no-onion (доминирует PNG-кодирование ~58–61 мс), после правки соседнего кадра onion preview дороже (~67.6 мс) из-за холодного рендера preview-тайлов; статистика preview-кэша после прогона: `hits=693, misses=27, inserts=27, stale_invalidations=11, explicit_invalidations=0, entries=16` — правки соседнего кадра корректно инвалидируют preview-тайлы (fail-safe по deps).

---

## 7. Исправленные по ходу P5 дефекты

1. **Copy-режимы `duplicate_frame` и `create_frame(source.mode=copy)` (ядро/приложение).** Новый cel получал `ContentId` исходного контента, хотя для него создавалась CoW-копия с новым `ContentId`; в результате «скопированный» cel фактически разделял пиксели с источником, а новый контент оставался осиротевшим. Исправлено: `new_cel.content_id = copied.id().clone()` в обоих местах; тесты `duplicate_frame_linked_cels_and_continuous_layers` проверяют независимость copy и совместное использование `ContentId` у link.
2. **Selection-tool терял `shape`.** `SESSION_KEYS` (ключи кисти/событий) включал `"shape"`, и `derive_primitive("selection")` удалял `shape` выделения; жест с явной формой вырождался в прямоугольный drag от точек. Исправлено: для selection удаляются только ключи кисти/событий, `shape` и `operation` сохраняются.
3. **Дубли координат в pointer-потоке.** `up` после `move` (или повторные события в той же точке) добавляли дублирующую точку, и штрих применял opacity/erase к одним пикселям дважды (interactive отличался от программного примитива). Исправлено: `unique_positions` удаляет последовательные одинаковые позиции для pencil/eraser.
4. **Синхронизация playback при удалении текущего кадра.** `PlaybackSession::reconcile_timeline` сравнивал только индекс кадра; если удалённый кадр заменялся другим по тому же индексу, событие `frame_changed` не эмитилось. Исправлено: сравнение и по индексу, и по `FrameId` (`timeline_changed` события state+frame).
5. **`playback_play` не читал `start_frame_id`/`start_frame_index`.** Использовались только `frame_id`/`frame_index`; исправлено с поддержкой обоих вариантов, плюс возобновление `Paused` и конфликт только при `Playing`.
6. **Потеря runtime при ошибках `playback_set_speed`/`playback_set_loop_mode`.** Валидация speed/режима/тега теперь выполняется до изъятия runtime или с восстановлением runtime при ошибке; `playback_set_speed` также синхронизирует активный кадр контекста после тика.
7. **`render_token` не учитывал scene-опции.** Для тайлов с не-дефолтным фоном/reference/pass-through токен совпадал с `scene_token`, что могло путать клиентский кэш. Исправлено: `render_token` = `scene_token` для дефолтных опций, иначе композит `<scene>:<options_hash>`; staged-токен включает options hash.
8. **`apply_view_intent` игнорировал `delta` и `factor` без `direction`.** Реализована обработка `delta` как двоичного exponent и умножение zoom при `factor` без direction.

---

## 8. Открытые вопросы и риски для следующих этапов

- **P6 (File Format Engine):** `.pixora`, PNG-декодер/сжатие, ASE/GIF/спрайт-листы и `open/save/export`, реальные roots/пути; оптимизации preview-листа (`packed`/`trim`/`power_of_two`/`extrude`) и `GroupTileCache`/рендер-оптимизации по итогам B9; после P6 headless-перезапуск сможет восстанавливать документы с диска.
- **P7 (Full MCP):** полный каталог 59 инструментов, включая интерактивные сессии/playback/render tiles при необходимости, полные resources/prompts, attached/HTTP/SSE/legacy, реальные задачи/отмена/прогресс; синхронизировать MCP-срез с новыми операциями API (сейчас 22 инструмента P4 зелёные).
- **P8/P9:** Desktop UI (Canvas View на `get_render_tiles`, timeline/playback на API-событиях, предпросмотр инструментов через `ToolSession`), динамический размер кисти по давлению (`pressure_size`), оптимизация commit-жеста/прямого рендера (B5/B9), hardening/fuzzing/release-baseline.
- **Риски:** рост числа операций API и необходимость синхронизации `OPERATIONS`/MCP/P7; консервативная документная инвалидация preview-кэша при structural изменениях (приемлемо для корректности, при необходимости — точечная инвалидация в P9); `apply_view_intent` не моделирует реальный viewport (fit=1.0) — UI-адаптер может уточнить в P8.

---

## 9. Следующий шаг

Этап **P6 — File Format Engine** (по `21_DEVELOPMENT_ROADMAP.md`): `.pixora` (контейнер, CRC, сжатие, миграции/восстановление), PNG-декодер/экспорт, `open/save/save_as`, ASE/GIF/спрайт-листы с учётом тегов/повторов/таймингов P5, реальные roots/пути (`--workspace`), thumbnails/preview-оптимизации; перед реализацией — `P6_PLAN.md`, при необходимости — новый IADR. MCP-срез и archtests поддерживать зелёными.
