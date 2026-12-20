# Отчёт этапа P2 — History/Transactions · Rendering core

- **Дата:** 19.12.2026
- **Статус:** завершён (задачи P2-01…P2-09 закрыты, DoD P2 выполнен)
- **Основание:** [`P2_PLAN.md`](P2_PLAN.md), `Documentation/Architecture/02_CORE_ARCHITECTURE.md`, `05_RENDERING_ENGINE.md`, `09_HISTORY_ENGINE.md`, `21_DEVELOPMENT_ROADMAP.md` (§P2), ADR-0003, ADR-0005, ADR-0006, ADR-0007, ADR-0014
- **Предусловие:** P1 завершён ([`P1_CORE_REPORT.md`](P1_CORE_REPORT.md), [`IADR-0002`](adr/IADR-0002-p1-core-model-decisions.md))
- **Решения и отклонения:** [`adr/IADR-0003-p2-history-and-render-decisions.md`](adr/IADR-0003-p2-history-and-render-decisions.md)

---

## 1. Что сделано

Реализовано ядро P2 в `crates/pixora-core` (без внешних зависимостей, без `unsafe`, без зависимостей от `pixora-testkit`/`pixora-observability`):

- **Снимки документа (`core::document`):** `DocumentVersions` (монотонные `tree_version`, `frame_order_version`, `selection_version`, `layer_versions`, `cel_versions`, `palette_versions`), `DocumentSnapshot` (`Arc<Document>` + версии + детерминированный `state_hash`), `DocumentStore`, `compute_state_hash` (FNV-1a 64 по каноническому `ModelIr` JSON + сырым пикселям referenced-контентов; selection/revision исключены), `prune_unreferenced_contents`.
- **Изменения (`core::history::change`):** `Change` (пиксельная `PixelContentDelta` + 25 структурных команд: 9 по слоям, 4 по кадрам, 4 по cel’ам, 3 по тегам, 4 по палитрам, 1 selection), `ChangeSet` (атомарные `apply`/`revert`, `DirtySummary`, `ChangeSummary`, `affects_content`, `contains_pixel_changes`, `no_op`), `RemovedCel`, `CelPlacement`, `advance_versions`; `TileDeltaSet::between` в `core::pixel`.
- **Staging-overlay (`core::history::{mutator,transaction}`):** `DocumentMutator` (read-your-writes, лог команд, схлопывание повторных пиксельных правок cel’а в одну `PixelContentDelta(base→final)` + `SetCelContent`, слияние повторных property-команд, бюджеты staging, `finish() -> (Document, ChangeSet)`) и `TransactionScope` (`Open/Staging/Failed/Committed/RolledBack`, `rollback`, `mutator_mut`, read-your-writes `document()`).
- **История (`core::history::{tree,engine,checkpoint}`):** `HistoryTree`/`HistoryEntry`/`HistoryOrigin` (`ui|mcp|import|system|recovery` + principal/agent/task/transaction/correlation), `HistoryEngine` (`commit`, `rollback`, `undo`, `redo`, `redo_to`, `can_undo/can_redo`, `mark_saved`, `is_modified`, `create_checkpoint`, `stats`), ветвление и `preferredChild`, coalescing серий property-коммитов по ключу/origin/окну/длительности с границами save/checkpoint/ветвление, `SavedState`, `CheckpointStore`, `HistoryMemoryPolicy` (вытеснение неактивных веток и компактизация активного пути с checkpoint’ом `BeforeCompaction`, `savedState.lost`, `HistoryStats`).
- **Рендер (`core::render`):** `Surface` (RGBA8 straight), `RenderRequest`/`RenderBackground`/`OnionSkinOptions` (`OnionSkinType::Merge|RedBlueTint`, `OnionSkinPosition::Behind|InFront`, loop tag, scope layer, лимиты), `RenderPlan` (сортировка `(base_order + zIndex, zIndex, layerId)`, background-слой, clip-группы, pass-through-критерий), CPU `Compositor` (`render`, `render_parallel`), независимый попиксельный `ReferenceCompositor`, `RenderBackend`/`CpuRenderBackend`; форматы RGBA8/Indexed8/Gray8A, фон Transparent/Checker/Color, базовая onion skin.
- **Кэш (`core::render::{cache,service}`):** `SceneTileCache` (LRU по байтам, `CacheStats`, `get/put/invalidate_key/invalidate_frame/invalidate_document/invalidate_region/invalidate_dirty`), `SceneTileDeps`/`CelDependency`/`compute_scene_tile_deps` (fail-safe deps), `RenderService` (кэширующий рендер с поддержкой частичных регионов, прямой путь для onion).
- **Политика:** `TransactionPolicy::{max_staging_bytes, max_staging_commands}`, `HistoryPolicy::{retain_saved_path, max_branch_entries}`, `CachePolicy { scene_tile_bytes, preview_tile_bytes }` + `Policy.cache` (Default/for_tests/validate/to_json).
- **Тесты:** +27 проходящих тестов P2 (15 history/transaction/versions, 11 render/cache/property, 1 golden) и +1 ignored smoke-бенчмарк; 5 golden PNG-сценариев рендера; корневой `lib.rs` дополнен реэкспортами P2.
- **Документация:** этот отчёт, [`IADR-0003`](adr/IADR-0003-p2-history-and-render-decisions.md), обновлены [`README.md`](README.md) (индекс), [`P2_PLAN.md`](P2_PLAN.md) (статус), корневой [`README.md`](../../README.md).

