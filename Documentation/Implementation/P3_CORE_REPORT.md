# Отчёт этапа P3 — Application API · headless tools

- **Дата:** 19.12.2026
- **Статус:** завершён (задачи P3-01…P3-10 закрыты, DoD P3 выполнен)
- **Основание:** [`P3_PLAN.md`](P3_PLAN.md), `Documentation/Architecture/12_APPLICATION_API.md`, `07_TOOL_ENGINE.md`, `21_DEVELOPMENT_ROADMAP.md` (§P3), ADR-0005, ADR-0009, ADR-0012, ADR-0015
- **Предусловие:** P2 завершён ([`P2_CORE_REPORT.md`](P2_CORE_REPORT.md), [`IADR-0003`](adr/IADR-0003-p2-history-and-render-decisions.md))
- **Решения и отклонения:** [`adr/IADR-0004-p3-application-api-decisions.md`](adr/IADR-0004-p3-application-api-decisions.md)

---

## 1. Что сделано

Реализован слой Application API в новом workspace-крейте `crates/pixora-app` (зависит только от `pixora-core`; dev — только `pixora-testkit`; без внешних зависимостей и `unsafe`) и headless-примитивы инструментов в `pixora-core::tools`:

- **`PixoraApp` (`pixora-app::app`):** единая точка входа `execute(operation, params, &CallOptions) -> ResultEnvelope/ErrorEnvelope`; реестр документов (`DocumentEntry` с `HistoryEngine`, active-транзакцией, метаданными); idempotency store (FNV-1a 64-дайджест, сохранение и повтор `ResultEnvelope`, `IDEMPOTENCY_CONFLICT`); scopes/principal (`ui|mcp|read_only_mcp|system`); editing contexts (lazy default + явные, TTL, приватность, нормализация цветов); аудит (`AuditRecord`, `get_audit_log`); housekeeping (TTL транзакций/контекстов/артефактов/задач); in-memory EventBus; Artifact Store; in-memory TaskJournal.
- **Транзакции/lease (`app.rs`, `ops_transactions.rs`):** одна активная явная транзакция на документ; auto-transaction на одиночную мутацию (lease на время вызова, одна запись Undo); `begin/commit/rollback/renew/status/revoke_write_lease`; TTL-диапазон и `max_lifetime`, `renew_on_use`; идемпотентные commit/rollback; различение `TRANSACTION_ACTIVE`/`WRITE_LEASE_HELD`/`TRANSACTION_NOT_OWNER`/`TRANSACTION_EXPIRED`/`LEASE_REVOKED`/`REVISION_CONFLICT`; staged-чтение владельцем; `undo/redo` запрещены при активной явной транзакции.
- **Документ/workspace/запросы (`ops_document.rs`, `ops_query.rs`):** `create_document` (RGBA/Indexed/Grayscale, фон, `initial_palette`, дефолтная 16-цветная палитра), `close_document`, `get_workspace_state`, `set_active_document`, `list_roots` (заготовка), `get_capabilities`, `create/get/update_context`, `set_foreground_color`/`set_background_color`; `get_document_info`, `get_document_structure`, `get_canvas_info`, `get_layers`, `get_layer_info`, `get_pixel`, `get_selection`, `get_timeline`, `get_animation_info`, `get_frame_info`, `get_palette(s)`, `get_artifact`, `list_artifacts`, `delete_artifact`; курсоры `cs:<rev>:<off>`, `l:<off>`, `li:<off>`, `o:<off>`, `h:<token>:<off>`.
- **Мутации (`mutations/{layers,draw,selection,animation,palette}.rs`):** все изменения только через `DocumentMutator`:
  - слои: `create/delete/rename/move_layer`, `set_layer_visibility/opacity/blend_mode/properties` (дерево, группы, clipping-инварианты, lock/unlock, подтверждения удаления);
  - drawing: `draw_pixel`, `draw_line`, `draw_rectangle`, `draw_ellipse`, `draw_polygon`, `draw_polyline`, `fill_area`, `erase_area`, `move_layer_content`, `sample_color`; `CelCanvasEditor` (trim, удаление пустого cel’а, `PixelBuffer`/`TileArena`), Ink Normal/Copy, opacity, clip-to-selection, Indexed/Grayscale/background-семантика, tolerance/connectivity;
  - selection: `create_selection` (rectangle/ellipse/polygon/all/color_range; replace/add/subtract/intersect), `clear_selection`, `invert_selection`, `move_selection`, `delete_selection_content`;
  - animation: `create_frame`, `duplicate_frame` (auto/copy/link, `include_in_tags`), `delete_frame` (перенос палитр, предупреждения по тегам), `reorder_frames` (`normalize_tags`), `set_frame_duration(s)`, `create/update/delete_animation_tag`;
  - palette: `create_palette` (`activate`), `add/remove/set_palette_color`, `set_palette`, `set_palette_transparent_index` с indexed-ограничениями (`PALETTE_INDEX_REMAP_REQUIRED`).
