# План этапа P2 — History/Transactions · Rendering core

- **Дата:** 19.12.2026
- **Статус:** завершён (задачи P2-01…P2-09 закрыты; отчёт — [`P2_CORE_REPORT.md`](P2_CORE_REPORT.md))
- **Основание:** [`../Architecture/21_DEVELOPMENT_ROADMAP.md`](../Architecture/21_DEVELOPMENT_ROADMAP.md) (§P2), `02_CORE_ARCHITECTURE.md`, `05_RENDERING_ENGINE.md`, `09_HISTORY_ENGINE.md`, ADR-0003, ADR-0005, ADR-0006, ADR-0007, ADR-0014
- **Предусловие:** P1 завершён (см. [`P1_CORE_REPORT.md`](P1_CORE_REPORT.md))
- **Итог:** фактические контракты и отклонения от черновых формулировок плана — в [`P2_CORE_REPORT.md`](P2_CORE_REPORT.md) §5 и [`IADR-0003`](adr/IADR-0003-p2-history-and-render-decisions.md).

---

## 1. Цель и границы этапа

**Цель:** реализовать обратимые изменения документа (Change/ChangeSet, staging-транзакции, дерево истории, Undo/Redo, checkpoints и политику памяти) и CPU-эталонный композитор с кэшем scene-тайлов и fail-safe инвалидацией.

**Входит в P2:**

- `core::document`: `DocumentSnapshot` (иммутабельный снимок + версии/штампы), `DocumentStore`, `DocumentVersions` (`treeVersion`, `layerVersion`, `frameOrderVersion`, `celVersion`, `paletteVersion`, `selectionVersion`), детерминированный `stateHash`, внутренние сервисы мутаций (слои/кадры/cel’ы/теги/палитры/selection).
- `core::history`: `Change` (`PixelContentDelta` + структурные команды), `ChangeSet`, `DirtySummary`, `DocumentMutator`, `TransactionScope` (overlay, read-your-writes, схлопывание повторных пиксельных изменений и свойств), `HistoryTree`, `HistoryEntry`, `HistoryEngine` (commit/rollback/undo/redo/ветвление/`preferredChild`), `CheckpointStore`, `HistoryMemoryPolicy` (бюджеты/вытеснение/компактизация), `SavedState`/`isModified`, coalescing по ключу/окну.
- `core::render`: `RenderRequest`/`RenderOptions`/`RenderPlan`, `Surface` (RGBA8 straight), CPU `Compositor` (порядок слоёв, `zIndex`, clip groups, изолированные группы, pass-through, opacity/blend/visibility, background/reference, RGBA8/Indexed8/Gray8A, фон/checker), reference-композитор (попиксельный), базовый onion skin (behind/in_front, merge/red_blue_tint), `RenderBackend`-порт + `CpuRenderBackend`, `SceneTileCache` (deps-токены, LRU по байтам, регионная инвалидация, hit/miss метрики), `CompositorCache`/`CacheEvent`-инвалидация.
- Тесты: golden-рендер (режимы blend, группы/clipping/zIndex, фон, форматы), property «тайловый композитор == reference» и «кэш == свежий рендер», model-based тесты истории (apply/revert, undo/redo, ветвление, coalescing, компактизация, память/refcount), smoke-бенчмарки P2.
- `Documentation/Implementation/P2_CORE_REPORT.md`, обновление индекса и README; отклонения — IADR (при необходимости).

**Не входит в P2:**

- Application API/`PixoraApp`, `TransactionManager` (lease/TTL/idempotency на уровне API), `TaskJournal`, MCP, UI — P3+;
- инструменты рисования/фигуры/выделение-операции — P3/P5 (в P2 только низкоуровневые мутации и `PixelDraft`-редактирование контента);
- полный onion skin/анимационные операции/playback — P5 (в P2 каркас и базовые проходы);
- файловые форматы, recovery journal на диске — P6;
- GPU-композитор — не в v1.0.

---

## 2. Задачи

### P2-01. `DocumentSnapshot`, `DocumentStore`, версии и `stateHash`