Границы P2 соблюдены: Application API/`PixoraApp`/`TransactionManager` (lease/TTL/idempotency), `TaskJournal`, инструменты, preview-PNG, файловые форматы, MCP и UI **не реализовывались**.

---

## 2. Закрытие задач P2-01…P2-09

| Задача | Содержание | Результат |
|---|---|---|
| **P2-01** | `DocumentSnapshot`, `DocumentStore`, версии, `state_hash` | `core::document::{versions,snapshot,store}` + `prune_unreferenced_contents`; `DocumentVersions::for_document`, bump-методы, `advance_versions`; `state_hash` детерминирован, меняется от пикселей/структуры/палитр и не зависит от selection/revision; `DocumentStore` хранит/заменяет `Arc<DocumentSnapshot>`; тесты — `document_versions_state_hash_and_store`, `saved_state_tracks_modified_and_ignores_selection_only`, тесты кэша |
| **P2-02** | `Change`/`ChangeSet`, `DirtySummary` | `PixelContentDelta` (base/new `Arc<CelContent>` + `TileDeltaSet::between` + `dirty_region`), полный набор структурных команд (`Add/Remove/Move/Rename/SetLayer*`, `Add/Remove/Reorder/SetFrame*`, `Add/RemoveCel`, `SetCelContent`, `SetCelPlacement`, `Add/Remove/UpdateTag`, `Add/Remove/SetPalette`, `SetActivePalette`, `SetSelection`), самодостаточные `content`/`RemovedCel` для восстановления после prune; публичные `apply/revert` атомарны (работа над клоном), `*_in_place` — только для одноразовых клонов; несоответствие → `HISTORY_STATE_MISMATCH`; `ChangeSet::apply/revert` атомарны, `DirtySummary`/`ChangeSummary`/флаги; тесты — `every_structural_change_applies_reverts_and_reapplies` (round-trip каждой команды), `mismatched_change_returns_history_state_mismatch_atomically` (включая откат частичных мутаций `RemoveFrame` apply/revert) |
| **P2-03** | `DocumentMutator`, `TransactionScope` (overlay, read-your-writes, схлопывание) | `TransactionScope` (`base_snapshot/base_revision/state/document/mutator/mutator_mut/rollback`), `DocumentMutator` (все высокоуровневые мутации, `document()`, `dirty_summary()`, `finish()`); пиксельные сессии схлопываются в один `PixelContentDelta` + `SetCelContent`, property-команды сливаются `merge_change` с удалением no-op; бюджеты staging (`LIMIT_EXCEEDED`, `Failed`); ошибка валидации в commit переводит scope в `Failed`; тесты — `pixel_edit_commit_undo_redo_and_content_collapse`, `noop_commit_isolation_and_rollback`, `stale_and_expected_revision_conflicts`, `change_memory_sizes_are_positive_and_blocks_exceed_staging_budget`, бенчмарк `history_mutator_100_edits_collapsed_16x16` |
| **P2-04** | `HistoryTree`, `HistoryEngine`, Undo/Redo, coalescing, `savedState` | `HistoryTree` (`entries`, `current_entry_id`, `preferred_child`, `children_of`, `redo_target`, `validate`), `HistoryEntry` (`undo_<seq>`, `revision_after`, timestamps из `Clock`, origin, net-changes, dirty, flags, memory, coalesce_key, pinned_saved, summary); `HistoryEngine` (`new/from_document/with_clock`, `snapshot/store/history/checkpoints/policy/memory_policy/saved_state/is_modified/mark_saved/memory_bytes/begin_transaction/rollback/commit/undo/redo/redo_to/create_checkpoint/can_undo/can_redo/stats`); Undo/Redo — служебные переходы `revision+1` без новых записей; ветвление и `preferredChild`; coalescing только не-пиксельных серий по ключу/origin/окну/длительности без пересечения save/checkpoint/детей; `SavedState`/`is_modified` по `state_hash`; тесты — `branching_and_redo_to_explicit_child`, `coalescing_merges_property_commits_with_boundaries`, `saved_state_tracks_modified_and_ignores_selection_only`, `model_based_random_history_matches_reference_tree` (90 шагов случайных commit/undo/redo против эталонного дерева), `history_origin_and_zero_duration_validation` |
| **P2-05** | `CheckpointStore`, `HistoryMemoryPolicy`, компактизация и вытеснение | `CheckpointStore` (`create/get/iter/latest_for_entry/retain/clear`, `chk_<seq>`), причины `Periodic/Manual/BeforeCompaction/Save/Recovery`; `HistoryMemoryPolicy::from_policy`; вытеснение неактивных листьев (oldest-first, защита current/saved/pinned), компактизация корней активного пути с восстановлением состояния «после корня» и checkpoint’ом `BeforeCompaction`, `parent_id = None` у детей, `saved_state.lost` при срезе saved/initial, `retain_saved_path`; `HistoryStats`; тесты — `history_compaction_respects_entry_limit_creates_checkpoint_and_frees_memory` (лимит 3, 5 коммитов, checkpoint, lost, undo до основания → `NOTHING_TO_UNDO`, `live_tiles()==0`), `inactive_branch_eviction_limits_branch_entries` (лимит веток 1, вытеснение старейшего неактивного листа) |
| **P2-06** | CPU-композитор, `RenderPlan`, `Surface`, reference, `RenderBackend` | `Surface` (`new/empty/from_bytes/from_pixels/width/height/bytes/get_pixel/set_pixel/fill/crop`), `RenderRequest` + опции onion, `RenderPlan` (`PlanItem/PlanItemKind/PlanClipGroup/PlanGroup/PlanLayer`), `Compositor::render`/`render_parallel`, `ReferenceCompositor::render`, `RenderBackend`/`CpuRenderBackend`; форматы RGBA8/Indexed8/Gray8A, палитра по кадру (`INVALID_PALETTE`), ошибки `FRAME_NOT_FOUND/NOT_FOUND/UNSUPPORTED_COLOR_MODE/OUT_OF_BOUNDS`, фон и checker 8×8; тесты — `single_layer_mapping_background_checker_and_regions`, `indexed_grayscale_formats_and_render_errors`, `all_blend_modes_alpha_and_opacity_match_reference_formula` (19 режимов × alpha × cel-opacity × layer-opacity), `isolated_groups_nested_groups_and_pass_through_equivalence`, `clip_groups_mask_alpha_apply_base_opacity_once_and_handle_visibility`, `z_index_ordering_background_layer_reference_layers_and_linked_cels`, `onion_skin_merge_tint_positions_loop_tag_and_limits`, `parallel_render_matches_single_thread_for_onion_and_regions`, `property_random_documents_compositor_matches_reference_and_cache` (32 случайных документа: RGBA/Indexed/Grayscale, группы, clipping, zIndex, reference, фон, onion-совместимость, регионы) |
| **P2-07** | `SceneTileCache`, `RenderService`, регионная инвалидация | `SceneTileCache` (LRU по байтам, `get` с проверкой deps и удалением stale, `put`, `evict_lru`, `invalidate_key/frame/document/region/dirty`, `CacheStats`), `SceneTileDeps`/`CelDependency`/`compute_scene_tile_deps`, `RenderService` (`get_scene_tile` — полная canvas-клетка 64×64, `render` — сборка из кэшированных тайлов с кропом для частичного региона, `render_direct`, onion — напрямую без кэша); тесты — `cache_hits_lru_region_and_fail_safe_invalidation` (6 тайлов, попадания/промахи, fail-safe инвалидация без явного вызова только для затронутого тайла, undo/redo, явная инвалидация, LRU-бюджет 2 тайла из 4, освобождение тайлов `live_tiles()==0`), property-тест «кэш == свежий рендер» на 32 случайных документах |
| **P2-08** | Тесты, golden, бенчмарки P2 | 5 golden PNG в `crates/pixora-testkit/tests/goldens/`: `p2_blend_modes.png` (все 19 режимов × 3 alpha-строки), `p2_groups_clipping_zindex.png` (фон, clip-группа, вложенные группы, zIndex, reference), `p2_indexed_checker.png` (Indexed8 + checker), `p2_gray_background.png` (Gray8A + цветной фон), `p2_onion_tint.png` (RedBlueTint + checker, кадр 2); все сверяются `GoldenStore::compare` и проверяются против `ReferenceCompositor`; `p2_benchmarks.rs` — 6 ignored smoke-сценариев на `BenchHarness` (без порогов) |
| **P2-09** | Интеграция, покрытие, отчёт | `.\scripts\check.ps1` — **All checks passed**: fmt, clippy `-D warnings`, тесты, doc; `pixora-archtests` 5/5; `pixora-core` без внешних зависимостей; этот отчёт, IADR-0003, обновлены индексы и README |