- **Планы и задачи (`ops_transactions.rs`):** `apply_operations` (atomic: один commit/одна запись Undo; ошибка → откат и `operation_index`/`completed_count`/`rolled_back`; присоединение к явной TX откатывает её при ошибке; `atomic=false`: по одной auto-TX на операцию, `stop_on_error`; `background=true`: синхронный in-process baseline с `TaskRecord`), `get_task_status`, `list_tasks`, `cancel_task`.
- **Preview/Render (`ops_preview.rs`, `support.rs`):** детерминированный RGBA8 PNG-энкодер (stored DEFLATE, CRC32/Adler32, base64); цели `document/frame/layer/region/spritesheet`; `scale` 1..=16, `max_width/max_height`, nearest-neighbor downscale, `effective_scale`, `truncated`, байтовый лимит с ×2-даунскейлом; фон Transparent/Checker (8×8 в итоговых координатах)/Color; layer-subtree с принудительной видимостью корня; region-клиппинг; onion skin (merge/red_blue_tint, behind/in_front, loop tag, `current_layer_only` для layer-цели, лимит ghost-кадров); spritesheet (horizontal/vertical/columns/rows, padding, extrude, ignore_empty, выбор кадров/тег, лимиты); staged-preview внутри транзакции; сохранение в Artifact Store + `ArtifactCreated`.
- **События/подписки (`events.rs`, `ops_events.rs`):** ограниченный журнал, `subscribe/unsubscribe/poll_events`, фильтры, `seq`, `resync_required`; события документа/транзакций/lease/workspace/задач/артефактов; `dirty` в `DocumentCommitted`/`UndoRedoApplied`.
- **Интерактивные сессии (`ops_tools.rs`, `core::tools::session`):** `begin_tool_session/tool_pointer/tool_end/tool_cancel`; мутирующие инструменты открывают собственную явную TX, read-only (`zoom`, `eyedropper`) — без lease; `tool_end` переводит жест в те же программные примитивы; `zoom` → `ViewIntent`; `eyedropper` → `sample_color`; cancel/pointer-cancel/ошибка/TTL → откат; проверено parity по PNG-превью с прямыми примитивами.
- **`pixora-core::tools`:** `geometry` (`PixelRun`, `line_points`, `pixel_perfect_filter`, `rect_runs`, `ellipse_runs`, `polygon_runs`, `pixels_to_runs`, `brush_runs`, `flood_fill_mask`), `ink` (`Ink`, `BrushShape`, `Brush`/`MAX_BRUSH_SIZE=64`, `paint_value`, `erase_value`, tolerance), `registry` (`ToolRegistry::builtin()` — 12 инструментов, `ToolDescriptor`, JSON-schema-подобное описание, `catalog_version = "1.0"`, `register`, `to_json`), `session` (`ToolSession`, `PointerEvent(Kind)`, `ToolPreview`, `ToolChangeSet`, `ViewIntent`).
- **Доработки ядра:** `DocumentMutator::set_cel_content_with_delta` (замена контента существующего cel’а: `PixelContentDelta` + `SetCelContent` с base/new `Arc<CelContent>`), `JsonValue::{as_object_mut, contains_key, as_f64}`, `From<usize> for JsonValue`.
- **Тесты:** +23 проходящих теста и +1 ignored: `pixora-app` unit 3, `p3_api.rs` 6, `p3_tools.rs` 7 (включая property-тест геометрии/API round-trip), `p3_tool_goldens.rs` 5 (+5 golden PNG в `crates/pixora-app/tests/goldens/`), `p3_benchmarks.rs` 1 ignored (B4/B6); archtests +2 (итого 7). Итог по workspace: **262 passed, 0 failed, 4 ignored**.
- **Документация:** этот отчёт, [`P3_PLAN.md`](P3_PLAN.md), [`IADR-0004`](adr/IADR-0004-p3-application-api-decisions.md), обновлены [`README.md`](README.md) и корневой [`README.md`](../../README.md).

