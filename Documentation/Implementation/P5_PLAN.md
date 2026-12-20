# План этапа P5 — Full Tool Engine · Animation · Rendering cache

- **Дата:** 19.12.2026
- **Статус:** завершён (задачи P5-01…P5-10 закрыты; отчёт — [`P5_CORE_REPORT.md`](P5_CORE_REPORT.md))
- **Основание:** [`../Architecture/21_DEVELOPMENT_ROADMAP.md`](../Architecture/21_DEVELOPMENT_ROADMAP.md) (§P5), `07_TOOL_ENGINE.md`, `08_ANIMATION_ENGINE.md`, `05_RENDERING_ENGINE.md`, `12_APPLICATION_API.md`, `18_PERFORMANCE_ARCHITECTURE.md`, `19_TESTING_ARCHITECTURE.md`
- **Предусловие:** P4 завершён (см. [`P4_CORE_REPORT.md`](P4_CORE_REPORT.md))
- **Итог:** фактические контракты, отклонения и ограничения — в [`P5_CORE_REPORT.md`](P5_CORE_REPORT.md) §5 и [`IADR-0006`](adr/IADR-0006-p5-tool-engine-animation-rendering-cache.md).

---

## 1. Цель и границы этапа

**Цель:** довести до полного объёма инструменты, анимацию и кэш рендера; завершить все API-операции, не зависящие от файловых форматов.

**Входит в P5:**