---

## 3. Карта созданных/изменённых файлов P2

```
crates/pixora-core/src/lib.rs                         # подключение document/history/render, реэкспорты P2, doc-комментарий
crates/pixora-core/src/document/{mod.rs,versions.rs,snapshot.rs,store.rs}
crates/pixora-core/src/history/{mod.rs,change.rs,mutator.rs,transaction.rs,tree.rs,checkpoint.rs,engine.rs}
crates/pixora-core/src/render/{mod.rs,surface.rs,request.rs,plan.rs,compositor.rs,reference.rs,backend.rs,cache.rs,service.rs}
crates/pixora-core/src/pixel/draft.rs                 # TileDeltaSet::between
crates/pixora-core/src/policy/mod.rs                  # staging/branch/cache-политики
crates/pixora-core/tests/support/{mod.rs,p2.rs}       # FixedIds, FixedClock, построители документов/буферов
crates/pixora-core/tests/p2_history.rs                # 15 тестов P2 (история/транзакции/версии)
crates/pixora-core/tests/p2_render.rs                 # 11 тестов P2 (рендер/кэш/property)

crates/pixora-testkit/tests/p2_render_goldens.rs      # golden-сценарии рендера
crates/pixora-testkit/tests/goldens/p2_blend_modes.png
crates/pixora-testkit/tests/goldens/p2_groups_clipping_zindex.png
crates/pixora-testkit/tests/goldens/p2_indexed_checker.png
crates/pixora-testkit/tests/goldens/p2_gray_background.png
crates/pixora-testkit/tests/goldens/p2_onion_tint.png
crates/pixora-testkit/tests/p2_benchmarks.rs          # ручные P2-микробенчмарки (ignored)

Documentation/Implementation/P2_PLAN.md               # статус, опечатка
Documentation/Implementation/P2_CORE_REPORT.md        # этот отчёт
Documentation/Implementation/adr/IADR-0003-p2-history-and-render-decisions.md
Documentation/Implementation/README.md                # статус этапов, IADR
README.md                                             # статус, структура, P2
```