Границы P3 соблюдены: MCP-адаптер/JSON-RPC, UI, полноценные файловые форматы и `open/save/export`, playback/анимационный UI и preview-кэш **не реализовывались**. `pixora-core` остаётся без внешних зависимостей; archtests зелёные.

---

## 2. Закрытие задач P3-01…P3-10

| Задача | Содержание | Результат |
|---|---|---|
| **P3-01** | Крейт `pixora-app`, `execute`, envelopes, idempotency, scopes, contexts, аудит | `Cargo.toml` + `src/{lib,app,types,params,events,support,base64}.rs`; `PixoraApp::{new,with_ports,with_event_log_capacity,execute,policy,tools,now_ms,audit_records}`; `ResultEnvelope`/`ErrorEnvelope` с `meta.request_id/api_version/warnings` и поднятыми полями; idempotency-хранилище с FNV-1a дайджестом и повтором сохранённого конверта; `Principal`/scopes; editing contexts с TTL/приватностью; `AuditRecord`/`get_audit_log`; тесты — `transactions_lease_ttl_idempotency_and_revoke` (идемпотентный draw/begin/commit, `IDEMPOTENCY_CONFLICT`), `layers_queries_selection_contexts_and_close` (контексты/аудит), `events_subscriptions_filters_and_resync` (audit-видимость) |
| **P3-02** | Документ, workspace, запросы, курсоры, артефакты | `ops_document.rs`, `ops_query.rs`; `create/close_document`, `get_workspace_state`, `set_active_document`, `list_roots` (пустой), `get_capabilities`, `get_document_info/structure/canvas_info/layers/layer_info/pixel/selection/timeline/animation_info/frame_info/palette(s)/artifact(s)`, `delete_artifact`; курсоры `cs/l/li/o/h`; тесты — `headless_scenario_draw_frames_tags_preview_undo_redo`, `layers_queries_selection_contexts_and_close`, `previews_targets_limits_layers_and_artifacts` |
| **P3-03** | `TransactionManager`: lease/TTL/renew/revoke/status | `PixoraApp::start_transaction_internal/commit_transaction_internal/rollback_transaction_internal/revoke_write_lease_internal`, `stage_in_transaction`, `housekeeping`, `read_view`; `ops_transactions.rs`; состояния `TxState::{Open,Staging,Failed,Committed,RolledBack,Expired,Revoked}`; тесты — `transactions_lease_ttl_idempotency_and_revoke` (lease-конфликты, staged-чтение, commit/rollback, TTL-истечение, revoke, renew, read-only principal), staged-preview в `previews_targets_limits_layers_and_artifacts` |
| **P3-04** | Мутации: слои, рисование, выделение, анимация, палитра | `mutations/{mod,layers,draw,selection,animation,palette}.rs`; `is_mutation_op` (37 операций); `CelCanvasEditor`; тесты — `headless_scenario_...`, `rgba_drawing_primitives_and_errors`, `indexed_grayscale_and_background_layers`, `fill_erase_selection_and_move_ops`, `layers_queries_selection_contexts_and_close`, `selection_move_and_cel_moves_on_transactions_and_apply_plan` |
| **P3-05** | `core/tools`: геометрия, ink/brush, реестр, сессии; доработки ядра | `crates/pixora-core/src/tools/{mod,geometry,ink,registry,session}.rs`; `DocumentMutator::set_cel_content_with_delta`; `JsonValue` helpers; тесты — `registry_and_geometry_primitives`, `property_geometry_invariants_and_api_pixel_roundtrip`, `interactive_tool_sessions_parity_and_lifecycle`, golden `p3_*` |
| **P3-06** | `apply_operations`, `TaskJournal`, background baseline | `apply_operations` (atomic/partial/background, запреты вложенных control-параметров), `TaskRecord`/`TaskStatus`, `get_task_status/list_tasks/cancel_task`; тесты — `apply_operations_atomic_partial_and_background`, `selection_move_and_cel_moves_on_transactions_and_apply_plan` |
| **P3-07** | Preview/Render, PNG-энкодер, Artifact Store, onion, spritesheet | `ops_preview.rs`, `support.rs`; детерминированный PNG; targets document/frame/layer/region/spritesheet; `effective_scale`/`truncated`/`max_bytes`; checker в итоговых координатах; staged preview; onion (включая `current_layer_only` для layer-цели); Artifact Store с TTL/лимитом; тесты — `headless_scenario_...` (детерминизм PNG, scale+checker), `previews_targets_limits_layers_and_artifacts`, 5 golden `p3_tool_goldens` |
| **P3-08** | События/подписки, интерактивные сессии | `events.rs`, `ops_events.rs`, `ops_tools.rs`; `subscribe/unsubscribe/poll_events`, фильтры, bounded log/resync; `begin_tool_session/tool_pointer/tool_end/tool_cancel`; тесты — `events_subscriptions_filters_and_resync`, `interactive_tool_sessions_parity_and_lifecycle`, `p3_rgba_sessions_golden` |
| **P3-09** | Тесты, golden, parity, бенчмарки, archtests | `tests/p3_api.rs` (6), `tests/p3_tools.rs` (7, включая property-инварианты геометрии/API round-trip и parity), `tests/p3_tool_goldens.rs` (5) + `tests/goldens/p3_*.png` (5), `tests/p3_benchmarks.rs` (ignored), `tests/common/mod.rs`; archtests 7/7 (`application_crate_depends_only_on_core_and_testkit`, `application_sources_do_not_reference_adapters_or_network`, `pixora-app` в обязательных крейтах) |
| **P3-10** | Интеграция, проверки, отчёт, README | `.\scripts\check.ps1` — **All checks passed**; этот отчёт, `P3_PLAN.md`, `IADR-0004`, обновлены индексы и корневой README |