- `DocumentSnapshot` — иммутабельная обёртка `Arc<Document>` + `DocumentVersions` + `state_hash`; `DocumentStore` хранит текущий снимок и выдаёт `Arc<DocumentSnapshot>`.
- `DocumentVersions`: `tree_version`, `frame_order_version`, `selection_version`, `layer_versions: BTreeMap<LayerId,u64>`, `cel_versions: BTreeMap<CelKey,u64>`, `palette_versions: BTreeMap<FrameId,u64>`; монотонные bump-правила по типам `Change`.
- `state_hash`: детерминированный FNV-1a 64 по каноническому `ModelIr` + сырым пикселям referenced-контентов (selection исключён); используется для `SavedState`/`isModified` и checkpoint-проверок.
- Тесты: детерминизм, изменение hash при изменении пикселей/структуры и отсутствие изменения при selection-only.

### P2-02. `Change`/`ChangeSet`, `DirtySummary`

- `PixelContentDelta { base_content: Arc<CelContent>, new_content: Arc<CelContent>, tile_delta: TileDeltaSet, dirty_region: Region }` + `TileDeltaSet::between(base, new)`.
- Структурные команды с `apply`/`revert`: слои (`AddLayer`, `RemoveLayer` с поддеревом/cle’ами, `MoveLayer`, `RenameLayer`, `SetLayerFlags`, `SetLayerOpacity`, `SetLayerBlendMode`, `SetLayerClipping`, `SetLayerUserData`), кадры (`AddFrame`, `RemoveFrame`, `ReorderFrames`, `SetFrameDuration`), cel’ы (`AddCel` с контентом, `RemoveCel`, `SetCelContent`, `SetCelPlacement`), теги (`AddTag`, `RemoveTag`, `UpdateTag`), палитры (`AddPalette`, `RemovePalette`, `SetPalette`, `SetActivePalette`), `SetSelection`.
- `Change::apply/revert(&mut Document)` с проверкой ожидаемого состояния (`HISTORY_STATE_MISMATCH`); `Change::memory_size()`, `ChangeSet { changes, dirty, summary, affects_content, contains_pixel_changes, no_op }`, `ChangeSet::apply/revert`, `DirtySummary`.
- Тесты: каждая команда apply→revert→apply; несоответствие состояния → `HISTORY_STATE_MISMATCH`; `contains_pixel_changes`/`affects_content`.

### P2-03. `DocumentMutator`, `TransactionScope` (overlay, read-your-writes, схлопывание)

- `DocumentMutator` — staging-состояние над base snapshot: высокоуровневые сервисы (`add_layer`, `remove_layer`, `move_layer`, `rename_layer`, `set_layer_*`, `add_frame`, `remove_frame`, `reorder_frames`, `set_frame_duration`, `add_cel`, `remove_cel`, `edit_cel_pixels`, `set_cel_placement`, `set_cel_content`, `add_tag`/`update_tag`/`remove_tag`, `set_palette`/`add_palette`/`remove_palette`/`set_active_palette`, `set_selection`), каждая операция возвращает `Change`-лог и обновляет рабочую копию; read-your-writes через `read_view()`/`document()`.
- `TransactionScope`: `base_revision`, `base_snapshot`, `DocumentMutator`, `finish() -> ChangeSet`; повторные пиксельные правки одного cel’а схлопываются в один `PixelContentDelta(base→final)` + `SetCelContent`; повторные property-команды схлопываются; бюджет staging (`TransactionPolicy.max_staging_bytes`/`max_staging_commands`); ошибки переводят scope в `Failed` (запись запрещена), rollback освобождает overlay.
- Тесты: read-your-writes, mainline не меняется до commit, 200 правок одного cel’а → один `PixelContentDelta`/`SetCelContent` и один итоговый контент, ошибки/бюджеты, отсутствие утечек после rollback.

### P2-04. `HistoryTree`, `HistoryEntry`, `HistoryEngine`, Undo/Redo, coalescing, `savedState`

