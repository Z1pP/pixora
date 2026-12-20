# IADR-0006. Решения этапа P5: Tool Engine, анимация/playback, onion skin и кэш рендера

- **Статус:** Accepted (19.12.2026)
- **Область:** `pixora-core::{tools, animation, render}`, `pixora-app::{ops_tools, ops_playback, ops_render, ops_preview, mutations::draw, mutations::animation, app}`, golden PNG P5, бенчмарки B5/B7/B9/B11
- **Связанные документы:** [`P5_PLAN.md`](../P5_PLAN.md), [`P5_CORE_REPORT.md`](../P5_CORE_REPORT.md), `Documentation/Architecture/07_TOOL_ENGINE.md`, `08_ANIMATION_ENGINE.md`, `05_RENDERING_ENGINE.md`, `12_APPLICATION_API.md`, `18_PERFORMANCE_ARCHITECTURE.md`, `19_TESTING_ARCHITECTURE.md`, `21_DEVELOPMENT_ROADMAP.md` (§P5)
- **Связанные IADR:** IADR-0001 (стек/нулевые зависимости), IADR-0003 (история/рендер/кэш P2), IADR-0004 (Application API P3), IADR-0005 (MCP-срез P4)

---

## 1. Контекст

P5 должен был довести до полного объёма три подсистемы без изменения архитектурных границ (UI/MCP/CLI работают с одним ядром через `PixoraApp`):

- все 12 интерактивных инструментов через `ToolSession` с pointer-потоком, preview, отменой, модификаторами, кистями/чернилами и parity с программными примитивами;
- `PlaybackPlanner`/`PlaybackSession`, frame/tag/linked-cel операции, onion skin и интерактивные playback-операции API;
- кэш рендера (scene/preview), токены, `get_render_tiles`, preview через кэш и staged overlay-тайлы;
- API-полнота без файловых форматов и обновление MCP-среза/archtests при изменении API.

Ключевые степени свободы: как переиспользовать существующие mutation-примитивы из интерактивных сессий; как трактовать freehand-erase, `shape` выделения и дубли pointer-событий; как разделить scene- и preview-кэши и токены; какую семантику придать `playback_play` из `Paused`, `playback_step` без runtime, `start_frame_*` и `apply_view_intent.delta`; где хранить эфемерные playback/view-state и как обеспечить их очистку.

---

## 2. Принятые решения

### 2.1. Интерактивные инструменты: единый `derive_primitive` → существующие mutation-операции