---

## 3. Карта созданных/изменённых файлов P3

```
Cargo.toml                                            # + crates/pixora-app в workspace members

crates/pixora-app/Cargo.toml                          # Application layer: pixora-core; dev: pixora-testkit
crates/pixora-app/src/lib.rs                          # #![forbid(unsafe_code)], реэкспорты
crates/pixora-app/src/app.rs                          # PixoraApp, execute/envelopes/idempotency/audit, TX/lease/housekeeping
crates/pixora-app/src/types.rs                        # Principal/scopes, CallOptions, EditingContext, Artifact, TaskRecord, TxState
crates/pixora-app/src/params.rs                       # парсинг параметров/ID/JSON-хелперы
crates/pixora-app/src/events.rs                       # EventBus, SubscriptionFilter, EventRecord/EventBatch, resync
crates/pixora-app/src/support.rs                      # детерминированный PNG RGBA8 + base64
crates/pixora-app/src/base64.rs                       # реэкспорт base64
crates/pixora-app/src/ops_document.rs                 # create/close/workspace/contexts/capabilities/audit
crates/pixora-app/src/ops_query.rs                    # info/structure/canvas/layers/pixel/selection/timeline/palette/artifact
crates/pixora-app/src/ops_transactions.rs             # TX lifecycle, undo/redo/history, apply_operations, tasks
crates/pixora-app/src/ops_preview.rs                  # preview targets, limits/downscale, onion, spritesheet, artifacts
crates/pixora-app/src/ops_events.rs                   # subscribe/unsubscribe/poll_events
crates/pixora-app/src/ops_tools.rs                    # tool sessions, set_foreground/background_color, delete_artifact
crates/pixora-app/src/mutations/{mod,layers,draw,selection,animation,palette}.rs

crates/pixora-app/tests/common/mod.rs                 # TestApp, VirtualClock/DeterministicIdGenerator, JSON-хелперы
crates/pixora-app/tests/p3_api.rs                     # 6 API-сценариев
crates/pixora-app/tests/p3_tools.rs                   # 7 наборов тестов инструментов/сессий (включая property)
crates/pixora-app/tests/p3_tool_goldens.rs            # 5 golden-сценариев
crates/pixora-app/tests/goldens/p3_gray_primitives.png
crates/pixora-app/tests/goldens/p3_indexed_primitives.png
crates/pixora-app/tests/goldens/p3_rgba_primitives.png
crates/pixora-app/tests/goldens/p3_rgba_sessions.png
crates/pixora-app/tests/goldens/p3_spritesheet_frames.png
crates/pixora-app/tests/p3_benchmarks.rs              # ignored B4/B6 smoke-бенчмарки

crates/pixora-core/src/lib.rs                         # + pub mod tools
crates/pixora-core/src/tools/{mod,geometry,ink,registry,session}.rs
crates/pixora-core/src/history/mutator.rs             # set_cel_content_with_delta
crates/pixora-core/src/util/json.rs                   # as_object_mut, contains_key, as_f64, From<usize>

crates/pixora-archtests/tests/dependency_rules.rs     # pixora-app в обязательных крейтах + 2 archtest-правила

Documentation/Implementation/P3_PLAN.md               # этот план (статус: завершён)
Documentation/Implementation/P3_CORE_REPORT.md        # этот отчёт
Documentation/Implementation/adr/IADR-0004-p3-application-api-decisions.md
Documentation/Implementation/README.md                # статус этапов, IADR
README.md                                             # статус, структура, P3, следующие шаги
```

