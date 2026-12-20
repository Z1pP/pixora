# IADR-0003. Решения этапа P2: история/транзакции и CPU-рендер/кэш

- **Статус:** Accepted (19.12.2026)
- **Область:** `pixora-core::document`, `pixora-core::history`, `pixora-core::render`, `pixora-core::policy`
- **Связанные документы:** [`P2_PLAN.md`](../P2_PLAN.md), [`P2_CORE_REPORT.md`](../P2_CORE_REPORT.md), `Documentation/Architecture/02_CORE_ARCHITECTURE.md`, `05_RENDERING_ENGINE.md`, `09_HISTORY_ENGINE.md`, ADR-0003, ADR-0005, ADR-0006, ADR-0007, ADR-0014
- **Связанные IADR:** IADR-0001 (стек/нулевые зависимости), IADR-0002 (решения P1)

---

## 1. Контекст

Архитектурные документы и черновой `P2_PLAN.md` допускали несколько форм реализации истории и рендера:

- архитектура описывает `PixelDeltaChange` на уровне тайлов и одновременно иммутабельные `CelContent` (CoW); не было определено, что именно хранит `PixelContentDelta` и как Undo/Redo восстанавливает контент после `prune_unreferenced_contents`;
- в P2 не входили `TransactionManager` (lease/TTL/idempotency), `TaskJournal` и дисковый recovery, но нужно было определить, что относится к ядру (`TransactionScope`/`DocumentMutator`), а что — к Application API;
- правила coalescing, `savedState`, компактизации и учёта памяти допускали разные трактовки границ (save, checkpoint, окно, длительность серии, ветвление);
- для рендера нужно было однозначно зафиксировать сортировку с `zIndex`, семантику clip-групп и pass-through, форматы/палитры по кадру, onion skin, а также состав deps кэша и роль явной инвалидации;
- черновой план использовал имена `CompositorCache`, `CacheEvent`, `RenderOptions`, `include_hidden_layers`, `output`, `read_view()`, которые в итоговом контракте не понадобились.

Ниже зафиксированы решения, принятые при реализации P2, чтобы P3+ (Application API, инструменты, preview, форматы) и будущий GPU-бэкенд имели однозначный контракт.

---

## 2. Принятые решения

### 2.1. `Change`/`ChangeSet` и пиксельные дельты

- **`PixelContentDelta`** хранит `base_content: Arc<CelContent>`, `new_content: Arc<CelContent>`, `tile_delta: TileDeltaSet` (строится `TileDeltaSet::between(base.buffer(), new.buffer())`) и `dirty_region: Region` (в локальных координатах контента, нормализованный `Region`). `TileDeltaSet` остаётся дескриптором различий тайлов (для диагностики/будущей сериализации/дельт); применение и откат **не мутируют `TileArena`**, а переключают `Cel.content_id` и при необходимости вставляют нужный `Arc<CelContent>` в `Document.contents` (команда `SetCelContent` идёт в паре с `PixelContentDelta`). Тайлы разделяются между версиями контента через CoW (`Arc`/`TileRef`).
- **Самодостаточность после prune.** `prune_unreferenced_contents(&mut Document)` удаляет контенты, на которые не ссылается ни один cel (вызывается после commit/undo/redo и в `DocumentMutator::finish`). Чтобы revert/redo не терял старые пиксели, команды хранят `Arc<CelContent>`:
  - `RemoveCel { index, cel, content: Option<Arc<CelContent>> }`;
  - `RemoveLayer { removed_layers, removed_cels: Vec<RemovedCel> }` и `RemoveFrame { index, frame, removed_cels: Vec<RemovedCel> }`, где `RemovedCel { index, cel, content }`;
  - `SetCelContent { layer_id, frame_id, old_content_id, new_content_id, content: Option<Arc<CelContent>> (новый), old_content: Option<Arc<CelContent>> (старый) }`;
  - `AddCel { index, cel, content: Option<Arc<CelContent>> }`.
  При revert/apply недостающий контент возвращается в `Document.contents`; `PixelContentDelta::apply/revert` также гарантирует наличие нового/базового контента в store.