- **Интерактивные инструменты (все 12 через `ToolSession`):** `pencil`, `eraser`, `eyedropper`, `paint_bucket`, `line`, `rectangle`, `filled_rectangle`, `ellipse`, `filled_ellipse`, `selection`, `move` (режимы `cel`/`pixels`), `zoom` → `ViewIntent`.
- **Pointer-поток:** начальный `pointer` в `begin_tool_session`, плоские события и вложенный `event {type: move|down|up|cancel, x, y, pressure?, modifiers?}`, проверка порядка (`down` первым, запрет событий после `up`), `pressure` 0..1 и флаг `pressure_size`, модификатор `shift` (линия для pencil, angle snap 45° для line), `cancel`/`tool_cancel` с откатом, live-preview (bounds/kind/derived primitive), освобождение lease при отмене/ошибке.
- **Кисти/чернила:** `Brush` (square/circle/pixel, size 1..=64) для line/pencil и width для фигур; `Ink::{Normal, Copy}`; `opacity`; проверка/невалидные значения; `parse_brush` в `draw.rs` (`brush {size|width, shape}`, legacy `size`/`width`/`shape`).
- **Parity Interactive ↔ программные примитивы:** каждый интерактивный жест порождает те же `ChangeSet`/пиксели, что `draw_polyline`/`draw_line`/`draw_rectangle`/`draw_ellipse`/`fill_area`/`erase_stroke`/`create_selection`/`move_layer_content`/`move_selection`/`sample_color`; parity для RGBA, Indexed, Grayscale.
- **Расширение API `erase_stroke`:** freehand-стирание кистью по полилинии (правила фона/Indexed/opacity как у `erase_area`), зарегистрировано в `mutations`, `OPERATIONS`, `get_capabilities`; интерактивный `eraser` переведён с bounding-rect на freehand-штрих.
- **Анимация (ядро `pixora-core::animation`):** `Timeline`, `PlaybackMode::{Once, Loop, LoopTag, AllFrames}`, `PlaybackPlan::build`, `cycle_sequence` (Forward/Reverse/PingPong/PingPongReverse без дублей граничных кадров), `select_tag` (явный тег / самый специфичный), `PlaybackState`/`planner_advance`, `PlaybackSession` (виртуальные часы `Clock::monotonic_ms`, скорость 0.05..=16, пауза/возобновление/стоп/шаг, catch-up бюджет с коалесингом `catch_up`, синхронизация с изменениями таймлайна), `neighbor_frames`/`FrameNavigator`, `export_sequence` (направления/повторы/`GIF_DELAY_ROUNDED`/`TAG_REPEAT_ZERO_AS_ONE`).
- **Playback API приложения:** `playback_play` (`mode`, `tag_id`, `speed`, `start_frame_id`/`start_frame_index`, `subtags` → `UNSUPPORTED_PARAMETER`), `playback_pause`, `playback_stop`, `playback_step` (`direction next|prev`, `tag_id?`), `playback_set_speed`, `playback_set_loop_mode`, `get_playback_state`; эфемерные runtime’ы на контекст, синхронизация `context.active_frame_id`, возобновление из `Paused` через `playback_play`, очистка при закрытии документа/истечении контекста; ответы `{playback {...}, events [frame_changed|state_changed|finished]}`.
- **ViewState/API:** `apply_view_intent` (`type:"zoom"`, `direction in|out|set`, `factor`/`delta`/`set`/`zoom`, `fit`, `pan{x|dx,y|dy}`), clamp 0.05..=64, `view_state{zoom,pan}` на контекст; Zoom-инструмент отдаёт `view_intent` в preview/`tool_end`.
- **Frame ops/теги/linked cels/continuous:** `create_frame`/`duplicate_frame` (`auto`/`copy`/`link`, `include_in_tags`), `delete_frame` (подтверждение, `LAST_FRAME`, обновление тегов), `reorder_frames` (`normalize_tags`, `TAG_RANGE_INVALID`), `set_frame_duration(s)` (`all`/`range`/`items`), `create/update/delete_animation_tag`, `get_timeline`/`get_animation_info`/`get_frame_info`; linked cels разделяют `ContentId`, редактирование разрывает связь только у целевого cel’а (CoW), `continuous` влияет на `duplicate_frame(mode=auto)`.
- **Onion skin:** интеграция в рендер через общий `neighbor_frames` (merge/red_blue_tint, behind/in_front, loop_tag, currentLayerOnly, лимиты policy); рендер onion идёт через `PreviewTileCache`.
- **Кэш рендера:** `PreviewTileCache` (отдельный budget/TTL 5000 мс, LRU по байтам, deps по всем кадрам, stale/expired инвалидация), `scene_token` (FNV-1a 16 hex), `preview_options_hash`, `preview_token`; `RenderService` с `Clock`, `get_preview_tile`, `render_tile_uncached`, рендер onion через preview-кэш; сценарные токены/кеш не загрязняются onion.
- **Render tiles API:** `get_render_tiles` (`tiles[{tx,ty}]` до 256 с дедупликацией или `region`, `options{background, include_reference_layers, allow_pass_through, onion_skin}`, `transaction_id?` → staged overlay без записи в кэш), ответ `tiles[{tx,ty,x,y,width,height,rgba_base64,token}]`, `scene_token`/`render_token`, `frame_id/index`, `revision`, `cache{scene,preview}`, `staged`/`preview`, `warnings`, `no_change`; `render_cache_stats`/`render_cache_limits` диагностика.
- **API-полнота без файловых форматов:** обновлён список `get_capabilities.operations`; все новые операции покрыты тестами; MCP-срез P4 остаётся рабочим (22 инструмента, `p4_*` зелёные; полный MCP — P7).
- **Тесты:** core `p5_animation` (6) и `p5_render_cache` (3); app `p5_render_api` (2), `p5_tools` (6), `p5_animation_api` (5), `p5_goldens` (3 теста, 5 новых golden PNG); ручные ignored-бенчмарки `p5_benchmarks` (B5/B7/B9/B11, 15 замеров); обновлены P3 parity-тест eraser и golden `p3_spritesheet_frames.png`.
- **Документация:** `P5_PLAN.md`, `P5_CORE_REPORT.md`, `adr/IADR-0006-p5-tool-engine-animation-rendering-cache.md`; обновлены `Documentation/Implementation/README.md` и корневой `README.md`.

**Не входит в P5 (отложено, зафиксировано в отчёте и IADR-0006):**

- Динамическое изменение размера кисти по давлению (`pressure_size` парсится/валидируется, но размер не масштабируется по точкам) — P9/UI-полировка;
- оптимизации preview-листа (`packed`, `trim`, `power_of_two`, `extrude`) — P6 (файловые форматы/лист);
- `GroupTileCache` и SIMD/параллельные оптимизации рендера — P6/P9 (профилирование B9);
- файловые форматы `.pixora`/PNG-декодер/ASE/GIF, `open/save/export` — P6;
- полный MCP-каталог 59 инструментов и новые playback/render-tiles инструменты в MCP — P7 (срез P4 не расширялся);
- Desktop UI — P8; rate limiting/hardening/release — P9.