---

## 4. Реализованные контракты (кратко)

### 4.1. `PixoraApp::execute` и оболочка

- `PixoraApp::new(policy)`, `with_ports(policy, clock, ids)`, `with_event_log_capacity(policy, clock, ids, capacity)`; `execute(operation, params, &CallOptions) -> JsonValue`; `policy()`, `tools()`, `now_ms()`, `audit_records()`.
- `CallOptions { principal, transaction_id?, expected_revision?, idempotency_key?, context_id?, origin: OriginMeta{agent?,task_id?,correlation_id?}, timeout_ms? }`; `transaction_id`/`expected_revision`/`context_id` также принимаются в `params` (расхождение с `CallOptions` → `INVALID_ARGUMENT`).
- Успех: `{ok: true, data, meta}`; ошибка: `{ok: false, error: {code, message, details?, retryable}, meta}`; `meta` — `api_version: "1.0"`, `request_id`, `warnings`, поднятые поля; в `error` дополнительно поднимаются `operation_index`, `completed_count`, `rolled_back`, `conflicting_transaction_id`, `document_id`.
- `HistoryOrigin` коммитов: `kind` (`ui|mcp|system` по principal), `principal_id`, `agent`, `task_id`, `transaction_id`, `correlation_id`; для auto-tx `transaction_id = null`, для явной TX/tool session — id транзакции.
- Новых полей `Policy` нет; используются существующие лимиты/TTL из `limits`, `transactions`, `context`, `preview`, `artifacts`, `tasks`, `idempotency`, `mcp.confirmation_policy`.

### 4.2. Операции (каталог `get_capabilities.operations`)

- Документ/workspace/контексты: `create_document`, `close_document`, `get_document_info`, `get_document_structure`, `get_canvas_info`, `get_workspace_state`, `set_active_document`, `create_context`, `get_context`, `update_context`, `list_roots`, `get_capabilities`, `get_audit_log`.
- Транзакции/история/задачи: `begin_transaction`, `commit_transaction`, `rollback_transaction`, `renew_transaction`, `get_transaction_status`, `revoke_write_lease`, `undo`, `redo`, `apply_operations`, `get_history`, `get_undo_redo_state`, `get_task_status`, `cancel_task`, `list_tasks`.
- Слои/рисование/выделение/кадры/теги/палитра: `create_layer`, `delete_layer`, `rename_layer`, `move_layer`, `set_layer_visibility`, `set_layer_opacity`, `set_layer_blend_mode`, `set_layer_properties`, `get_layers`, `get_layer_info`, `draw_pixel`, `draw_line`, `draw_rectangle`, `draw_ellipse`, `draw_polygon`, `draw_polyline`, `fill_area`, `erase_area`, `sample_color`, `get_pixel`, `move_layer_content`, `create_selection`, `clear_selection`, `invert_selection`, `move_selection`, `delete_selection_content`, `get_selection`, `create_frame`, `duplicate_frame`, `delete_frame`, `reorder_frames`, `set_frame_duration`, `set_frame_durations`, `create_animation_tag`, `update_animation_tag`, `delete_animation_tag`, `get_timeline`, `get_animation_info`, `get_frame_info`, `create_palette`, `add_palette_color`, `remove_palette_color`, `set_palette_color`, `set_palette`, `set_palette_transparent_index`, `get_palette`, `get_palettes`.
- Контексты/события/preview/артефакты/инструменты: `set_foreground_color`, `set_background_color`, `get_document_preview` (+ алиас `render_preview`), `subscribe`, `unsubscribe`, `poll_events`, `get_artifact`, `list_artifacts`, `delete_artifact`, `begin_tool_session`, `tool_pointer`, `tool_end`, `tool_cancel`.

### 4.3. Ключевые типы