- **Атомарность.** Публичные `Change::apply/revert(&mut Document)` работают над клоном документа и фиксируют результат только при успехе (при ошибке документ не меняется). Внутренние `pub(crate) apply_in_place/revert_in_place` используются только на одноразовых клонах (`ChangeSet`, `DocumentMutator`, `HistoryEngine`), чтобы не клонировать документ на каждую команду. Несоответствие ожидаемому состоянию → `HISTORY_STATE_MISMATCH` (с `details.field`, где применимо).
- **`ChangeSet`** — упорядоченный список команд + `dirty: DirtySummary`, `summary: ChangeSummary`, `affects_content` (`false` только для selection-only), `contains_pixel_changes`, `no_op`. `ChangeSet::apply/revert` атомарны (клон + `*_in_place`). `advance_versions` монотонно поднимает версии по типам команд: пиксельные правки поднимают версию cel’а через парный `SetCelContent`; `AddLayer`/`RemoveLayer` — `tree_version` и версии затронутых слоёв/cel’ов; `MoveLayer` — `tree_version` и версия слоя; frame-команды — `frame_order_version` (+ cel’ы при удалении кадра); палитровые — все `palette_versions`; `SetSelection` — `selection_version`; `ensure_frames` добавляет слоты для новых сущностей.
- **`DocumentSnapshot::state_hash`** — FNV-1a 64 (hex-строка из 16 символов) по каноническому JSON `ModelIr` (все персистентные коллекции/настройки/метаданные) и сырым пикселям referenced-контентов в каноническом порядке `contentId`. `Selection` и `revision` в хеш не входят, поэтому selection-only изменения не помечают документ изменённым.

### 2.2. `TransactionScope`/`DocumentMutator`: staging, схлопывание, бюджеты

- **Граница ответственности.** В ядре P2 — одиночный staging-overlay (`TransactionScope` + `DocumentMutator`): lease, TTL, idempotency, `TransactionManager`, `TaskJournal` и восстановление после сбоя относятся к Application API (P3) и форматам/recovery (P6).
- **Состояния `TransactionScope`:** `Open → Staging → Committed | RolledBack`, ошибка любой staging-операции переводит overlay в `Failed` (мутации и commit запрещены до `rollback`). `base_snapshot`/`base_revision` фиксируются при `begin_transaction`; чтение через `document()` даёт read-your-writes, mainline (`HistoryEngine::snapshot()`) не меняется до commit.
- **Лог и схлопывание.** `DocumentMutator` хранит `working: Document`, лог `LogEntry::Change(Change)` / `LogEntry::PixelSession(CelKey)` (плейсхолдер), dirty/summary и бюджеты. Повторные `edit_cel_pixels` одного cel’а схлопываются в одну сессию: в `finish()` она превращается в один `PixelContentDelta(base → final)` + один `SetCelContent` в позиции плейсхолдера. Явный `set_cel_content` сбрасывает активную пиксельную сессию этого cel’а (возвращая рабочий cel к базовому контенту и удаляя плейсхолдер), а `RemoveCel`/`RemoveLayer`/`RemoveFrame` сохраняют актуальный контент удаляемых cel’ов в команде (`content`/`RemovedCel`), поэтому порядок «пиксельные правки → удаление» остаётся консистентным при apply/revert. Повторные property-команды (`RenameLayer`, `SetLayer*`, `SetFrameDuration`, `SetCelPlacement`, `UpdateTag`, `SetPalette`, `SetActivePalette`, `SetSelection`) сливаются `merge_change`; если итоговое значение вернулось к исходному, команда удаляется как no-op. Структурные команды (`Add*/Remove*/Move/Reorder`) не сливаются.
- **Бюджеты staging.** `TransactionPolicy.max_staging_bytes` (production 64 MiB, tests 1 MiB) и `max_staging_commands` (5000 / 256) проверяются до применения операции; превышение → `LIMIT_EXCEEDED` с `details.limit/actual/kind`, overlay становится `Failed`, `working` не меняется. `edit_cel_pixels` использует `PixelDraft` и `IdGenerator`; no-op правка возвращает `false` и не тратит бюджет.
- **`HistoryEngine::commit(scope, options)`:**
  1. Проверяет `options.expected_revision` (несовпадение → `REVISION_CONFLICT`, retryable; scope не расходуется) и `scope.base_revision` (устаревшая база → `REVISION_CONFLICT`, scope помечается `Failed`).
  2. Валидирует staged-документ (`Document::validate(&policy)`) до изъятия overlay; ошибка → scope `Failed`, mainline не меняется.
  3. `mutator.finish()` → `(working, ChangeSet)`; `no_op` → `CommitOutcome { committed: true, no_change: true, revision: current, entry_id: None, dirty: empty, memory_bytes: 0 }` без роста ревизии/истории.
  4. Применяет `ChangeSet` к клону текущего committed-документа, делает prune, сверяет с `working`, поднимает `revision` на 1, применяет `advance_versions`, пересчитывает `state_hash`, собирает новый `DocumentSnapshot` и только затем заменяет snapshot в `DocumentStore` и фиксирует запись/coalescing.
  Любая ошибка до замены store оставляет mainline/ревизию/историю неизменными.