- `ToolSession` в `pixora-core` остаётся переносимым состоянием (жизненный цикл, точки, preview, view intent); приложение (`ops_tools.rs`) транслирует накопленные точки в **существующие** mutation-операции: `draw_pixel`, `draw_line`, `draw_polyline`, `draw_rectangle`, `draw_ellipse`, `fill_area`, `erase_stroke`, `create_selection`, `move_layer_content`, `move_selection`, `sample_color`. Отдельной дублирующей геометрии/ink-логики в интерактивном пути нет — parity с программными примитивами обеспечивается конструкцией и проверяется по пикселям.
- **Параметры:** `brush {size|width, shape}` или legacy top-level `size`/`width`/`shape`; `op_draw_line`/`op_draw_polyline` используют общий `parse_brush`; фигуры получают `width` из кисти; `Ink::{Normal, Copy}` и `opacity` применяются через общий `parse_paint_spec` (проверка/ошибки `UNSUPPORTED_PARAMETER`/`VALUE_OUT_OF_RANGE`).
- **Pencil:** `shift`/`line_mode` → `draw_line`; одиночная позиция → `draw_pixel` (1px/pixel) или штамп `draw_polyline [p,p]` (кисть >1); иначе `draw_polyline`. **Line:** `angle_snap`/`shift` → `snap_to_angle` (45°, доминирующая ось/диагональ) → `draw_line`. **Shapes:** rect по двум точкам + `filled`/`width`; ellipse аналогично. **Bucket:** `sample_merged` → `fill_area(source:"visible_composite")`. **Move:** `mode=cel` → `move_layer_content`, `mode=pixels` → `move_selection`; dx/dy из двух точек или явных параметров.
- **Selection и `shape`:** ключ `"shape"` используется и для формы кисти, и для формы выделения; для `selection` удаляются только ключи кисти/событий, `shape`/`operation` сохраняются и передаются в `create_selection` без изменений. Drag без `shape` строит прямоугольник по двум точкам.
- **События и preview:** `begin_tool_session` принимает начальный `pointer`/`event`; `tool_pointer` принимает плоские поля или вложенный `event {type|kind, x, y, pressure?, modifiers?}`. Порядок: первое событие — `down`, после `up` события запрещены; ошибка удаляет сессию, откатывает staging-транзакцию и освобождает lease. `pressure` валидируется в `0.0..=1.0`. Preview (`ToolPreview`) содержит `bounds`, `point_count`, `data.{last, primitive, derived}`; zoom дополнительно отдаёт `view_intent`.
- **Дедупликация координат:** для `pencil`/`eraser` последовательные точки с одинаковыми `(x,y)` схлопываются (`unique_positions`), чтобы `up` после `move` или повторные события не применяли opacity/erase дважды. Граничные `down`/`up` в разных координатах сохраняются (позволяют рисовать линию/прямоугольник без промежуточных `move`).
- **Eraser переведён на freehand-штрих:** интерактивный Eraser всегда вызывает новую API-операцию `erase_stroke` (кисть по полилинии), а не `erase_area`. Причина: архитектурный `07_TOOL_ENGINE.md` описывает свободное стирание кистью; прямоугольное стирание остаётся `erase_area`. Семантика `opacity`/Indexed/фона повторяет `erase_area`.
- **Read-only инструменты:** `zoom`/`eyedropper` не открывают транзакцию и не берут lease; `eyedropper` в `tool_end` вызывает `sample_color` и возвращает `sample`; `zoom` возвращает `ViewIntent` (`{type:"zoom", direction, factor|delta|set, anchor}`), обновляемый на каждом pointer-событии.
- **`pressure_size`:** параметр принимается и валидируется, давление точек сохраняется и проверяется, но динамическое масштабирование размера кисти по давлению пока не реализовано (зафиксировано как ограничение P5; кандидат на P9/UI-полировку).

### 2.2. Анимационное ядро (`pixora-core::animation`)

- Ядро не зависит от UI/OS-времени: планировщик (`PlaybackPlan`/`planner_advance`) и драйвер (`PlaybackSession`, передаётся `now_monotonic_ms` из `Clock`) — чистые структуры; приложение передаёт `app.clock.monotonic_ms()`, тесты — `VirtualClock`.
- **Режимы:** `Once` — один проход (или один цикл явного тега); `Loop` — бесконечно весь документ или явный тег (`repeat>0` у тега делает проход конечным); `LoopTag` — явный тег или авто-выбор; `AllFrames` — всегда все кадры, теги игнорируются. Неизвестный явный тег/кадр → `TAG_NOT_FOUND`/`FRAME_NOT_FOUND`.
- **Циклы и направления:** `cycle_sequence` для `Forward/Reverse` — диапазон в порядке направления; `PingPong` = `[start..=end]` + `(start+1..end).rev()`; `PingPongReverse` — обратный forward + хвост; граничные кадры не дублируются (например, 1..3 ping-pong = `[1,2,3,2]`). `passes_done` считает завершённые циклы; финальный шаг конечного playback остаётся на последнем кадре и переводит статус в `Finished`.
- **Авто-выбор тега (`select_tag`):** явный тег всегда приоритетен; иначе среди содержащих кадр выбирается минимальный диапазон, затем меньший `start_index`, затем более поздний в списке документа.
- **`PlaybackSession`:** скорость `0.05..=16` (`set_speed` валидирует); `elapsed_us` копится только в `Playing`; `pause`/`resume` сбрасывают `last_tick_ms`; `step` запрещён в `Playing` (`CONFLICT playback_playing`), ограничен тегом/документом и переводит `Stopped/Finished → Paused`. Catch-up за один `tick` ограничен бюджетом (`DEFAULT_MAX_CATCHUP_STEPS=8`, жёсткий предел 4096 шагов); при превышении бюджета эмитится последний кадр с причиной `"catch_up"` вместо потока всех промежуточных событий.
- **Синхронизация таймлайна:** `tick`/`step`/`set_loop_mode` сверяют `Timeline`; при изменении длительностей применяются новые длительности; удалённый текущий кадр мапится на ближайший валидный индекс; сравнение идёт и по индексу, и по `FrameId` (замена кадра тем же индексом даёт `frame_changed`); изменения плана/кадра эмитят `state_changed`/`frame_changed` с причиной `"timeline_changed"`.
- **Onion neighbors:** `neighbor_frames` — общий источник для onion skin (`compute_onion_ghosts`) и навигации: линейный клип без тега либо wrap внутри активного/явного тега при `loop_tag=true`; порядок — дальние prev → ближние prev → дальние next → ближние next; текущий кадр исключается; `distance` определяет `opacity_base - opacity_step*(distance-1)`.
- **Экспортные последовательности:** `export_sequence` детерминированно разворачивает `All`/`Tag`/`Indices` с учётом direction и (опционально) `repeat` тега; `repeat=0` при `use_tag_repeat` → один проход + `TAG_REPEAT_ZERO_AS_ONE`; `delay_cs = clamp(round(ms/10),1,65535)` + `GIF_DELAY_ROUNDED` при неровных 10 мс; лимит 1 000 000 кадров.