- `Principal { id, kind, display_name?, scopes }`, `PrincipalKind::{Ui,Mcp,System}`, `scope::{DOCUMENTS_READ, DOCUMENTS_CREATE, DOCUMENTS_WRITE, EXPORT, LEASE_REVOKE}`, `all_scopes()`.
- `EditingContext { id, principal_id, document_id, foreground, background, active_layer_id?, active_frame_id?, created_at_ms, expires_at_ms }`.
- `TxState::{Open, Staging, Failed, Committed, RolledBack, Expired, Revoked}`; `TaskStatus::{Queued, Running, InputRequired, Completed, Failed, Cancelled}`; `TaskRecord`; `Artifact`; `AuditRecord`; `EventBatch`/`EventRecord`/`SubscriptionFilter`/`EventCategory`; `IdemKey`/`IdemRecord` (внутренние).
- `core::tools`: `ToolRegistry`, `ToolDescriptor`, `ToolSession`, `ToolSessionState`, `PointerEvent`, `PointerEventKind`, `ToolPreview`, `ToolChangeSet`, `ViewIntent`, `Brush`, `BrushShape`, `Ink`, `PixelRun`, `MAX_BRUSH_SIZE`.

---

## 5. Отклонения и решения

Полный перечень — в [`IADR-0004`](adr/IADR-0004-p3-application-api-decisions.md); кратко:

1. **`pixora-app` как отдельный крейт Application layer** (только `pixora-core` + dev `pixora-testkit`), `core/tools` в ядре; archtests расширены до 7 тестов и проверяют зависимости/чистоту `pixora-app`.
2. **Нет отдельного `ToolRunner`:** программные примитивы — это API-операции, интерактивные сессии на `tool_end` транслируются в те же примитивы; `ToolChangeSet` оставлен как DTO для P5.
3. **`sample_color` читает только committed snapshot** (composite через `Compositor::render`, active_layer по committed cel’у); `transaction_id` игнорируется — staged-выборка отложена до P5.
4. **`Rgba8::to_hex()`** (поведение P1) даёт `#RRGGBB` для opaque и `#RRGGBBAA` для alpha<255; пустой/прозрачный пиксель — `#00000000`; тесты и golden используют этот канон.
5. **No-op свойства** (`rename_layer`, `set_layer_*`, `set_frame_duration`, `set_frame_durations`, `update_animation_tag`, `set_palette*`) возвращают `ok` с `no_change: true`, а не `NO_CHANGES`; ревизия не растёт.
6. **Подтверждения:** `delete_layer`/`delete_frame` требуют `confirm=true` при `Policy.mcp.confirmation_policy != Disabled` (`NEEDS_CONFIRMATION`); при `Disabled` подтверждение не требуется.
7. **Background-слой:** рисуемый (несмотря на флаг locked), `Normal` остаётся непрозрачным, `Copy` предкомпонует над цветом фона контекста; `erase_area` заливает цветом фона контекста; удаление/перемещение/смена opacity/blend/user_data запрещены.
8. **`set_cel_content_with_delta`:** существующий cel — `PixelContentDelta` + `SetCelContent` (2 команды, `summary.changes = 2`), новый cel — `AddCel` (1 команда); для `AddCel`-случая тест ожидает 1 изменение.
9. **Палитры:** одна палитра на кадр (`create_palette` → `INVALID_PALETTE` при дубликате кадра); `activate=true` обновляет `PaletteSet.active_palette_id`; Indexed append/remove-last-only и неизменное число записей при `set_palette` (`PALETTE_INDEX_REMAP_REQUIRED`).
10. **Preview:** PNG-энкодер в `pixora-app` (stored DEFLATE, RGBA8), полный PNG — P6; дефолтный фон — `transparent`; checker 8×8 в итоговых координатах; `trim`/`power_of_two` → `UNSUPPORTED_PARAMETER`; `use_tag_repeat` разбирается, но зарезервирован; `current_layer_only` onion разрешён только для `target=layer` и подставляет `scope_layer_id = layer_id`; staged-preview читает overlay владельца; каждый preview создаёт артефакт с TTL.
11. **`background=true` в `apply_operations`** выполняется синхронно in-process и создаёт `TaskRecord` (`completed|failed`); реальный фоновый планировщик/прогресс/отмена — P5/P7.
12. **События:** `resync_required` при отставании курсора от первого сохранённого `seq`; подписки требуют `documents:read`; preview-события и промежуточные task-события в P3 не эмитятся.
13. **Контексты:** default-контекст не следует автоматически за сменой active-слоя/кадра; смена — через `update_context`; `create/update_context`/`set_*_color` требуют `documents:read`.
14. **Курсоры:** `l:<offset>`, `li:<offset>`, `o:<offset>` без токена ревизии; `cs:<revision>:<offset>` и `h:<token>:<offset>` — с токеном/проверкой актуальности; `get_document_structure` по умолчанию отдаёт canvas/layers/frames/tags/palettes, cels — по `include_cels=true` или секции `cels`.
15. **`close_document`:** `save=true` без пути → `SAVE_PATH_REQUIRED`, с путём → `UNSUPPORTED_OPERATION` (форматы — P6).
16. **`pixel_perfect_filter`, `line_points` и onion:** `pixel_perfect_filter` удаляет L-углы инкрементально относительно последней сохранённой точки (цепочка углов не схлопывается в диагональный прыжок); `line_points` канонизирует порядок концов (лексикографически), поэтому растеризация симметрична относительно перестановки `from`/`to` (проверено property-тестом); `current_layer_only` onion для layer-цели исправлен подстановкой scope layer.