---

## 2. Задачи

### P5-01. Tool Engine: кисти, чернила и общий разбор параметров

- `mutations/draw.rs`: `parse_brush(params, default_size)` (`brush {size|width, shape}` или top-level `size`/`width`/`shape`), `brush_is_single_pixel`; `op_draw_line`/`op_draw_polyline` используют `parse_brush`.
- `op_erase_stroke`: freehand-стирание по `points` с кистью, `opacity`, `clip_to_selection`, фон/Indexed-ограничения как у `erase_area`; регистрация в `mutations/mod.rs`, `OPERATIONS`, `get_capabilities`.
- `tools/geometry.rs::snap_to_angle` (45° snap: доминирующая ось), реэкспорт из `pixora_core::tools`; расширение JSON-схем дескрипторов инструментов (`brush`, `size`, `shape`, `modifiers`, `angle_snap`, `pressure_size`).

### P5-02. Интерактивные сессии всех 12 инструментов

- `ops_tools.rs`: разбор `pointer`/`event` (плоский и вложенный, `type|kind`, `pressure`, `modifiers`), консолидация параметров (`parameters` + верхний уровень), превью с `data.primitive`/`derived`, `view_intent` для zoom.
- `derive_primitive`: pencil (shift→`draw_line`; одиночная точка → `draw_pixel` или штамп `draw_polyline [p,p]`; иначе `draw_polyline` с кистью), eraser → `erase_stroke`, line (`angle_snap`/shift → `draw_line`), rectangle/filled_rectangle/ellipse/filled_ellipse → `draw_rectangle`/`draw_ellipse`, paint_bucket (`sample_merged`→`visible_composite` → `fill_area`), selection (`shape`/operation → `create_selection`, drag → прямоугольник), move (`cel`→`move_layer_content`, `pixels`→`move_selection`), zoom/eyedropper read-only без lease.
- Дедипликация последовательных одинаковых координат для штрихов (up после move не штампует пиксель повторно); сохранение `shape` у selection; проверка порядка событий и откат при ошибках/cancel; `pressure` 0..1.

### P5-03. Анимационное ядро `pixora-core::animation`

- `Timeline{frames,tags}` from `&Document`, `PlaybackMode`, `PlaybackPlan::build`/`range`/`position_of`/`initial_direction`, `cycle_sequence`, `select_tag`, `start_state`, `planner_advance`, `PlaybackStatus`.
- `PlaybackSession::start`/`tick`/`pause`/`resume`/`stop`/`step`/`set_speed`/`set_loop_mode`, `with_max_catchup_steps`, `PlaybackEvent`, `reconcile_timeline` (изменения длительностей/удаление кадров/тегов, сравнение frame identity), `neighbor_frames` (loop tag/линейный клип, painter order), `FrameNavigator`, `export_sequence`/`FrameSelection`/`ExportSequence`.

### P5-04. Onion skin и рендер-ядро

- `compositor.rs::compute_onion_ghosts` через `animation::neighbor_frames` (единая логика границ/тегов для onion и playback).
- `render/cache.rs`: `scene_token` (FNV-1a 16 hex по версиям дерева/слоёв/cel/палитры и content id), `fnv1a_*`.
- `render/preview_cache.rs`: `PreviewTileCache`, `PreviewTileKey`, `PreviewTileDeps` (scene deps + options hash + deps всех кадров), `FrameTileDeps`, `CachedPreviewTile`, `PreviewCacheStats::to_json`, TTL/LRU/stale/expired/explicit invalidation, `compute_preview_tile_deps`.
- `render/service.rs`: `RenderService::with_clock`, `with_cache_budgets`, `preview_cache(_mut)`, `cache_stats`/`preview_cache_stats`, `get_scene_tile`, `get_preview_tile`, `render_tile_uncached`, `render` (plain → scene cache; onion → tiled preview cache), `preview_options_hash`, `preview_token`.

### P5-05. `get_render_tiles` и диагностика кэша