### 2.3. История: записи, Undo/Redo, coalescing, saved state

- **`HistoryEntry`:** `id = undo_<seq>` (шестизначный суффикс из `HistoryEntryId::from_generated_suffix`), `parent_id`, `document_id`, `revision_after`, `created_at_ms`/`updated_at_ms` (из `Clock`), `label`, `origin: HistoryOrigin` (`kind`: `ui|mcp|import|system|recovery`, `principal_id`, `agent`, `task_id`, `transaction_id`, `correlation_id`), `changes` (net-изменения относительно родителя), `dirty`, `affects_content`, `contains_pixel_changes`, `memory_bytes`, `coalesce_key`, `pinned_saved`, `summary`.
- **Undo/Redo** — служебные переходы без новых записей: ревизия увеличивается на 1, `state_hash` и версии пересчитываются, snapshot заменяется. Undo применяет revert текущей записи в обратном порядке; Redo применяет `apply` записи-ребёнка. `redo()` выбирает `preferredChild`, иначе самого позднего ребёнка (по `created_at_ms`, `revision_after`, `id`); `redo_to(entry_id)` принимает только прямого ребёнка текущего состояния. Нет цели → `NOTHING_TO_UNDO`/`NOTHING_TO_REDO`. Ветвление — обычный commit после Undo: создаётся новый ребёнок текущего узла; `preferredChild` указывает на последнюю созданную/выбранную запись.
- **Coalescing** применяется только к не-пиксельным ChangeSet’ам и только если одновременно выполнены условия: задан `options.coalesce_key`; ключ совпадает с текущей записью; `origin.coalesces_with` (совпадение `kind` и `principal_id`); текущая запись не pinned-saved, не равна `saved_state.entry_id`, не имеет checkpoint’а и не имеет детей; прошло не больше `coalesce_window_ms` (переопределяется в `CommitOptions`) с `updated_at_ms` и не больше `max_coalesce_duration_ms` с `created_at_ms`; в записи нет `PixelContentDelta`. При слиянии изменения объединяются тем же `merge_change`, обновляются `revision_after`, `updated_at_ms`, `memory_bytes`, флаги, dirty/summary; ревизия документа растёт на 1, новой записи нет.
- **`SavedState { entry_id: Option<HistoryEntryId>, state_hash: Option<String>, lost: bool }`:** изначально `{ None, hash(initial), false }`. `mark_saved()` снимает прежний pin, запоминает текущий `entry_id` и `state_hash`, ставит `pinned_saved = true`. `is_modified()` сравнивает `state_hash` текущего snapshot с сохранённым; selection-only коммиты хеш не меняют. `lost` выставляется, когда сохранённый узел (или начальное состояние при `entry_id = None`) срезается компактизацией/вытеснением.