- `HistoryEntry { id: "undo_<n>", parent_id, revision_after, created_at, updated_at, label, origin, changes, dirty, affects_content, contains_pixel_changes, memory_bytes, coalesce_key, summary/flags }`; `HistoryOrigin` (`ui|mcp|import|system|recovery`, principal/agent/task/transaction/correlation), `HistoryTree` (`entries`, `current_entry_id`, `preferred_child`, `root_ids`, `children`).
- `HistoryEngine`: `new(snapshot, policy)`, `snapshot()`, `store()`, `begin_transaction(label/origin)` → `TransactionScope`, `commit(scope, expected_revision?) -> CommitOutcome { committed, revision, entry_id, no_change, dirty }` (валидация инвариантов + лимитов, `revision+1`, запись истории, очистка staging), `rollback(scope)`, `undo()`, `redo()`, `redo_to(entry_id)`, `can_undo/can_redo`, `stats()`, `history_entries()`.
- Undo/Redo — служебные коммиты (`revision+1`, без новой записи, `NOTHING_TO_UNDO`/`NOTHING_TO_REDO`, `HISTORY_STATE_MISMATCH` при рассинхроне); ветвление после Undo; `preferredChild`.
- Coalescing: `CommitOptions { label, origin, coalesce_key: Option<String>, coalesce_window_ms, expected_revision }`; объединение с текущей записью при совпадении ключа/origin/окна и отсутствии save/checkpoint-границы; revision растёт, новой записи нет.
- `SavedState { entry_id: Option<EntryId> (null=initial), state_hash, lost }`, `mark_saved()`, `is_modified` (selection-only не влияет, hash сравнивается); тесты.
- Тесты: model-based случайные последовательности валидных мутаций → эталонная модель состояний; undo/redo/ветвление/coalescing/savedState; ошибки и откат без полуприменённых изменений.

### P2-05. `CheckpointStore`, `HistoryMemoryPolicy`, компактизация и вытеснение

- `Checkpoint { id: "chk_<n>", entry_id, snapshot: Arc<DocumentSnapshot>, state_hash, created_at, reason }`; `CheckpointStore`.
- `HistoryMemoryPolicy` из `Policy::history` (`max_entries`, `soft_bytes`, `hard_bytes`, `checkpoint_every`, `retain_saved_path`, `max_branch_entries`).
- Вытеснение неактивных веток (от листьев, не затрагивая current/saved), компактизация основной линии с созданием checkpoint-основания (`beforeCompaction`), обнуление `parent_id` у детей cut, `savedState.lost` при вытеснении saved-узла, пересчёт `memory_bytes`, освобождение `Arc` контентов/тайлов; `HistoryStats`.
- Тесты: превышение `max_entries`/`soft_bytes`/`hard_bytes` → вытеснение/компактизация, Undo до основания → `NOTHING_TO_UNDO`, `isModified` корректен при `lost`, отсутствие утечек тайлов после удаления истории.

### P2-06. CPU-композитор, `RenderPlan`, `Surface`, reference, `RenderBackend`

- `Surface` (RGBA8 straight, `width/height/bytes`, `get_pixel`, `set_pixel`, `fill`, `crop/clip`, `to_png` не входит), `RenderRequest { document/snapshot? (engine вход: snapshot, frame_id, region, background, include_reference_layers, include_hidden_layers?, onion_skin?, output?) }`.
- `RenderPlan`: обход дерева слоёв, сортировка `(base_order + z_index, z_index, layer_id)`, clip groups (база + следующие clipping-слои; альфа маскируется альфой базы; группа накладывается с opacity/blend базы), изолированные группы, pass-through при `opacity=255/blend=normal` (результат идентичен), видимость/`opacity=0`/пустые cel’ы, `reference` по умолчанию исключены, background-слой первым.
- `Compositor` (тайловый/регионный, CPU-эталон): форматы RGBA8/Indexed8 (палитра по кадру, `transparentIndex`, alpha записи)/Gray8A→RGBA8; `composite_pixel` формулы; фон `Transparent | Checker | Color`; `RenderBackend` trait + `CpuRenderBackend`.
- Reference-композитор (попиксельный, независимая реализация без плана/кэша) для property-тестов.
- Базовый onion skin (`OnionSkinOptions`: enabled/type/position/prev/next/opacityBase/Step/loopTag/scopeLayerId/currentLayerOnly) — behind/in_front, merge/red_blue_tint, не в scene-кэш и не в экспорт по умолчанию.
- Тесты: golden-изображения (все 19 режимов × alpha/opacity × форматы × фон; группы/clip groups/zIndex/фон; linked cel’ы; связанные группы; onion), «полный кадр == сумма тайлов», pass-through == isolated, property «compositor == reference» на случайных документах.

### P2-07. `SceneTileCache`, `CompositorCache`, регионная инвалидация