---

## 4. Реализованные контракты (кратко)

### 4.1. Документ, версии, снимок

- `DocumentVersions { tree_version, frame_order_version, selection_version, layer_versions: BTreeMap<LayerId,u64>, cel_versions: BTreeMap<CelKey,u64>, palette_versions: BTreeMap<FrameId,u64> }`; `for_document`, `layer_version`, `cel_version`, `palette_version(&FrameId)`, `bump_tree/bump_frame_order/bump_selection/bump_layer/bump_all_layers/bump_cel/bump_palette/bump_all_palettes/ensure_frames`; `advance_versions(&mut versions, &changes, &document_after)` — реверс тоже поднимает версии (монотонность).
- `DocumentSnapshot::{new, from_parts, from_shared, document, shared_document, versions, state_hash, revision}`, `PartialEq`/`Eq`; `state_hash` — 16 hex-символов FNV-1a 64 по `ModelIr::to_json_string()` + дескрипторам/сырым пикселям referenced-контентов.
- `DocumentStore::{from_snapshot, from_document, snapshot, document, revision, replace}`.
- `referenced_content_ids`, `prune_unreferenced_contents`; `compute_state_hash`.

### 4.2. История и транзакции

- `Change` (варианты перечислены в §2) + `Change::apply/revert` (атомарные), `memory_size`, `is_selection_only`; `ChangeSet::{empty, from_changes, apply, revert, memory_size, pixel_delta_count}`; `DirtySummary::{empty, is_empty, merge, mark_full_frame, region_bounds}`; `ChangeSummary { tool_ids, pixel_count, bounds, layers, frames }`; `PixelContentDelta::{new, base_content_id, new_content_id, format, width, height, memory_size}`; `RemovedCel`, `CelPlacement`.
- `DocumentMutator::{new, document, is_failed, mark_failed, command_count, staging_bytes, has_changes, dirty_summary, add_layer, remove_layer, move_layer, rename_layer, set_layer_flags, set_layer_opacity, set_layer_blend_mode, set_layer_clipping, set_layer_user_data, add_frame, remove_frame, reorder_frames, set_frame_duration, add_cel, remove_cel, set_cel_content, edit_cel_pixels, set_cel_placement, add_tag, remove_tag, update_tag, add_palette, remove_palette, set_palette, set_active_palette, set_selection, finish}`; `remove_layer` удаляет поддерево и cel’ы, `remove_frame` удаляет cel’ы и правит/удаляет теги, ссылавшиеся на кадр.
- `TransactionScope::{base_snapshot, base_revision, state, is_failed, document, mutator, mutator_mut, rollback}`, `TransactionState`.
- `HistoryEngine` (методы перечислены в §2), `CommitOptions { label, origin, coalesce_key, coalesce_window_ms, expected_revision }` (+ `new`, `with_coalesce_key`, `with_expected_revision`), `CommitOutcome { committed, no_change, revision, entry_id, dirty, memory_bytes }`, `UndoRedoDirection`, `UndoRedoOutcome { direction, entry_id, revision, dirty }`, `SavedState { entry_id, state_hash, lost }`, `HistoryStats { entries, branches, current_depth, memory_bytes, checkpoints, oldest_revision, truncated }`, `HistoryMemoryPolicy`.
- `HistoryTree::{new, entries, entry, current_entry_id, current_entry, len, is_empty, children_of, preferred_child, latest_child, redo_target, is_on_current_path, current_path, current_depth, inactive_branch_count, branch_leaf_count, validate}`; `HistoryOrigin` (`system/ui/mcp`, `with_principal/with_agent/with_task/with_transaction`, `coalesces_with`).
- `CheckpointStore::{new, create, len, is_empty, get, iter, latest_for_entry, retain, clear}`, `Checkpoint { id, entry_id, snapshot, state_hash, created_at_ms, reason }`.