### 2.3. Playback API, ViewState и хранение состояния

- Runtime воспроизведения — **эфемерный, на контекст** (`PixoraApp.playbacks: BTreeMap<ContextId, PlaybackRuntime>`), не мутирует документ и не создаёт историю; `PlaybackSession` не сериализуется. `view_states: BTreeMap<ContextId, ViewState>` (zoom/pan) — тоже эфемерны.
- `playback_play`:
  - при активном `Playing` — `CONFLICT details.reason="playback_already_active"`;
  - при `Paused` без явного `start_frame_*` — **возобновление** той же сессии (`state_changed/reason:"resume"`; опционально обновляются speed/mode/tag), что даёт паузу/возобновление без отдельной операции;
  - при `Finished`/`Stopped` или явном старте — новая сессия; старт по умолчанию — активный кадр контекста; поддерживаются `start_frame_id`/`start_frame_index` (и алиасы `frame_id`/`frame_index`); `subtags` → `UNSUPPORTED_PARAMETER`.
- `playback_pause` идемпотентна для `Paused`; на `Finished`/без runtime — `CONFLICT no_playback`. `playback_stop` удаляет runtime и возвращает `stopped` + `state_changed/stop`. `playback_step` без runtime создаёт paused-сессию от активного кадра контекста (шаг — view-состояние). `playback_set_speed` и `playback_set_loop_mode` применяются к активной сессии; при отсутствии runtime сохраняют состояние в новой остановленной сессии; валидация параметров выполняется до изъятия runtime, при ошибке runtime сохраняется/восстанавливается.
- Все playback-операции возвращают `{playback, events[]}`; `events` — локальный ответ API, не события `EventBus` (шина документа не пополняется эфемерными playback-событиями). `get_playback_state` без runtime синтезирует `stopped` на активном кадре контекста.
- `context.active_frame_id` синхронизируется с текущим кадром playback после play/pause/stop/step/set_speed/set_loop_mode/get_playback_state; очистка runtime/view-state выполняется в `housekeeping` (истечение контекстов) и `close_document`.
- **`apply_view_intent`:** `type:"zoom"`; `set`/`zoom` — абсолютный zoom; `direction in|out` с `factor` (по умолчанию 1.25) — умножение/деление; `factor` без direction — умножение; `delta` — двоичный exponent (`factor = 2^delta`, multiplicative zoom); `fit` сбрасывает zoom=1.0 и pan=(0,0) (headless baseline без viewport); `pan {x|dx,y|dy}` аддитивен; clamp `0.05..=64`; `anchor` принимается в intent, но в headless ViewState не влияет на zoom/pan.
- **Frame ops / linked cels:** исправлены copy-режимы `duplicate_frame` и `create_frame(source.mode=copy)` — новый cel получает `ContentId` скопированного контента (CoW-копия), а не `ContentId` источника. Linked cels разделяют только `ContentId` (placement независим); редактирование целевого cel’а создаёт новый `ContentId` только для него; `continuous`-слой при `duplicate_frame(mode=auto)` даёт linked cel’ы, остальные — copy.

### 2.4. Кэш рендера и токены