- `ops_render.rs`: `get_render_tiles` (обязательный `document_id`, `frame_id`/`frame_index` или активный кадр контекста, `tiles` ≤256 с дедупликацией либо `region`, `options`, `transaction_id` для staged), валидация координат/опций/лимитов, `scene_token`/`render_token` (композит с options hash для не-дефолтных опций), staged-токен `staged:<tx>:<hash>:<options>`, `cache{scene,preview}`, `warnings`, `no_change`.
- `PixoraApp::render_cache_stats`/`render_cache_limits`; preview-операции переведены на общий `RenderService` (staged preview — напрямую, без загрязнения кэшей).

### P5-06. Playback API и ViewState

- `ops_playback.rs`: `playback_play` (валидация mode/tag/speed/start, `subtags` → `UNSUPPORTED_PARAMETER`, конфликт при `Playing`, resume при `Paused`, fresh start при `Finished/Stopped`/явном старте), `playback_pause`, `playback_stop`, `playback_step`, `playback_set_speed` (тик + синхронизация кадра, восстановление runtime при ошибке), `playback_set_loop_mode` (валидация до изъятия runtime), `get_playback_state` (тик/синтез stopped), `apply_view_intent` (zoom factor/delta/set/fit/pan, clamp).
- `app.rs`: `PlaybackRuntime`, `ViewState`, карты `playbacks`/`view_states`, очистка в `housekeeping`/`close_document`, диспетчеризация; контекст синхронизируется с текущим кадром playback.

### P5-07. Frame ops, теги, linked cels

- Проверка и исправление `create_frame`/`duplicate_frame` copy-режимов (новый cel получает `ContentId` скопированного контента, а не исходный); `auto` использует `continuous`; linked cels делят `ContentId` до первой правки (CoW-разрыв только у целевого cel’а).
- Покрытие тестами `create/duplicate/delete/reorder_frames`, `set_frame_duration(s)` (all/range/items), `create/update/delete_animation_tag`, `get_timeline`/`get_animation_info`/`get_frame_info`, `normalize_tags`, `include_in_tags`, `NEEDS_CONFIRMATION`/`LAST_FRAME`/`TAG_RANGE_INVALID`.

### P5-08. Тесты P5 (core + app + golden)

- `crates/pixora-core/tests/p5_animation.rs` (6), `p5_render_cache.rs` (3).
- `crates/pixora-app/tests/p5_tools.rs` (6): все 12 инструментов, кисти/чернила/opacity/модификаторы, preview, parity RGBA/Indexed/Grayscale, ошибки/отмена/права.
- `p5_animation_api.rs` (5): capabilities, frame ops, теги/запросы, linked cels/continuous, playback lifecycle с `VirtualClock`, view intent.
- `p5_render_api.rs` (2): tiles/region/options/onion/staged/errors/cache/apply_view_intent.
- `p5_goldens.rs` (3 теста, 5 golden PNG): `p5_rgba_tools`, `p5_indexed_tools`, `p5_gray_tools`, `p5_onion_red_blue`, `p5_onion_merge_checker`.
- Обновление P3: parity eraser → `erase_stroke`; регенерация `p3_spritesheet_frames.png` под freehand-стирание.

### P5-09. Бенчмарки B5/B7/B9/B11

- `crates/pixora-app/tests/p5_benchmarks.rs` (ignored, 15 замеров): B5 pointer-move preview / staging / commit на D2; B7 flood fill 25/50/100% на 256×256 и 100% на 512×512; B9 edit+cold tile / hit tile / full-frame tiles на D2 и cold tile на D3 (1024×1024, 10 слоёв, 24 кадра); B11 playback tick на D6 (200 кадров) и onion/no-onion preview.

### P5-10. Интеграция, проверки, отчёт, IADR, README

- `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace --all-targets --locked`, `cargo doc --workspace --no-deps --locked`, `.\scripts\check.ps1`.
- Документы: `P5_PLAN.md`, `P5_CORE_REPORT.md`, `adr/IADR-0006-p5-tool-engine-animation-rendering-cache.md`; обновить `Documentation/Implementation/README.md` и корневой `README.md`.

---

## 3. DoD P5