### 4.3. Рендер и кэш

- `Surface`, `RenderRequest`, `RenderBackground`, `OnionSkinOptions`, `OnionSkinType`, `OnionSkinPosition`.
- `RenderPlan::build(&Document, &FrameId)` → `{ frame_id, background_layer: Option<PlanLayer>, items: Vec<PlanItem> }`; `PlanLayer { layer, cel, base_order }` + `effective_opacity()`, `z_index()`.
- `Compositor::{render, render_parallel}`, `ReferenceCompositor::render`, `RenderBackend::render_scene_region/readback`, `CpuRenderBackend`.
- `SceneTileCache::{new, max_bytes, bytes, len, is_empty, stats, clear, get, put, invalidate_key, invalidate_frame, invalidate_document, invalidate_region, invalidate_dirty}`, `SceneTileKey { document_id, frame_id, tile_key }`, `CachedSceneTile { surface, deps, weight }`, `SceneTileDeps`, `CelDependency`, `SceneTileOptions { background, include_reference_layers, allow_pass_through }`, `CacheStats`, `compute_scene_tile_deps`.
- `RenderService::{new, with_cache_bytes, policy, cache, cache_mut, cache_stats, invalidate_dirty, get_scene_tile, render, render_direct}`.

### 4.4. Политика

- `Policy.cache: CachePolicy { scene_tile_bytes, preview_tile_bytes }`; новые поля `TransactionPolicy`/`HistoryPolicy` (значения — см. IADR-0003 §2.8); `Policy::validate` проверяет `> 0`, `soft_bytes <= hard_bytes`, `coalesce_window_ms <= max_coalesce_duration_ms` и т.д.; `to_json` включает новые поля.