- **Два независимых кэша:** `SceneTileCache` (как в P2, ключ `(doc, frame, tile)` + fail-safe scene deps) и новый `PreviewTileCache` (ключ `(doc, frame, tile, options_hash)`, свой byte budget `Policy.cache.preview_tile_bytes`, TTL 5000 мс, LRU). Preview-тайлы **никогда** не попадают в scene-кэш и наоборот.
- **Onion-рендер** в `RenderService::render` идёт через `render_tiled_preview` → `get_preview_tile` (preview-кэш); plain-рендер — через scene-кэш. `render_direct` и `render_tile_uncached` кэши не используют.
- **Deps preview-тайла:** `scene` deps целевого кадра + `options_hash` (background, reference, pass-through, все поля `OnionSkinOptions`, включая `scope_tag_id`/`scope_layer_id`) + `FrameTileDeps` **всех кадров документа** (palette version + cel versions/content_id, пересекающие тайл). Это делает инвалидацию fail-safe при правке ghost-кадра. `PreviewTileCache::invalidate_dirty` консервативен: structural/palette/multi-frame изменения очищают документ целиком; одиночный кадр/регион — точечно.
- **Токены:**
  - `scene_token(snapshot, frame)` — FNV-1a 16 hex по версиям дерева/порядка кадров/палитры/слоёв/cel и `ContentId` целевого кадра; не зависит от preview-опций.
  - `preview_options_hash(request)` — FNV-1a по background/reference/pass-through/onion-полям.
  - `preview_token(snapshot, request)` — hash от scene token + options hash + тегов (влияют на onion loop).
  - `render_token` в `get_render_tiles`: равен `scene_token` для дефолтных scene-опций (`transparent`, reference=false, pass-through=true), иначе `<scene_token>:<options_hash>`; для onion — `preview_token`; для staged — `staged:<tx>:<state_hash>:<options_hash>`. Это исключает коллизии клиентского кэша при смене фона/опций и гарантирует разные токены onion vs scene.
- **Staged overlay:** `get_render_tiles` с `transaction_id` владельца читает staging-документ через `read_view` и рендерит тайлы `render_tile_uncached`; токен включает `tx` и hash состояния; кэши не затрагиваются.
- **`get_render_tiles`:** до 256 тайлов (дедупликация с сохранением порядка) или `region` (row-major `ty`→`tx`, edge-тайлы клипятся холстом, `rgba_base64` — сырые RGBA8); опции валидируются строго; `cache{scene,preview}` и `PixoraApp::{render_cache_stats, render_cache_limits}` дают диагностику.
- **Preview API:** committed `get_document_preview` для document/frame/layer/region использует `RenderService::render` (scene/preview кэш); staged-preview по-прежнему рендерится напрямую без кэшей.

### 2.5. API, MCP-срез и тесты

- В `get_capabilities.operations` добавлены `erase_stroke`, `get_render_tiles`, `playback_play/pause/stop/step/set_speed/set_loop_mode`, `get_playback_state`, `apply_view_intent`; `get_render_tiles` и playback/view-операции — UI-локальные (в MCP v1.0 не экспортируются).
- **MCP-срез P4 не расширялся:** 22 инструмента и контрактные тесты `p4_*` остались зелёными; новые операции доступны через `PixoraApp` и `get_capabilities`. Полный каталог и MCP-обвязка playback/render tiles — P7.
- **Тесты P5:** core `p5_animation` (6) + `p5_render_cache` (3); app `p5_render_api` (2), `p5_tools` (6), `p5_animation_api` (5), `p5_goldens` (3 теста, 5 golden PNG); ignored `p5_benchmarks` (15 замеров B5/B7/B9/B11). P3 parity eraser обновлён на `erase_stroke`, golden `p3_spritesheet_frames.png` регенерирован (9 пикселей в локальной области (3,2)).
- **Зависимости/archtests:** `pixora-core` dependency-free, `pixora-app` — только `pixora-core` (dev `pixora-testkit`), `pixora-mcp` — `pixora-app` + `pixora-observability` (dev `pixora-testkit`); archtests 9/9 без изменений.

---

## 3. Последствия и ограничения