### 2.4. Checkpoint’ы, память и компактизация

- **`CheckpointStore`** — in-memory хранилище `Checkpoint { id: chk_<seq>, entry_id, snapshot: Arc<DocumentSnapshot>, state_hash, created_at_ms, reason }`; причины: `Periodic` (каждые `checkpoint_every` новых записей, если `entries.len() % N == 0`), `Manual` (`create_checkpoint()`), `BeforeCompaction`, `Save`/`Recovery` (зарезервированы). Дисковая персистенция checkpoint’ов — вне P2 (P6).
- **`HistoryMemoryPolicy::from_policy`** берёт `max_entries`, `soft_bytes`, `hard_bytes`, `checkpoint_every`, `retain_saved_path`, `max_branch_entries`, `coalesce_window_ms`, `max_coalesce_duration_ms` из `Policy::history`.
- **Порядок enforcement после commit** (если `entries > max_entries`, `total_bytes > soft_bytes/hard_bytes` или число записей вне текущего пути `> max_branch_entries`):
  1. **Вытеснение неактивных веток:** удаляются листья вне текущего пути, от самых старых (`revision_after`, `created_at_ms`, `id`), пока не уложимся в бюджет. Защищены: текущий путь, сохранённый узел (при `retain_saved_path`), `pinned_saved`.
  2. **Компактизация активного пути:** пока превышен бюджет и в пути > 1 записи, срезается корень пути (`remove_root_cut`): его дети становятся корнями (`parent_id = None`), предпочтительный ребёнок корректируется. Перед срезом состояние «после корня» восстанавливается из текущего snapshot обратным применением изменений всех последующих записей пути и сохраняется как checkpoint `BeforeCompaction` (со своим `state_hash`/версиями). Если срезанный корень — сохранённый узел или `saved_state.entry_id == None` (начальное состояние), выставляется `saved_state.lost = true`. При `retain_saved_path = true` компактизация останавливается, если корень пути является сохранённой записью.
- **`HistoryStats`:** `entries`, `branches` (листья), `current_depth`, `memory_bytes`, `checkpoints`, `oldest_revision`, `truncated`. `memory_bytes` записи — консервативная оценка (`Change::memory_size`, включая хранимые `Arc<CelContent>` контенты и payload дельт) + 128; возможен переучёт общих тайлов, но budget-консервативен.

### 2.5. Рендер: `RenderRequest`, `RenderPlan`, группы, clipping, форматы