---

## 6. Результаты проверок

Полный локальный прогон `.\scripts\check.ps1` (Windows PowerShell, stable Rust) — **All checks passed**:

| Проверка | Результат |
|---|---|
| `cargo fmt --all -- --check` | зелёная |
| `cargo clippy --workspace --all-targets -- -D warnings` | зелёная (0 предупреждений) |
| `cargo test --workspace --all-targets --locked` | **262 passed, 0 failed, 4 ignored** |
| `cargo doc --workspace --no-deps --locked` | зелёная, без предупреждений |
| `pixora-archtests` | **7/7** (слои/циклы/зависимости core, зависимости и чистота `pixora-app`) |

Детализация тестов:

- `pixora-app`: unit **3**; `p3_api` **6**; `p3_tools` **7**; `p3_tool_goldens` **5** (5/5 golden `Matched` после генерации; PNG в `crates/pixora-app/tests/goldens/`); `p3_benchmarks` — 0 (+1 ignored);
- `pixora-core`: unit **138**; `p1_model_ir` **8** (+1 ignored); `p1_model_validation` **11**; `p2_history` **15**; `p2_render` **11**;
- `pixora-observability`: **11**;
- `pixora-testkit`: unit **38**; `golden_fixture` **1**; `p2_render_goldens` **1**; `p1_benchmarks` — 0 (+1 ignored); `p2_benchmarks` — 0 (+1 ignored);
- `pixora-archtests`: **7**.

`pixora-core` по-прежнему без внешних зависимостей (`[dependencies]` пуст), `#![forbid(unsafe_code)]`; `pixora-app` не имеет внешних зависимостей; `Cargo.lock` новых внешних пакетов не содержит.

### 6.1. Smoke-бенчмарки P3 (B4/B6, debug-профиль, без CI-порогов)

Запуск: `cargo test -p pixora-app --test p3_benchmarks -- --ignored --nocapture` (Windows, 19.12.2026; числа зависят от машины и не являются обещаниями производительности):

| Бенчмарк | Итераций | median, нс | p95, нс | Комментарий |
|---|---:|---:|---:|---|
| `p3_b4_draw_pixel_auto_tx_64x64` | 80 | 537 000 | 1 243 600 | одиночный `draw_pixel` (auto-tx, коммит, `state_hash` 64×64) |
| `p3_b4_draw_line_auto_tx_64x64` | 60 | 1 101 900 | 3 453 500 | `draw_line` шириной 1–2 пикселя в auto-tx |
| `p3_b6_apply_operations_100` | 5 | 5 705 900 | 5 876 600 | атомарный план 100 `draw_pixel` в одной TX/одном Undo |
| `p3_b6_apply_operations_500` | 5 | 75 996 700 | 76 513 000 | план 500 операций |
| `p3_b6_apply_operations_1000` | 3 | 271 906 200 | 272 514 400 | план 1000 операций |
| `p3_b6_apply_operations_2000` | 3 | 1 273 197 100 | 1 652 254 000 | план 2000 операций |
| `p3_b6_apply_operations_background_500` | 3 | 71 234 800 | 71 550 300 | `background=true`, 500 операций (синхронно + `TaskRecord`) |