---

## 5. Отклонения и решения

Все уточнения/отклонения зафиксированы в [`IADR-0003`](adr/IADR-0003-p2-history-and-render-decisions.md); кратко:

1. **Пиксельные дельты:** `PixelContentDelta` хранит `Arc<CelContent>` base/new + `TileDeltaSet`-дескриптор + `dirty_region`; undo/redo переключает `Cel.content_id` и при необходимости возвращает контент в `Document.contents`, а не «переигрывает» тайлы в `TileArena`. `TileDeltaSet::between` добавлен для дескриптора различий; `prune_unreferenced_contents` + `Arc`-ссылки в командах гарантируют восстановление после prune.
2. **Атомарность `Change::apply/revert`:** публичные методы работают над клоном; внутренние `*_in_place` используются только на одноразовых клонах (`ChangeSet`, mutator, engine) — так обеспечена атомарность без O(n²)-клонирования.
3. **Граница транзакций:** в ядре только `TransactionScope` + `DocumentMutator` + бюджеты staging; lease/TTL/idempotency/`TransactionManager` и `TaskJournal` отнесены к P3/P6.
4. **Coalescing:** только для не-пиксельных серий с совпадением ключа и origin (`kind` + `principal_id`), в пределах окна и `max_coalesce_duration_ms`, без пересечения save/checkpoint/ветвления; ревизия растёт на каждом коммите.
5. **Компактизация:** срезаются корни активного пути с checkpoint’ом `BeforeCompaction`, восстановленным из текущего snapshot; `saved_state.lost` — при срезе сохранённого/начального состояния; checkpoint’ы in-memory (персистенция — P6).
6. **Контракт `RenderRequest`:** без `RenderOptions`/`include_hidden_layers`/`output`; скрытые слои всегда пропускаются, reference — по флагу, выход всегда `Surface` RGBA8; порядок `(base_order + zIndex, zIndex, id)`, clip-группа из следующих подряд clipping-sibling’ов, изолированные группы и эквивалентный pass-through; единые коды ошибок рендера.
7. **Кэш:** `RenderService` — фасад над `SceneTileCache` (отдельные `CompositorCache`/`CacheEvent` не вводились); `invalidate_dirty` принимает `DirtySummary`; deps консервативно включают версии всех слоёв и пересекающих тайл cel’ов; кэш хранит `Surface`, не `TileRef`; onion идёт напрямую и кэш не трогает.
8. **Политика:** `CachePolicy.preview_tile_bytes` добавлен и валидируется, но в P2 не используется (preview-кэш — P3/P5).
9. **Golden-файлы P2** размещены в `crates/pixora-testkit/tests/goldens/` (рядом с `GoldenStore`/PNG-кодеком testkit), а не в `crates/pixora-core/tests/goldens/`: ядро не зависит от testkit и не содержит PNG-кодека. Набор golden — 5 сценариев (blend-режимы, группы/clipping/zIndex, Indexed+checker, Gray+фон, onion tint); полный перебор комбинаций покрыт unit/property-тестами, а не отдельными PNG на каждую комбинацию.
10. **Схлопывание:** в интеграционном тесте проверяется схлопывание 2 правок в один `PixelContentDelta`+`SetCelContent`, в бенчмарке — 100 правок одного cel’а; литеральный сценарий «200 правок» из чернового плана не выделялся отдельным тестом (механизм тот же).