- `SceneTileCache`: ключ `(DocumentId, FrameId, TileKey)`, значение `CachedTile { tile: Surface (64×64/краевой), deps: SceneTileDeps, weight }`; `SceneTileDeps` включает `tree_version`, `frame_order_version`/frame set, `palette_version(frame)`, версии всех слоёв/групп, влияющих на тайл (включая предков/базы clipping), `cel_version`+`content_id` пересекающих тайл cel’ов, флаги reference/background; проверка deps при чтении (fail-safe), LRU по байтам, hit/miss/invalidations/evictions метрики.
- `CompositorCache`/`RenderService` (удобный фасад): `render(snapshot, request) -> Surface` (собирает тайлы, кэширует только scene-режим scale=1 без onion/preview), `render_tile(snapshot, frame_id, tile_key) -> Arc<CachedTile>`, `invalidate(&CacheInvalidationEvent)`: pixel-изменения → тайлы кадра, пересекающие dirty region; свойства/структура/палитра/frame-операции → соответствующие кадры/полная инвалидация; счётчики.
- Тесты: попадания/промахи/вытеснение LRU; явная инвалидация по dirty; property «после случайных мутаций/Undo/Redo кэш == свежий рендер» (включая отсутствие явной инвалидации — deps должны поймать); «полный кадр == сумма тайлов»; многопоточный рендер тайлов даёт тот же результат.

### P2-08. Тесты, golden, бенчмарки P2

- Golden-изображения рендера сложить в `crates/pixora-core/tests/goldens/` (PNG через golden-хелперы или детерминированные RAW/PNG в testkit); golden-эталоны истории/JSON — при необходимости.
- Property/model-based тесты истории и рендера; smoke-бенчмарки P2 (`#[ignore]` в testkit): history commit/undo, render 64×64 тайлов, cache hit/miss; без CI-порогов, наблюдения в отчёт.

### P2-09. Интеграция, покрытие, отчёт P2

- `fmt`/`clippy`/`test`/`doc`/`check.ps1` зелёные; archtests зелёные; `core` без внешних зависимостей.
- `Documentation/Implementation/P2_CORE_REPORT.md`, обновление `Documentation/Implementation/README.md`, `P2_PLAN.md` (статус), корневого `README.md`; при отклонениях — IADR.

---

## 3. DoD P2

1. `DocumentSnapshot`/`DocumentStore` с версиями и `stateHash`; bump-правила покрыты тестами.
2. `Change`/`ChangeSet` покрывают пиксельные и структурные изменения; apply/revert детерминированы, ошибки не оставляют полуприменённых изменений.
3. `TransactionScope`/`DocumentMutator` обеспечивают staging/read-your-writes/схлопывание и бюджет; mainline не меняется до commit.
4. `HistoryEngine`: commit/rollback/undo/redo/ветвление/preferredChild/coalescing/savedState/isModified; модель-ориентированные тесты проходят.
5. `CheckpointStore`/`HistoryMemoryPolicy`: вытеснение/компактизация, `HistoryStats`, отсутствие утечек тайлов/контентов.
6. CPU-композитор + reference: все 19 blend-режимов, группы/clipping/zIndex/фон/форматы/палитры, onion; golden и property-тесты; `полный кадр == сумма тайлов`; pass-through == isolated.
7. `SceneTileCache`: deps/fail-safe, LRU, регионная инвалидация, property «кэш == свежий рендер».
8. Все проверки зелёные; отчёт P2 заполнен; README/индекс обновлены.

---

## 4. Риски и меры

| Риск | Влияние | Мера |
|---|---|---|
| Сложность clipping/групп/pass-through | Неверный рендер | Отдельный `RenderPlan`, reference-композитор, golden + property |
| Ошибки deps/инвалидации кэша | Устаревшее изображение | Fail-safe deps-токены + property-тесты без явной инвалидации |
| Утечки refcount в истории/кэше | Рост памяти | RAII (`Arc`), проверки `TileArena::live_tiles/bytes`, тесты после вытеснения |
| Схлопывание/ветвление истории | Неверный Undo/Redo | Model-based тесты против эталонной модели состояния, тесты веток/компактизации |
| Разрастание P2 | Сроки | Строго по списку; инструменты/API/MCP/форматы не реализуются |