- **`RenderRequest`** (итоговый контракт): `{ frame_id, region: Option<Rect>, background: RenderBackground, include_reference_layers: bool, allow_pass_through: bool, onion_skin: Option<OnionSkinOptions> }`. Отдельных `RenderOptions`, `include_hidden_layers`, `output` нет: скрытые слои всегда пропускаются, reference-слои исключаются по умолчанию, результат — `Surface` RGBA8 straight. `RenderBackground::{Transparent, Checker, Color(Rgba8)}`. `RenderRequest` имеет билдеры (`scene`, `with_region`, `with_background`, `with_reference_layers`, `with_allow_pass_through`, `with_onion_skin`) и `validate_onion(max_ghosts)`.
- **`RenderPlan`:** внутри каждого родителя (root или группа) дети сортируются по ключу `(base_order + zIndex, zIndex, tie_id)`, где `base_order` — ранг sibling’а по `(order, id)`, `tie_id` — `layerId`; у групп `zIndex = 0` (своего cel’а нет). Background-слой (`flags.background`, только на root) выносится в `background_layer` и рисуется первым, без участия в clip-группах.
- **Clip-группа:** не-clipping слой-база + все последующие clipping-слои того же родителя (в порядке sibling’ов). «Сырой» clipping без базы (например, в невалидном документе) рендерится как обычный слой и базой не становится. Формула: база рисуется «сырой» (Normal, opacity 255) в прозрачный буфер; `mask = alpha(base_raw)`; каждый видимый clip-слой с ненулевой effective opacity `mul8(cel.opacity, layer.opacity)` даёт `masked_src` с alpha `mul8(src.a, effective_opacity)` и композитится в буфер через `composite_pixel(clip.blend, buf, masked_src, mask)` (маска применяется к каждому clip-слою отдельно); итоговый буфер накладывается на родителя один раз с blend-режимом базы и `mul8(base.cel.opacity, base.layer.opacity)`. Невидимая/пустая/нулевой прозрачности база скрывает всю группу; невидимые/пустые/нулевые clip-слои пропускаются.
- **Группы:** по умолчанию изолированы (дети рендерятся в прозрачный буфер, затем буфер накладывается с opacity/blend группы). Pass-through допустим, если `opacity = 255`, `blend = Normal` и все дочерние элементы — Normal-слои без clipping (либо pass-through-группы), без clip-групп; `allow_pass_through` лишь разрешает эквивалентный «плоский» путь для таких групп — результат совпадает с изолированным (проверено тестами). Вложенные группы рендерятся каждая в свой буфер (кроме допустимого pass-through).
- **Видимость/пустые:** невидимые слои, `opacity = 0`, отсутствующие cel’ы и reference-слои (без флага) пропускаются; группы с `visible = false` или `opacity = 0` не рендерятся.
- **Форматы:** RGBA8 — напрямую; Indexed8 — через `sprite.active_palette(frame_id)` (палитра активного кадра), отсутствие палитры → `INVALID_PALETTE`; Grayscale (Gray8A) → `(V,V,V,A)`; используется `PixelValue::to_rgba(Option<&Palette>)` (правила P1: transparent_index приоритетнее цвета записи, alpha записи сохраняется). Ошибки: неизвестный кадр → `FRAME_NOT_FOUND`; отсутствующий контент → `NOT_FOUND`; несоответствие формата контента цветовому режиму → `UNSUPPORTED_COLOR_MODE`; пустой регион или регион вне холста → `OUT_OF_BOUNDS`; регион клиппируется к холсту (частичное пересечение допустимо).
- **`Surface`** — row-major RGBA8 straight: `new/empty/from_bytes/from_pixels`, `width/height/size/bytes/into_bytes`, `get_pixel/set_pixel/fill/crop`.
- **Композиторы:** `Compositor::render` — CPU-эталон без кэша, тайлами 64×64 с обходом `for_each_tile_in_region`; `Compositor::render_parallel(document, request, threads)` — `std::thread::scope`, результаты склеиваются в детерминированном canvas-порядке; `CpuRenderBackend` реализует `RenderBackend`. `ReferenceCompositor` — независимая попиксельная рекурсивная реализация (своя сборка элементов/сортировка, всегда изолированные группы, сэмплирование по координате), используется в property-тестах.
- **Фон:** `Transparent`; `Checker` — клетки 8×8 в абсолютных координатах холста, `#FFFFFF`/`#CCCCCC` (верхняя левая клетка `(0,0)` — белая), сохраняется и при рендере частичного региона/тайла; `Color` — сплошной цвет.

### 2.6. Onion skin