Наблюдения: B4 показывает, что одиночная auto-транзакция на 64×64 укладывается в ~0.5–1.1 мс в debug-профиле (доминируют клонирование/редактирование контента, `commit`/`state_hash`, аудит/события). B6 масштабируется суперлинейно: 100→~5.7 мс, 500→~76 мс, 1000→~272 мс, 2000→~1.27 с, так как каждый примитив в P3 пересобирает полный/bbox-контент cel’а (`CelCanvasEditor`) и пишет `PixelContentDelta` + `SetCelContent` с `Arc<CelContent>`, а `DocumentMutator`/`HistoryEngine` применяют net-changes; при 2000 операциях сказывается и объём staging/истории. `background=true` в P3 синхронен и даёт близкое к sync-времени значение. Кандидаты на оптимизацию P5: инкрементальный редактор без копирования всего региона на каждую операцию, накопление пиксельных дельт в рамках одной pixel-session (схлопывание нескольких примитивов в один `PixelContentDelta`), уменьшение числа клонов `Document` в mutator, ускорение `state_hash`/валидации; замеры в release-профиле и baseline — после оптимизаций.

---

## 7. Открытые вопросы и риски для следующих этапов

- **P4 (MCP Vertical Slice 0):** API-конверты и DTO готовы к тонкому адаптеру; нужно проверить на реальном MCP-клиенте: маппинг `tools/call` ↔ `PixoraApp::execute`, `structuredContent`/`content`/`resource_link` для preview-артефактов, `_meta`, MRTR-подтверждения (`confirm` для `delete_layer`/`delete_frame`), ошибки `WRITE_LEASE_HELD`/`REVISION_CONFLICT`/`LEASE_REVOKED`, stateless-handles (`document_id`, `transaction_id`, `"active"`). В headless без файлов перезапуск адаптера теряет in-memory документы — зафиксировать ограничение до P6 или использовать attached/in-memory AppHost.
- **DTO-стабильность:** перед массовым MCP-каталогом (P5/P7) стоит проверить, достаточно ли полей в `get_document_info`/`get_document_structure`/`get_timeline`/ошибках; любые изменения — обратно совместимо/через IADR.
- **Производительность:** B6 суперлинеен на больших планах (см. §6.1); для MCP-сценариев с сотнями/тысячами `draw_pixel` в транзакции потребуется оптимизация до P5/P9 (схлопывание пиксельных правок, инкрементальный редактор, кэш `RenderPlan`). Preview PNG stored-DEFLATE даёт крупные байты, из-за чего срабатывает даунскейл по `max_bytes` — полноценное сжатие/декодер в P6.
- **Фоновые задачи:** `background=true` синхронен; нет реального планировщика/прогресса/кооперативной отмены (`Policy.tasks.*`, `Scheduler`-порт пока не подключён к задачам). `get_task_status`/`cancel_task`/`list_tasks` готовы к появлению реальных асинхронных задач в P5/P7.
- **Preview/анимация:** `use_tag_repeat`, `trim`, `power_of_two` для spritesheet не реализованы (P5); preview-кэш `Policy.cache.preview_tile_bytes` не подключён; `sample_color` не читает staged-состояние; onion `current_layer_only` поддержан только для layer-цели; rich pixel preview указателя и brush-формы/давление/модификаторы — P5.
- **Хранение/безопасность:** аудит, задачи, подписки, контексты, артефакты и документы in-memory (персистенция/roots/recovery — P6/P7); rate limits и детальные MCP-политики — P7; scope-модель P3 базовая; `CallOptions.timeout_ms` зарезервирован.
- **Selection/история:** selection не входит в `state_hash`/`isModified` (как в P2); `apply_operations` с `atomic=false` создаёт по записи Undo на операцию — ожидаемо для MCP, но требует аккуратной работы агента с историей.

---

## 8. Следующий шаг

Этап **P4 — MCP Vertical Slice 0** (по `21_DEVELOPMENT_ROADMAP.md`): тонкий `pixora-mcp` (stdio JSON-RPC `2026-07-28`, `server/discover`, `tools/list`, `tools/call`, `resultType: complete`, `structuredContent`, `isError`, `notifications/progress`, `notifications/cancelled`) поверх `PixoraApp::execute`, минимальный каталог инструментов (create/get document, слои, рисование, fill, транзакции, preview со `resource_link`, undo/redo, `apply_operations`, задачи, кадры/теги), профили scopes/read-only, заготовка MRTR на `delete_layer`/подтверждении, in-memory MCP-транспорт + реальный stdio-процесс, parity MCP ↔ API, smoke B16. Перед реализацией — `P4_PLAN.md` и фиксация выводов по API (ADR-0010 при необходимости).