---

## 6. Результаты проверок

Полный локальный прогон `.\scripts\check.ps1` (Windows PowerShell, stable Rust) — **All checks passed**:

| Проверка | Результат |
|---|---|
| `cargo fmt --all -- --check` | зелёная |
| `cargo clippy --workspace --all-targets -- -D warnings` | зелёная (0 предупреждений) |
| `cargo test --workspace --all-targets --locked` | **239 passed, 0 failed, 3 ignored** |
| `cargo doc --workspace --no-deps --locked` | зелёная, без предупреждений |
| `pixora-archtests` | 5/5 (зависимости, слои, циклы, отсутствие сети/адаптеров в core) |

Детализация тестов:

- `pixora-core` unit: **138** (без изменений с P1);
- `pixora-core` integration: `p1_model_validation` — **11**, `p1_model_ir` — **8** (+1 ignored генератор golden JSON), `p2_history` — **15**, `p2_render` — **11**;
- `pixora-observability`: **11**;
- `pixora-testkit`: unit **38**, `golden_fixture` **1**, `p2_render_goldens` **1** (5/5 `Matched`), `p1_benchmarks` — 0 (+1 ignored), `p2_benchmarks` — 0 (+1 ignored);
- `pixora-archtests`: **5**.

`pixora-core` по-прежнему без внешних зависимостей (`[dependencies]` пуст), `#![forbid(unsafe_code)]`; новых внешних крейтов и изменений состава `Cargo.lock` нет.

### 6.1. Наблюдения по микробенчмаркам P2-08 (не обещания производительности)

Запуск: `cargo test -p pixora-testkit --test p2_benchmarks -- --ignored --nocapture` (debug-профиль тестов, Windows, 19.12.2026; числа зависят от машины и не являются CI-порогами; baseline-файлы не коммитились):

| Бенчмарк | Итераций | median, нс | p95, нс | Комментарий |
|---|---:|---:|---:|---|
| `history_commit_pixel_8x8` | 40 | 331 600 | 429 500 | `begin_transaction` + 1 `edit_cel_pixels` + `commit` (8×8, растёт история без компактизации) |
| `history_undo_redo_pixel_8x8` | 40 | 213 200 | 351 500 | пара `undo()` + `redo()` одного пиксельного коммита |
| `history_mutator_100_edits_collapsed_16x16` | 10 | 5 241 300 | 5 652 200 | 100 последовательных `edit_cel_pixels` одного cel’а + `finish()` → 1 пиксельная дельта + `SetCelContent` |
| `render_64x64_four_layers` | 10 | 6 179 300 | 6 534 400 | прямой CPU-рендер 64×64: 4 полноразмерных слоя (Normal/Multiply/Screen/Overlay) |
| `render_cache_hit_128x128_4tiles` | 20 | 1 998 000 | 2 315 700 | повторный `RenderService::render` 128×128 (4 тайла) из кэша (deps + сборка выхода) |
| `render_cache_miss_128x128_4tiles` | 20 | 7 959 600 | 8 527 300 | тот же рендер с очищенным кэшем (рендер 4 тайлов 64×64) |