1. Все 12 интерактивных инструментов работают через `ToolSession` (pointer-поток, preview, отмена, модификаторы, read-only zoom/eyedropper без lease) и дают parity с программными примитивами в RGBA/Indexed/Grayscale; `Ink::{Normal,Copy}`, brush size/shape и opacity покрыты тестами.
2. `PlaybackPlanner`/`PlaybackSession` (все режимы/направления/repeat, виртуальные часы, скорость, пауза/шаг, catch-up, sync таймлайна) и playback-API с событиями/конфликтами/cleanup покрыты табличными и интеграционными тестами; frame ops/теги/linked cels/continuous и `get_timeline`/`get_animation_info`/`get_frame_info` проверены.
3. Onion skin (merge/red_blue_tint, behind/in_front, loop tag, лимиты) интегрирован в рендер и покрыт golden PNG; `PreviewTileCache` (hit/miss/TTL/LRU/stale/invalidation/сравнение с fresh) и `SceneTileCache`-токены покрыты тестами; `get_render_tiles` отдаёт scene/preview/staged тайлы и не загрязняет кэши.
4. Все API-операции без файловых форматов покрыты тестами; `get_capabilities.operations` актуален; MCP-срез P4 не сломан.
5. B5/B7/B9/B11 smoke-замеры сняты и зафиксированы в отчёте (без CI-порогов).
6. `pixora-core` dependency-free; `pixora-app` зависит только от `pixora-core` (dev — `pixora-testkit`); `pixora-mcp` — только `pixora-app` + `pixora-observability` (dev — `pixora-testkit`); archtests 9/9.
7. `fmt`/`clippy -D warnings`/`test --workspace --all-targets --locked`/`doc`/`check.ps1` зелёные; отчёт P5, IADR-0006 и README обновлены.

---

## 4. Риски и меры

| Риск | Влияние | Мера |
|---|---|---|
| Расхождение interactive ↔ programmatic после новых модификаторов/кистей | Разные пиксели UI и API | Единый `derive_primitive` → существующие mutation-операции; parity-тесты по пикселям для всех инструментов и цветовых режимов |
| Повторный штамп пикселей на `up`/дублях событий | Двойная opacity/стирание | Дедипликация последовательных координат в штрихах; отдельные parity-тесты |
| Ошибки в семантике playback (теги, repeat, pause/resume, sync) | Неверные кадры/зависание | Ядро `pixora-core::animation` без UI/OS-времени; табличные тесты + виртуальные часы; события синхронизации при изменении таймлайна |
| Загрязнение scene-кэша onion-тайлами/устаревание после правок соседних кадров | Некорректный рендер | Отдельный `PreviewTileCache` с deps по всем кадрам, TTL и LRU; fail-safe сравнение deps; тесты stale/TTL/изоляции |
| Клиентский кэш тайлов путает фон/опции | Артефакты отображения | `render_token` включает options hash (кроме дефолтных опций), staged-токен включает tx и options hash; тесты |
| Linked cels: случайная связь после copy/редактирования | Порча соседних кадров | Исправлен copy `ContentId`; CoW-разрыв только целевого cel’а; тесты auto/link/copy + continuous |
| Производительность flood fill/рендера/playback | Лаги UI | B5/B7/B9/B11 smoke-замеры; узкие места зафиксированы, оптимизации (GroupTileCache, preview-лист) — P6/P9 |
| Расширение API ломает MCP-срез | Регрессия P4 | `pixora-mcp` не расширялся; все `p4_*` тесты прогоняются в `check.ps1`; новые операции доступны через `PixoraApp` и `get_capabilities` |

---

## 5. Ссылки

- Отчёт: [`P5_CORE_REPORT.md`](P5_CORE_REPORT.md)
- Решения: [`adr/IADR-0006-p5-tool-engine-animation-rendering-cache.md`](adr/IADR-0006-p5-tool-engine-animation-rendering-cache.md)
- Предыдущий этап: [`P4_CORE_REPORT.md`](P4_CORE_REPORT.md), [`IADR-0005`](adr/IADR-0005-p4-mcp-vertical-slice-decisions.md)
- Следующий этап: P6 — File Format Engine (`README.md` § Следующий шаг)