- Призраки кадров вычисляются по оси кадров. При `loop_tag = true` и наличии тега (явный `scope_tag_id`, иначе первый тег, покрывающий текущий кадр) соседи берутся циклически внутри диапазона тега; шаг `k`, кратный длине диапазона, пропускается (текущий кадр не дублируется). Вне тега соседи за границами списка кадров пропускаются. `opacity_k = clamp(opacity_base - opacity_step * (k - 1), 0, 255)`; призраки с нулевой непрозрачностью пропускаются.
- Порядок: предыдущие кадры от дальнего к ближнему (`k` по убыванию), затем следующие от дальнего к ближнему. `OnionSkinType::Merge` сохраняет цвета; `RedBlueTint` применяет `color::onion_tint(pixel, is_previous)` (previous → красный, next → синий). `Behind` — призраки рисуются после фона и до основного кадра; `InFront` — после основного кадра. Каждый призрак накладывается через `composite_pixel(BlendMode::Normal, dst, ghost_pixel, opacity_k)`; для tint-режима тинт применяется к цвету призрака до наложения.
- `current_layer_only` требует `scope_layer_id` (иначе `INVALID_ARGUMENT`); при заданном `scope_layer_id` (независимо от `current_layer_only`) рендерится только этот слой: Normal, с его effective opacity. Полный UI onion skin/анимационные операции — P5.
- `RenderService` проверяет `prev_frames + next_frames <= Policy.preview.max_onion_ghosts` (`LIMIT_EXCEEDED`); `Compositor::render` проверяет только синтаксис (`current_layer_only` без `scope_layer_id`). Onion-рендер всегда идёт напрямую и **не читает и не изменяет scene-кэш**.

### 2.7. `SceneTileCache`, deps и инвалидация

- **Ключ:** `SceneTileKey { document_id, frame_id, tile_key: TileKey { tx, ty } }`; значение — `Arc<CachedSceneTile { surface, deps, weight }>`, где `surface` — полный canvas-тайл (глобальная клетка 64×64, обрезанная по холсту), `weight = surface.bytes().len()`. `SceneTileCache` — LRU по байтам: `last_used` (монотонный tick) + tie-break по ключу; `put` вытесняет LRU при превышении `max_bytes`, слишком большой тайл не сохраняется (`skipped_oversize`). `CacheStats`: `hits`, `misses`, `inserts`, `evictions`, `stale_invalidations`, `explicit_invalidations`, `skipped_oversize`, `entries`, `bytes`.
- **`SceneTileDeps`** (fail-safe): `tree_version`, `frame_order_version`, `palette_version(frame)`, `background`, `include_reference_layers`, `allow_pass_through`, `layer_versions: Vec<(LayerId, u64)>` для **всех** слоёв/групп документа (sorted by id), `cels: Vec<CelDependency { key, version, content_id }>` для cel’ов целевого кадра, чьи границы контента пересекают тайл (при отсутствующем контенте зависимость сохраняется, чтобы рендер сообщил `NOT_FOUND`). Набор deps намеренно широкий (консервативный): любое изменение дерева/слоя/опций/палитры/пересекающего cel’а инвалидирует тайл. `get` сравнивает deps на равенство; несовпадение удаляет запись как stale и считается miss. `compute_scene_tile_deps` — публичный расчёт deps для тайла.
- **`RenderService`** — фасад (замена черновому имени `CompositorCache`): `new(policy)` (бюджет из `Policy::cache.scene_tile_bytes`), `with_cache_bytes`, `get_scene_tile(snapshot, frame_id, tile_key, options) -> Arc<CachedSceneTile>`, `render(snapshot, request) -> Surface`, `render_direct` (без кэша), `invalidate_dirty(document_id, &DirtySummary)`, `cache/cache_mut/cache_stats`. Для не-onion запроса `render` обходит глобальные тайлы, пересекающие регион, берёт/рендерит полные canvas-тайлы и копирует нужный под-прямоугольник в выходной `Surface` (частичные регионы поддерживаются). Кэш хранит `Surface` (без `TileRef`), поэтому не удерживает тайлы документа.
- **Явная инвалидация `invalidate_dirty`** (оптимизация поверх fail-safe deps; `CacheEvent` как отдельный тип не вводился):
  - пустой dirty → ничего;
  - `structure_changed` или `palette_changed`, либо изменение только свойств слоя без региона и без `frame_ids` → весь документ (все кадры);
  - непустой `region` + `frame_ids` → region-инвалидация (тайлы, чьи клетки пересекают dirty-регион) для каждого кадра;
  - иначе — инвалидация кадров из `frame_ids`/`full_frames`.
  `Selection`-only dirty не влияет на кэш.