Наблюдения: на 128×128 single-layer сцене попадание в кэш в debug-профиле примерно в 4 раза дешевле промаха (≈2.0 мс против ≈8.0 мс), но всё ещё включает пересчёт deps и копирование выхода; на сложной 4-слойной сцене 64×64 доминирует попиксельный CPU-композитинг. В истории `undo+redo` (~0.21 мс) дешевле полного `commit` (~0.33 мс), а 100 правок одного cel’а (~5.2 мс) линейны по числу клонов рабочего документа/черновика при схлопывании в одну дельту. Кандидаты на оптимизацию (P5/производительность): кэш `RenderPlan`/deps, ограничение обхода cel’ов bounds’ами тайла, инкрементальный `state_hash`, оптимизация staging-копий; повторить замеры в release-профиле и зафиксировать baseline.

---

## 7. Открытые вопросы и риски для следующих этапов

- **P3 (Application API · headless tools):** `TransactionManager` (lease/TTL/idempotency, `expected_revision`) строится поверх `HistoryEngine::begin_transaction/commit/rollback`; `PixoraApp`/`TaskManager`/`TaskJournal`/preview-PNG/Artifact Store/Subscription, `core/tools` (примитивы рисования, selection-операции, `apply_operations`) — ещё не реализованы. Preview-кэш должен задействовать `Policy::cache.preview_tile_bytes`; для PNG-превью потребуется encoder (в `pixora-core` его нет — либо отдельный модуль/крейт по ADR, либо эталонный кодек).
- **Производительность:** `RenderService` на промахе пересобирает `RenderPlan` и обходит все cel’ы на каждый тайл; `state_hash` пересчитывается по всему документу на commit/undo/redo; staging-клон документа на каждую операцию `DocumentMutator`. Всё корректно и детерминированно, но требует оптимизации после появления реальных сценариев и release-замеров (P5/P9).
- **Память истории:** `memory_size` консервативен и может переучитывать общие тайлы (`Arc<CelContent>` в base/new и в `RemovedCel`); при больших документах и длинных сессиях потребуется уточнение/учёт уникальных тайлов (P5/P9). Checkpoint’ы и записи истории держат `Arc<DocumentSnapshot>`/`Arc<CelContent>` — вытеснение освобождает их, но checkpoint’ы не удаляются автоматически (ручной `CheckpointStore::retain/clear`).
- **Recovery/форматы (P6):** история, checkpoint’ы и `TaskJournal` пока только in-memory; персистенция/журнал восстановления и `.pixora` — P6. `CheckpointReason::{Save, Recovery}` зарезервированы.
- **Рендер (P5/P6):** полный onion skin/UI-эффекты, preview scale, экспортные форматы (PNG/GIF/ASE) и валидация indexed-пикселей вне диапазона палитры при рендере (сейчас трактуется через `PixelValue::to_rgba`/active palette) — последующие этапы. GPU-бэкенд (если появится) должен сверяться с CPU-эталоном и golden PNG.
- **Selection и `state_hash`:** selection намеренно не входит в hash и не делает документ modified; при необходимости сериализовать selection в `.pixora`/истории это отдельное решение (P6).

---

## 8. Следующий шаг

Этап **P3 — Application API · headless tools** (по `21_DEVELOPMENT_ROADMAP.md`): `PixoraApp` (Command/Write, Query/Read, Preview, Subscription, TaskManager/`TaskJournal`, Workspace, `TransactionManager` с lease/TTL/idempotency/`expected_revision`, Policy/scopes, Artifact Store), `core/tools` (реестр и примитивы `draw_pixel`/`draw_line`/`draw_rectangle`/`draw_ellipse`/`draw_polygon`/`fill_area`/`erase_area`/`sample_color`/selection-операции/`get_pixel`/`apply_operations`) и headless-программный интерфейс для UI/MCP/CLI. Перед реализацией — составить `P3_PLAN.md` с задачами, инвариантами и критериями приёмки (аналогично P1/P2).