1. **`erase_stroke` — расширение API**, отсутствовавшее в исходном списке операций; оно необходимо для freehand-erase и доступно через `PixoraApp`/`get_capabilities`. Интерактивный Eraser больше не использует `erase_area`; parity P3 обновлён. `erase_area` остаётся для прямоугольного стирания.
2. **`pressure_size` не влияет на размер кисти:** давление валидируется/сохраняется в точках, но динамического размера кисти по точкам нет. Это ограничение P5; расширение — P9/UI.
3. **Preview-кэш консервативен и не разделяет группы:** `invalidate_dirty` для preview может очищать документ шире, чем нужно (structural/palette/несколько кадров); `GroupTileCache` не реализован, pass-through/isolation/clipping/zIndex обслуживаются общим `Compositor`. Оптимизации — P6/P9 по результатам B9.
4. **Staged-тайлы не кэшируются:** каждый запрос staged-overlay рендерит тайлы заново; это гарантирует отсутствие загрязнения кэшей, но дороже при частом обновлении. Оптимизация — при необходимости в P9.
5. **Playback-события не идут в EventBus:** UI/клиент получает их из ответов `playback_*`/`get_playback_state` (события эфемерны). Фоновая доставка через подписки/таймеры — P8/P9.
6. **`playback_play` из `Paused` возобновляет сессию;** явный `start_frame_*` перезапускает. Если клиенту нужен отдельный `playback_resume`, его можно добавить без ломки контракта (алиас).
7. **`apply_view_intent` не моделирует viewport:** `fit` — базовый zoom=1/pan=0, `anchor` не влияет на headless ViewState, `delta` — двоичный exponent. Реальный fit-to-window/zoom-around-cursor — зона UI-адаптера (P8).
8. **Linked cels:** редактирование одного cel’а разрывает связь только у него (CoW); массовое редактирование связанных cel’ов (`edit_linked`) не поддерживается (вне v1.0). `continuous` действует только на `duplicate_frame(mode=auto)`.
9. **MCP-срез:** 22 инструмента P4 без новых операций; MCP-обёртки для playback/render tiles/интерактивных сессий и полный каталог — P7.
10. **Нет файловых форматов и оптимизаций preview-листа:** `packed`/`trim`/`power_of_two`/`extrude` и `.pixora`/PNG-декодер/ASE/GIF — P6.
11. **`pixora-core` остаётся dependency-free:** анимация и preview-кэш реализованы без внешних крейтов и `unsafe`; FNV-1a и структуры кэша — собственные.

---

## 4. Рассмотренные альтернативы

- **Отдельная геометрия/ink-логика для интерактивных инструментов** — отклонено: дублирование примитивов ломает parity и усложняет историю/Undo; выбран единый `derive_primitive` → mutation-операции.
- **Eraser как bounding-rect `erase_area`** — отклонено: не соответствует свободному штриху кистью; введён `erase_stroke` с общими правилами `erase_area`.
- **Повторная штамповка `up`/дублей координат** — отклонено: повторное применение opacity/erase к тем же пикселям ломает parity; введена дедупликация последовательных позиций.
- **Хранить onion-тайлы в `SceneTileCache`** — отклонено: onion зависит от соседних кадров и preview-опций, загрязнял бы scene-кэш и требовал других deps; выбран отдельный `PreviewTileCache` с deps по всем кадрам и TTL/LRU.
- **`render_token == scene_token` для всех опций** — отклонено: смена фона/reference/pass-through даёт другой рендер, клиентский кэш должен видеть разный токен; выбран композит с options hash (дефолтные опции сохраняют равенство).
- **Playback-сессия в документе/истории** — отклонено: playback не мутирует документ и эфемерен; runtime привязан к контексту и очищается вместе с ним.
- **`playback_play` всегда ошибка при `Paused`** — отклонено: без отдельного `resume` пауза становилась бы тупиковой; выбрано возобновление с тем же runtime, конфликт только при `Playing`.
- **`delta` как пиксельный wheel-delta** — отклонено из-за неоднозначности масштаба; выбран детерминированный двоичный exponent `2^delta`.
- **Немедленная реализация `GroupTileCache`/preview-листа** — отложено: P5 фокусируется на корректности/контрактах; оптимизации — по результатам B9 и в P6/P9.

---

## 5. Статус и связанные документы

- **Статус:** Accepted; решения реализованы и покрыты тестами P5 (см. [`P5_CORE_REPORT.md`](../P5_CORE_REPORT.md)).
- **Пересмотр:** при P6 — `open/save/export`, preview-оптимизации, возможный `GroupTileCache`; при P7 — синхронизация MCP-среза с новыми операциями API; при P8/P9 — UI-viewport для `apply_view_intent`, динамический `pressure_size`, оптимизации commit/рендера; изменения оформлять новым IADR со ссылкой `Supersedes`/`Amends`.