- **Производительность/оптимизация:** на промахе `render_scene_tile` строит `RenderPlan` и обходит cel’ы заново для каждого тайла; на попадании всё равно пересчитываются deps и копируется выход. Это осознанный компромисс P2 (корректность/fail-safe важнее); оптимизации (кэш плана, ограничение обхода bounds’ами тайла, кэш deps) — задача P5/производительности.

### 2.8. Расширения `Policy`

Добавлены поля (с обновлением `Default`, `for_tests`, `validate`, `to_json`):

- `TransactionPolicy`: `max_staging_bytes` (production 64 MiB, tests 1 MiB), `max_staging_commands` (5000 / 256).
- `HistoryPolicy`: `retain_saved_path` (true), `max_branch_entries` (250 / 10).
- `CachePolicy { scene_tile_bytes, preview_tile_bytes }` (16 MiB / 4 MiB, tests 1 MiB / 256 KiB) и поле `Policy.cache`; `preview_tile_bytes` зарезервирован под preview-кэш (P3/P5) и в P2 не используется.

---

## 3. Последствия

- **Положительные:** атомарные изменения и commit; отсутствие утечек тайлов (проверено `TileArena::live_tiles/live_bytes` после commit/undo/redo/компактизации/кэша); предсказуемый Undo/Redo и ветвление; детерминированный CPU-эталон с независимым `ReferenceCompositor` и golden PNG; fail-safe кэш, устойчивый к пропущенной явной инвалидации; ядро остаётся без внешних зависимостей и `unsafe`.
- **Отрицательные / ограничения:**
  - история хранит `Arc<CelContent>` пары base/new для каждой пиксельной дельты и полный net-список команд записи; оценка памяти консервативна (возможен переучёт общих тайлов);
  - `state_hash` пересчитывается по всему документу (канонический JSON + сырые пиксели) на каждый commit/undo/redo — линейно по размеру документа; при необходимости инкрементальный хеш/кэш станет оптимизацией без изменения контракта;
  - `RenderService`/`Compositor` в debug-профиле пересобирают план и обходят все cel’ы на каждый тайл; оптимизации отложены;
  - `preview_tile_bytes` пока не задействован; `OnionSkinOptions` — базовый проход без UI-специфичных эффектов;
  - полный `RenderOptions`/масштабирование/форматы экспорта не входят в ядро P2.

---

## 4. Возможность пересмотра

- Переход к тайловому replay пиксельных дельт (вместо переключения `CelContent`) возможен без изменения модели истории: `TileDeltaSet` уже хранится в `PixelContentDelta`; потребуется API применения к `TileArena`/`PixelBuffer` и ревизия владения ссылками.
- Персистенция истории/checkpoint’ов и recovery-журнал — P6 (формат `.pixora`/восстановление); `CheckpointReason::{Save, Recovery}` зарезервированы.
- Группировка транзакций/lease/TTL/idempotency — P3 (`TransactionManager` поверх `TransactionScope`/`HistoryEngine::commit`).
- Сужение `SceneTileDeps` (только влияющие слои/cel’ы) и кэш `RenderPlan` — оптимизация P5 без ломки публичных типов (поля `SceneTileDeps` — данные).
- Preview-кэш и `preview_tile_bytes` подключаются в P3/P5; при появлении GPU-бэкенда эталоном остаётся `Compositor`/`Compositor::render` и golden PNG.
