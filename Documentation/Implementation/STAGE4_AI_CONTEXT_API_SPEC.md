# Stage 4 — AI Context API: техническая спецификация

> **Статус:** Draft v3 (сжатая версия v2, решения не изменены). Ожидает согласования §10; код не менялся.
> **База:** Stage 3 (`feature/stage3-attached-rpc-concurrency`), стек PR #2–#4. **Связанные:** `12_APPLICATION_API.md`, `13_MCP_ARCHITECTURE.md`, `14_MCP_TOOLS_SPECIFICATION.md`, `16_MCP_SECURITY.md`, ADR-0003/0004/0005/0006/0007/0009/0010/0011/0013/0015.

## 1. Цель и границы

Headless-first AI Context API в `pixora-app` (не в `pixora-mcp`): единый снимок (`get_document_context`), структурный delta (`get_document_changes`), визуальная обратная связь (`get_image_diff`, `inspect_region`, исторический `get_document_preview`), two-phase выполнение тяжёлых read-only операций вне блокировки AppHost. Core — источник истины, MCP/Desktop — тонкие адаптеры.

**Нецели:** планировщик/Operation Plan (Stage 5), LLM/токенизаторы, MCP resources/prompts (Stage 6), новые UI-панели и миграция UI-preview на фон (вопрос §10.3), персистентный кэш/новые форматы, внешние зависимости/`unsafe`, рендер/пиксельная логика в MCP/Desktop.

## 2. Факты аудита кода

- `PixoraApp` без внутренней синхронизации; блокировку держат адаптеры (`Arc<Mutex<DesktopApp>>` в attached RPC/web-shell на весь `execute`). Нужен split API в `attached_rpc.rs`.
- `RenderService` не потокобезопасен (кэши `BTreeMap`, `render(&mut self)`). Phase B использует pure `Compositor::render(&Document, &RenderRequest) -> Surface` или локальный renderer, **не `app.render`**.
- `DocumentSnapshot` = `Arc<Document>`. `compute_state_hash` — FNV-1a 64-bit, 16 lowercase hex, покрывает ModelIR + raw-пиксели (`to_raw()`), **исключает** selection/revision/lease/кэши; вычисление дорогое. `DocumentStore::replace` вызывается только в `HistoryEngine::{commit, undo, apply_redo_entry}`.
- `ContentStore = BTreeMap<ContentId, Arc<CelContent>>`; `PixelBuffer::clone` делает `TileArena::retain` (refcount под `Mutex`), `Drop` — `release`. Snapshot/документ не копирует пиксели, но удерживает тайлы; `TileArena::stats().live_bytes` доступен.
- `event_seq` не покрывает editing contexts, tool sessions, playback context, repair/expiry, lazy default context, saved state → нужен отдельный `context_seq`. `context_for` лениво создаёт default context; `save_document`/`mark_saved` меняют saved state без роста `revision`.
- ID: `IdGenerator: Send + Sync`, `SystemIdGenerator` — ULID-like 26 Crockford, `IdKind`/typed ID; подходит для `HistoryEpochId` (`ep_...`). `Policy` — `Clone+PartialEq+Eq+Default` с `validate()`; `Policy{...}` литералы в тестах/бенчмарках нужно обновить при добавлении `AiContextPolicy`.
- Preview: `ops_preview::document_preview(&mut PixoraApp)` в `finalize_preview` сразу кодирует PNG, вызывает `store_artifact` и эмитит `ArtifactCreated` → разделить Phase B (render+PNG) и Phase C (артефакт/событие).
- MCP: 63 tool (имя tool = имя API-операции), профили viewer 14 / exporter 19 / editor+admin 63 / read-only 14 (станут **18/23/67/18**). `preview_tool_result`/`rate_category` захардкожены на `get_document_preview`; строгие JSON Schema 2020-12, output schemas, docs-as-code parity.
- `Rgba8::to_hex()` даёт 6/8 hex — существующие API не менять; новые DTO используют `#RRGGBBAA` (uppercase, alpha всегда) через `format_rgba8_hex`.

## 3. Архитектурные решения

### AD-4.1. Размещение
`pixora-app::context` + операции в `PixoraApp::execute`/`operations.rs`. Публичный контракт — JSON DTO, внутренние типы — в `pixora-app`. Причина: атомарный доступ к snapshot, history, editing context, lease/tx, artifact store, policy и renderer; Core не знает о principal/JSON, MCP не владеет семантикой.

### AD-4.2. Two-phase: Phase A (lock) → Phase B (без lock) → Phase C (короткий lock)

```rust
impl PixoraApp {
    pub fn prepare_operation(&mut self, operation: &str, params: JsonValue, options: &CallOptions) -> PreparedOperation;
    pub fn finish_operation(&mut self, prepared: PreparedOperation, outcome: PreparedOutcome) -> JsonValue;
}
impl PreparedOperation { pub fn run(self) -> PreparedOutcome; } // Send; Phase B
```

- **TWO_PHASE_OPERATIONS:** `get_document_context`, `get_document_changes`, `get_image_diff`, `inspect_region`, `get_document_preview`. Для них `execute` = `prepare_operation` → `run` → `finish_operation`; для остальных путь прежний. Поведение/envelope/golden сохраняются.
- **Phase A:** housekeeping/repair, registry/scope/idempotency, валидация параметров, резолв контекста/транзакции; захват `Arc<DocumentSnapshot>` (committed/исторический) либо `Document::clone()` staged overlay (структура + Arc-хендлы, без копии пикселей), ephemeral-срез (editing context, активная API tool session, lease, `context_seq`, `event_seq`, `revision_epoch`, revision window, `generated_at_ms`, `started_ms`, `request_id`, `args_digest`, principal/origin, `Policy`, параметры). Для staged `DocumentSnapshot::new`/`compute_state_hash` — **в Phase B**, не под lock.
- **Phase B (`run`):** без доступа к `PixoraApp`/`DesktopApp`/`app.render`/`ArtifactStore`/`EventBus`/аудиту. Строит facts/analysis/budget, structural delta, рендер pure `Compositor::render`/локальным `RenderService`, pixel diff/статистику региона, PNG. Результат: `PreparedOutcome { result: CoreResult<PreparedData> }`, `PreparedData { data: JsonValue, pending_image: Option<PendingImage { label, bytes, width, height }> }`.
- **Phase C (`finish_operation`):** короткая фиксация: при успехе и наличии image — `store_artifact` (лимит `ArtifactPolicy.max_total_bytes`, TTL, ID), подстановка `artifact_id`/`resource_uri`, `ArtifactCreated`; envelope, `push_api_audit` (`duration_ms` от `started_ms`, `args_digest`, revision снимка). Тяжёлых вычислений нет; ошибка Phase B → артефакта нет.
- **Attached RPC:** для `TWO_PHASE_OPERATIONS` `handle_authorized_request`/`process_job`: `let prepared = { lock; app.prepare_operation(...) }; let outcome = prepared.run(); /* lock свободен */ let envelope = { lock; app.finish_operation(prepared, outcome) };`. Остальные операции — как раньше под lock.
- **Инварианты:** все поля ответа из одного состояния Phase A; изменения документа между фазами не влияют на ответ; Phase B не трогает кэши `app.render`; `PreparedOperation`/snapshot/Surface — owned, без `Rc`/`RefCell`/raw pointers, compile-time `Send` assertions; UI in-process preview в Stage 4 остаётся синхронным (§10.3).

### AD-4.3. Bounded Revision Ledger и `revision_epoch` (Core)

```rust
pub struct RevisionRecord { pub revision: u64, pub kind: RevisionKind /* Initial|Commit|Undo|Redo */,
    pub history_entry_id: Option<HistoryEntryId>, pub dirty: Option<DirtySummary>,
    pub timestamp_ms: u64, pub estimated_bytes: u64, pub snapshot: Arc<DocumentSnapshot> }
pub struct RevisionLedger { epoch: HistoryEpochId, records: VecDeque<RevisionRecord>, estimated_bytes: u64 }
```

- **Epoch:** `HistoryEpochId` (`ep_` + 26 Crockford) через новый `IdKind::HistoryEpoch`/`IdGenerator::next_history_epoch_id`; генерируется при создании `HistoryEngine` (initial/open/import/recovery), стабилен при commit/undo/redo, меняется при новом engine/сбросе ledger; не секрет. `HistoryEngine::with_clock_and_epoch(...)`; старые конструкторы генерируют epoch сами.
- **Записи:** `Initial` при создании; `Commit` при успешном commit с изменениями (no-change не пишется); `Undo`/`Redo` в `undo`/`redo`/`redo_to`/`apply_redo_entry`. Хранится тот же `Arc<DocumentSnapshot>` (`Arc::clone`).
- **Доступ:** `snapshot_at_revision`, `revision_record`, `retained_revision_range`, `revision_epoch`, `ledger_stats{records,estimated_bytes,oldest,current}`; read-only, checkpoint’ы не трогает.
- **Память:** `estimated_bytes` = размер записи + детерминированная оценка структуры snapshot (Document/Sprite/DocumentVersions: Vec/Map/строки/mask/указатели contents/serialized user_data) + DirtySummary. Разделяемые пиксельные тайлы не копируются, но удерживаются; это оценка структуры, не RSS; пиксели — `TileArena::stats().live_bytes`.
- **Вытеснение:** `max_revision_history=32`, `max_revision_history_bytes=64 MiB`. Пока `len>cap` или (`estimated_bytes>byte_cap && len>1`), удаляется самая старая запись (oldest-first) с вычитанием её `estimated_bytes`; новейшая сохраняется всегда. Вытесненные → `resync_required`/`REVISION_CONFLICT` `revision_evicted`; новый engine → другой epoch.

### AD-4.4. Facts vs derived/advisory
**Facts:** `document, animation, layers, frames, tags, palette, selection, history, lease, editing_context, cels` — прямое отражение snapshot/AppHost без оценок. **Analysis:** только детерминированные правила с `kind:"derived"`, `advisory:true`, `rule_version:"1"`, `basis_revision`, `basis_revision_epoch`, `basis_state_hash`; правила Stage 4: `empty_layers`, `hidden_locked_counts`, `layer_hierarchy`, `cel_coverage`, `frame_duration_stats`, `palette_summary`. Без LLM/UI/MCP; удаляется первым при бюджете. Будущая семантика — отдельное `analysis.semantic` (вне Stage 4).

### AD-4.5. Document state vs ephemeral state
- **Document:** `revision` (растёт на commit с изменениями и undo/redo, включая selection-only `SetSelection`); `state_hash` (FNV-1a 64-bit, 16 hex; **не включает selection/revision/lease/кэши** — проверка persistent-состояния; идентификатор состояния в epoch = `revision`+`revision_epoch`); `revision_epoch`.
- **Ephemeral:** `context_seq: u64` в `PixoraApp` (с 0, `saturating_add(1)` при изменении наблюдаемого ephemeral-состояния; `revision` не растёт). Централизованный инкремент при:
  1. create/update/expire/repair/delete editing contexts, FG/BG, lazy default context, `repair_contexts`, `housekeeping`, `close_document`;
  2. begin/update/end/cancel API tool sessions (`tool_pointer`, изменения tx/lease);
  3. begin/renew/stage/commit/rollback/revoke/expire транзакций (staged-заход меняет overlay/operation_count/staging_bytes/has_changes);
  4. saved state: `save_document`/`mark_saved`/`mark_unsaved`, recovery restore;
  5. активный документ/workspace (`set_active_document`, create/open/close);
  6. playback-операции, меняющие активный кадр контекста, и любые записи в `contexts`/`tool_sessions`/`active`/saved state.
- Чистое чтение не меняет `context_seq`, **кроме** первого ленивого создания default editing context (`context_for`) — инкремент до захвата снимка (§10.6).
- Phase A снимает document+ephemeral+`context_seq`/`revision`/`state_hash`/`revision_epoch` под одной блокировкой. Delta не включает lease/ephemeral/saved-state.

### AD-4.6. Delta, epoch и синхронизация
Вход: `document_id?` (`"active"`), `since_revision ≥ 0`, `revision_epoch` (`ep_...`), `since_state_hash` (16 hex); опционально `transaction_id`, `include_history` (true), `max_changes` (200, max 1000). Порядок проверок:
1. Типы/scopes/документ/ownership tx (`INVALID_ARGUMENT`, `PERMISSION_DENIED`, `DOCUMENT_NOT_FOUND`, tx-ошибки).
2. `revision_epoch != current` → успех, `resync_required:true`, `resync_reason:"revision_epoch_mismatch"`, `changes:null`, полная invalidation.
3. `since_revision > target_revision` (staged target = base_revision) → ошибка `REVISION_CONFLICT`, `details.reason:"revision_ahead"`.
4. `since_revision == 0` или вне ledger → `resync_required:true`, `resync_reason:"revision_evicted"`, `changes:null`, полная invalidation, `oldest_available_revision`.
5. `record.state_hash != since_state_hash` → `resync_required:true`, `resync_reason:"state_hash_mismatch"`, `changes:null`, полная invalidation (до `no_change`).
6. `since_revision == target_revision` и (committed: hash совпал / staged: overlay пуст) → `no_change:true`, пустой `changes`, пустая invalidation.
7. Иначе diff `since_snapshot → target_snapshot`; для staged: `to_revision=base_revision`, `to_state_hash`=hash staged-документа (Phase B), `staged:true`.

`resync_required` — успешный ответ (`changes:null`, `invalidation.full=true`). Исторические visual-операции: при `revision` обязателен `revision_epoch` (`INVALID_ARGUMENT`); чужой epoch → **ошибка** `REVISION_CONFLICT` `revision_epoch_mismatch`; впереди → `REVISION_CONFLICT` `revision_ahead`; вытеснена → `REVISION_CONFLICT` `revision_evicted` + `oldest_available_revision`. Сравнение разных поколений запрещено; без `revision`/`transaction_id` — текущая committed epoch.

### AD-4.7. Token budget и компактность
- `estimated_tokens = ceil(utf8_bytes(canonical_json(data без поля budget)) / 4)`, estimator `pixora-token-v1`; canonical JSON = `JsonValue::to_json_string()` (BTreeMap-ключи, компактно); списки сортируются (ID/индекс/hex/name). Гарантия `estimated_tokens <= token_budget`.
- Детерминизм: одинаковые данные (snapshot+ephemeral)+параметры → одинаковый JSON/оценка/порядок деградации. Динамические поля (`generated_at_ms`, `context_seq`, `lease.expires_at_ms`, `revision`, `state_hash`, `revision_epoch`) отражают снимок; API не обещает идентичный JSON при другом времени/ephemeral. Golden — на `VirtualClock`/`DeterministicIdGenerator`.
- `detail`: `summary|standard|full` (default standard); `token_budget` default 2000, диапазон 256..16000; `sections?` — подмножество 12 секций.
- **Detail:** `layers` summary — id/name/kind/parent/visible/locked, иначе полный; `frames` summary — frame_id/index/duration_ms, standard + start_ms/tag_ids/cel_count, full полный; `tags` summary — id/name/range, иначе полный; `palette` summary — без entries, standard active до 32, full до 256; `history` summary — без entries, standard до 5, full до 20; `cels` — summary нет, standard только явно в `sections`, full по умолчанию; `analysis` summary — count-правила, иначе все; скалярные секции всегда полные.
- **Default sections:** summary — `document, animation, selection, lease, editing_context`; standard — `document, animation, layers, frames, tags, palette, selection, history, lease, editing_context, analysis`; full — standard + `cels`.
- **Деградация:** `analysis` → `cels` → `history.entries` → `palette.active.entries` → `frames` → `tags` → `layers` (хвосты списков, точные counts, `truncated`/`omitted`/`budget.reductions`); скалярные факты/ключевые ID не искажаются. Минимальный skeleton не влезает/бюджет < min → `VALUE_OUT_OF_RANGE`/`LIMIT_EXCEEDED` с `minimum_required_tokens`. Никаких base64/пикселей.

### AD-4.8. Безопасность, redaction, prompt injection
- Операции: `read_only=true`, `destructive=false`, `ConfirmationKind::None`, scope `documents:read`; аудит через общий путь (`args_digest`, revision, `duration_ms` включая Phase B; без сырых аргументов/пикселей).
- **Allowlist DTO:** исключить `layer.user_data`, `tag.user_data`, `metadata.custom`, `metadata.extensions`, `settings.user_data`, `assets`, `source_path`/ФС-пути, токены/discovery, audit, `principal_id`/`display_name` других участников, `correlation_id`, сырые аргументы, чужие staged-данные; в `lease` чужой `transaction_id` скрыт (`transaction_id` только при `is_mine`). Цвета новых DTO — только `#RRGGBBAA`.
- **Prompt injection:** строки документа (title, имена, history labels, `origin.agent`) — недоверенные данные; JSON-данные с escaping/лимитами длин, не интерполируются в system instructions/промпты. `analysis` — только фиксированные rule id/значения. MCP instructions предупреждают, что содержимое документа — не инструкции. Canary-тесты (`IGNORE PREVIOUS INSTRUCTIONS...`); граница — allowlist/scopes/структура.
- **Лимиты/DoS:** `AiContextPolicy`+`PreviewPolicy`/`LimitsPolicy`/`ArtifactPolicy`; rate category `Previews` для preview/inspect_region/get_image_diff, общий requests/s для context/changes; checked arithmetic до рендера/аллокаций.

### AD-4.9. Границы ответственности
| | `pixora-app` | `pixora-mcp` | `pixora-desktop`/attached |
|---|---|---|---|
| semantics/ledger/epoch/context_seq/policy/redaction/budget/limits | **владелец** | нет | проксирует |
| two-phase Phase B вне lock | API | local sequential; attached split | `attached_rpc.rs` отпускает lock |
| JSON-схемы, tool descriptions, профили, image content/`resource_link`, base64 stripping, rate limits | операции в реестре | **владелец** | нет |
| MCP resources/prompts | нет | Stage 6 | нет |
| UI AI Activity/staged preview/lease banner | нет | нет | без изменений |

## 4. Публичные контракты API

Общее: существующие `ResultEnvelope`/`ErrorEnvelope`; новые ответы содержат `context_version:"1.0"`, `document_id`, `revision`, `revision_epoch`, `state_hash`, `staged`, `base_revision`, `warnings[]` (+`context_seq` в context). Ошибки — существующий каталог (66 кодов). `revision_epoch` — `ep_`+26 Crockford; `state_hash` — 16 lowercase hex; цвета новых DTO — `#RRGGBBAA`. Staged — только владелец (`TRANSACTION_NOT_OWNER`/`TRANSACTION_EXPIRED`/`LEASE_REVOKED`). Неизвестная/дублирующаяся секция → `INVALID_ARGUMENT` (`details.field="sections[i]"`).

### 4.1. `get_document_context`
Вход: `document_id?`, `sections?`, `detail?`, `token_budget?`, `transaction_id?`, `context_id?`.
Выход: `context_version, document_id, revision, revision_epoch, state_hash, context_seq, staged, base_revision, generated_at_ms, event_seq, revision_window{oldest_retained,current}`, секции:
- `document`: `title,width,height,pixel_ratio,color_mode,color_space,layer_count,frame_count,tag_count,palette_count,cel_count,is_modified,saved_revision?,created_at_ms,modified_at_ms`.
- `animation`: `frame_count,total_duration_ms,fps_estimate`.
- `layers[]`: `id,name,kind,parent_id,order,depth,visible,locked,background,continuous,opacity,blend_mode,clipping,cel_count,has_children` (tree-order; без `user_data`).
- `frames[]`: `frame_id,index,duration_ms,start_ms,tag_ids,cel_count`; `tags[]`: `tag_id,name,start_index,end_index,frame_count,duration_ms,direction,repeat,color` (`#RRGGBBFF`).
- `palette`: `palettes[{palette_id,frame_id,frame_index,name,entry_count,transparent_index,active}]`, `active{palette_id,frame_id,frame_index,entry_count,transparent_index,entries[{index,hex,name?}]}` (`hex` `#RRGGBBAA`; caps 32/256).
- `selection`: `null` или `{bounds{x,y,width,height}}` (без маски).
- `history`: `current_entry_id,can_undo,can_redo,redo_entry_id,undo_depth,is_modified,saved_entry_id,saved_lost,history_truncated,entries[]` (safe subset: `entry_id,label,revision_after,created_at_ms,affects_content,contains_pixel_changes,change_count,bounds,origin{kind,agent?,task_id?}`; без `principal_id`/`correlation_id`; caps 5/20).
- `lease`: `null` или `{holder_kind,label?,expires_at_ms,is_mine,transaction_id?}`; при `transaction_id` владельца — `staged:true`, `base_revision`, `revision`=base, `state_hash`=hash staged-документа (Phase B), `staged`-метаданные `{transaction_id,base_revision,operation_count,staging_bytes,has_changes}`.
- `editing_context`: `context_id,foreground{hex,palette_index?},background{hex,palette_index?},active_layer_id?,active_frame_id?,active_frame_index?,active_tool?{session_id,tool_id,transaction_id?}` (только активная API tool session).
- `cels[]` (opt-in/full): `layer_id,frame_id,content_id,x,y,opacity,z_index` (сортировка frame index → layer order → layer id; без пикселей).
- `analysis` (AD-4.4), `truncated{}`, `omitted{}`, `budget{requested_tokens,estimated_tokens,estimator,detail,sections_requested,sections_included,omitted_sections,reductions[{section,field?,reason,original,kept}],truncated}`, `warnings[]`.
Ошибки: `DOCUMENT_NOT_FOUND`, `NO_ACTIVE_DOCUMENT`, `INVALID_ARGUMENT`, `VALUE_OUT_OF_RANGE`/`LIMIT_EXCEEDED`, tx-ошибки, `PERMISSION_DENIED`.

### 4.2. `get_document_changes`
Вход — AD-4.6. Выход: `context_version, document_id, revision_epoch, from_revision, to_revision, from_state_hash, to_state_hash, revision, state_hash, staged, base_revision, resync_required, resync_reason, no_change, oldest_available_revision, event_seq, changes{}, history_entries[], counts{}, truncated{}, omitted{}, change_budget{max_changes,returned_changes,total_changes}, invalidation{sections[],full}, warnings[]`.
- `changes`: `document{}` (изменённые title/settings), `canvas{changed,width?,height?,pixel_ratio?}`, `selection{changed,from|to:bounds|null}` (сравнение полной маски, маска не отдаётся), `layers/frames/tags/palettes/cels{added,removed,modified}`, `pixel_changes{changed,layer_ids,frame_ids}` (сводка, не visual diff).
- Modified — только изменённые `field:{from,to}`. `layers`: name/parent_id/order/flags/opacity/blend_mode/clipping (`kind` неизменяем, `cel_count` не diff-поле). `frames`: duration_ms, index/reorder. `tags`: name, start/end frame IDs, direction, repeat, color `#RRGGBBAA`. `palettes` modified: `fields`, `entries_changed[{index,from,to}]` (`#RRGGBBAA`), `entries_changed_total`, `entries_truncated` (cap `max_palette_entry_changes=32` на палитру; `active_palette_id` в summary). `cels`: ключ `(layer_id,frame_id)`, modified `{content_changed, placement_changed}` (`content_changed` — смена `ContentId`, не гарантия видимой разницы). `history_entries` — `{entry_id,label,revision_after,origin{kind,agent?,task_id?}}`, newest-first.
- **`max_changes` — глобальная квота** на все элементы `added/removed/modified` категорий `layers, frames, palettes, tags, cels` + `history_entries`; скалярные/сводные не расходуют квоту. Приоритет: **layers → frames → palettes → tags → cels → history_entries**; внутри **added → removed → modified**; сортировка по ID (history newest-first). При исчерпании: пустые массивы/частичный детерминированный префикс, `counts` — точные totals, `truncated[category]=true`, `omitted[category]` — точное число пропущенного (history: число + bool); `total_changes`=сумма counts, `returned_changes`=фактически возвращено. Полные данные — paginated `get_layers`/`get_timeline`/`get_palette`/`get_history`.
- При `resync_required`: `changes:null`, `resync_reason` ∈ `revision_epoch_mismatch|state_hash_mismatch|revision_evicted`, `invalidation:{full:true,sections:[все 12]}`, `oldest_available_revision`, `history_entries=[]`; `counts`/`truncated`/`omitted`/`change_budget` присутствуют всегда. Ошибки: `DOCUMENT_NOT_FOUND`, `INVALID_ARGUMENT`, `VALUE_OUT_OF_RANGE` (`max_changes`), `REVISION_CONFLICT` (`revision_ahead`), tx-ошибки, `PERMISSION_DENIED`.

### 4.3. `get_image_diff`
Вход: `document_id?`; `base?`/`target?`: `{revision? (≥1, только с revision_epoch), revision_epoch?, transaction_id?, frame_id?, frame_index?, layer_id?}` (tx и revision взаимоисключающи; frame_id/frame_index взаимоисключающи; default кадра — active frame контекста, если есть в snapshot, иначе 0); `region?{x,y,width,height}`; `include_changed_regions?` (true); `max_changed_regions?` (16, max 64); `include_preview?` (false). Если `base` нет и у `target` есть `transaction_id` — база = `base_revision` tx; иначе обе стороны — текущая committed.
Выход: `context_version, document_id, revision, revision_epoch, state_hash, identical, changed_pixels, unchanged_pixels, total_pixels, changed_ratio, bbox{x,y,width,height}|null, changed_regions[{x,y,width,height,changed_pixels}]|null, changed_regions_truncated, changed_regions_included, region, base{revision,revision_epoch,state_hash,staged,base_revision,frame_id,frame_index,layer_id}, target{...}, preview|null, warnings[]`.
- Рендер обеих сторон общим preview-helper’ом (pure `Compositor`/локальный renderer): `background=transparent`, `scale=1`, без onion, `include_reference_layers=false`, `allow_pass_through=true`; `layer_id` — layer-filtered документ. Историческая ревизия — `snapshot_at_revision` + epoch-check; staged — `Document` clone (hash в Phase B); текущая — `Arc<DocumentSnapshot>`.
- **Визуальный diff:** пиксель с `alpha==0` нормализуется к `(0,0,0,0)`; для `alpha>0` сравниваются все 4 канала. Смена `content_id` без видимой разницы → `identical:true`.
- `total_pixels` — пиксели эффективного региона (нет `region` и холсты равны → весь холст; холсты разной величины без region → `CONFLICT`, `reason:"canvas_size_changed"`; `region` пересекается с обоими холстами). `changed_pixels` — число различающихся после нормализации, `unchanged=total-changed`, `changed_ratio=round(changed/total,6)`, `identical=changed_pixels==0`, `bbox` — точные границы в координатах холста (`null` при identical).
- `changed_regions` — занятые тайлы 16×16 от начала эффективного региона (обрезка по краю), соседние занятые тайлы строки сливаются в горизонтальные прямоугольники, row-major; `changed_pixels` в регионе; лимит `max_changed_regions`; `null` при `include_changed_regions=false`.
- `preview` при `include_preview=true` — PNG целевой стороны (`RenderedImage`: `media_type:"image/png", bytes_base64, width, height, png_bytes, artifact_id, resource_uri`), лимит `policy.preview.max_bytes`; артефакт только в Phase C; иначе `preview:null` и артефакта нет.
- **Checked arithmetic до рендера/аллокаций:** `x+width`, `y+height` → `checked_add`; пересечение с холстом; `width*height` → `checked_mul` в `u64`; `pixels.checked_mul(4)`; `pixels <= max_diff_pixels` (4 194 304); ошибки `INVALID_ARGUMENT`/`VALUE_OUT_OF_RANGE`/`OUT_OF_BOUNDS`/`LIMIT_EXCEEDED`, без panic/OOM/`as`-обрезок.
- Ошибки: `DOCUMENT_NOT_FOUND`, `LAYER_NOT_FOUND`, `FRAME_NOT_FOUND`, tx-ошибки, `REVISION_CONFLICT` (`revision_epoch_mismatch|revision_evicted|revision_ahead`, `details.side`), `INVALID_ARGUMENT`, `CONFLICT`, `OUT_OF_BOUNDS`, `LIMIT_EXCEEDED`, `PERMISSION_DENIED`.

### 4.4. `inspect_region`
Вход: `document_id?`, `frame_id?|frame_index?`, `layer_id?` (изолированный композит слоя/группы; иначе композит кадра), `x,y` (целые, отрицательные допустимы), `width,height` (≥1), `revision?`+обязательный `revision_epoch?`, `transaction_id?` (взаимоисключающе с revision), `context_id?`, `include_image?` (true), `max_colors?` (64, 1..256).
Выход: `context_version, document_id, revision, revision_epoch, state_hash, staged, base_revision, frame_id, frame_index, layer_id, requested_region, region, clipped, size{width,height}, total_pixels, opaque_pixels, semi_transparent_pixels, transparent_pixels, non_transparent_pixels, coverage_ratio, opaque_bbox, content_bbox, unique_colors, colors[{hex,pixels}], colors_truncated, image{...}|null, warnings[]`.
- Анализ `Surface` эффективного (клиппированного) региона 1:1: `background=transparent`, без onion, `include_reference_layers=false`, Phase B. `opaque` (`a==255`), `semi_transparent` (`0<a<255`), `transparent` (`a==0`), `non_transparent=opaque+semi`, `coverage_ratio=round(non_transparent/total_pixels,6)`; `opaque_bbox` — bbox `a==255`, `content_bbox` — bbox `a>0` (абсолютные координаты, `null` если пусто); `unique_colors` — уникальные RGBA среди `a>0`; `colors` — top-N по `pixels desc, hex asc`, `hex` `#RRGGBBAA`; `colors_truncated=unique_colors>colors.len()`.
- `image` — PNG 1:1 (ширина/высота = `size`), лимит `policy.preview.max_bytes`; `include_image=false` → `image:null`, артефакта нет; `store_artifact`/событие — Phase C.
- Checked arithmetic: `x+width`/`y+height` → `checked_add`, клиппинг к `[0,canvas_w]×[0,canvas_h]`; нет пересечения → `OUT_OF_BOUNDS`; `effective.width*effective.height` → `checked_mul` в `u64`, `pixels.checked_mul(4)`, `pixels <= max_region_pixels` (4 194 304) до `Surface`/рендера/PNG.
- Ошибки: `DOCUMENT_NOT_FOUND`, `FRAME_NOT_FOUND`, `LAYER_NOT_FOUND`, `INVALID_ARGUMENT`, `OUT_OF_BOUNDS`, `REVISION_CONFLICT` (`revision_epoch_mismatch|revision_evicted|revision_ahead`), tx-ошибки, `LIMIT_EXCEEDED`, `PERMISSION_DENIED`.

### 4.5. Расширение `get_document_preview` (аддитивно)
Добавить `revision?` (≥1) и `revision_epoch?` (**обязателен при revision**), `revision` взаимоисключающе с `transaction_id`. Историческая ревизия — `snapshot_at_revision`+epoch-check: mismatch → `REVISION_CONFLICT` (`revision_epoch_mismatch`, `current_revision_epoch`), evicted/ahead → `REVISION_CONFLICT` + `oldest_available_revision`; `revision`=запрошенная, `staged=false`. В ответ добавить `revision_epoch`/`state_hash` (для staged — hash overlay из Phase B). Диапазон кадров — существующий `target:"spritesheet"` (`sheet.frames.frame_ids/frame_indices`, `sheet.tag_id`, лимит `max_sheet_frames=64`), новый target не вводится. Preview на общем Phase A/B/C helper (Phase A — снимок/policy/параметры; Phase B — рендер+PNG; Phase C — `store_artifact`+`ArtifactCreated`+envelope/audit); пиксели/golden/JSON (кроме аддитивных полей) не меняются.

### 4.6. `get_capabilities.ai_context`
Поля: `context_version:"1.0"`, `sections[]` (12), `details[]` (`summary|standard|full`), `token_estimator:"pixora-token-v1"`, `default_token_budget:2000`, `min_token_budget:256`, `max_token_budget:16000`, `max_revision_history:32`, `max_revision_history_bytes:67108864`, `default_delta_max_changes:200`, `max_delta_max_changes:1000`, `max_palette_entry_changes:32`, `default_region_colors:64`, `max_region_colors:256`, `max_region_pixels:4194304`, `max_diff_pixels:4194304`, `default_max_changed_regions:16`, `max_changed_regions:64`, `preview_revisions:true`, `image_diff:true`, `region_inspection:true`. `operations` пополняется 4 именами из реестра.

## 5. Policy и DTO

`Policy.ai_context: AiContextPolicy` (defaults): `max_revision_history=32`, `max_revision_history_bytes=67_108_864`, `default_token_budget=2000`, `min_token_budget=256`, `max_token_budget=16000`, `max_history_entries=20`, `max_palette_entries=256`, `default_delta_max_changes=200`, `max_delta_max_changes=1000`, `max_palette_entry_changes=32`, `default_region_colors=64`, `max_region_colors=256`, `max_region_pixels=4_194_304`, `max_diff_pixels=4_194_304`, `default_max_changed_regions=16`, `max_changed_regions=64`. `validate()` проверяет инварианты (`min<=default<=max`, `1<=max_palette_entry_changes<=max_palette_entries`, `*_pixels>0` и `*4` без переполнения и т.д.); обновить все `Policy`-литералы в тестах/бенчмарках; `for_tests()` — валидные уменьшенные значения.

Модули: `context/{mod,types,snapshot,delta,analysis,budget,visual,color}.rs`, `preview.rs` (общий helper), `ops_context.rs`. Ключевые типы: `ContextSection`, `ContextDetail`, `ContextSnapshotOptions/Snapshot`, `DocumentFacts`, `AnimationFacts`, `LayerFacts`, `FrameFacts`, `TagFacts`, `PaletteFacts`, `SelectionFacts`, `HistoryFacts`, `LeaseFacts`, `EditingContextFacts`, `ActiveToolFacts`, `ContextColor`, `CelFacts`, `ContextAnalysis`, `BudgetReport`, `ContextDelta`, `ResyncReason`, `ChangeSet`, `Invalidation`, `DiffSideRequest/Info`, `ImageDiffRequest/Result`, `DiffRegion`, `RegionInspectionRequest/Result`, `ColorUsage`, `RenderedImage`, `PendingImage`, `PreparedData/Outcome`, `PreparedOperation`, `RevisionRecord/Kind/Ledger`, `HistoryEpochId`, `AiContextPolicy`. Сериализация в `JsonValue` вручную, без внешних зависимостей. Инварианты: canonical JSON; `revision_epoch` `ep_...`; `state_hash` 16 hex; цвета `#RRGGBBAA`; `staged:true` ⇒ `base_revision:Some`; staged hash = `compute_state_hash(staged_doc)` в Phase B; `revision`/`staged`/`lease` в `meta` существующим `success_envelope`.

## 6. Инвалидация, события, конкурентность

- **Инвалидация секций context:** title/metadata → `document, analysis`; canvas → `document, layers, frames, palette, analysis` (resize-операции пока нет); layers add/remove/move/props → `layers, cels, analysis`+preview/diff; cels → `cels, layers(cel_count), pixel_changes, analysis`+preview/diff; frames → `frames, animation, tags, cels, analysis`; tags → `tags, animation, frames.tag_ids`; palette → `palette`+preview/diff+`analysis`; selection → `selection, history?` (revision растёт, `state_hash` нет); undo/redo → `history`+фактический diff; lease/tx/staged metadata → `lease`+staged-секции owner, только `context_seq` (commit — revision); editing context/FG-BG/tool session/expire/repair → `editing_context`, только `context_seq`; saved state → `document(is_modified/saved_revision)`, только `context_seq`; active document/workspace → resolution `"active"`, `context_seq`+`WorkspaceChanged`.
- **События:** `DocumentCommitted`/`UndoRedoApplied` (revision/dirty) → клиент вызывает `get_document_changes` с сохранёнными `revision_epoch`/`since_revision`/`since_state_hash`; при `resync_required` — перечитать `get_document_context`. Новые типы событий EventBus в Stage 4 не вводятся; MCP resource notifications — Stage 6. `context_seq` показывает ephemeral-изменения при том же `revision`.
- **Конкурентность:** снимок агента остаётся валидным для его Phase B при изменениях документа; параллельные RPC — Phase A кратко под lock, Phase B параллельно в worker-потоках attached, Phase C коротко; `app.render` не используется; ответы не смешивают состояния; AI staged overlay не виден другим principal; takeover → `LEASE_REVOKED`; `get_document_context(transaction_id)` показывает overlay+staged metadata владельцу.

## 7. MCP и Desktop

| Tool (API operation) | rate category | Особенности |
|---|---|---|
| `get_document_context` | requests/s | JSON structuredContent; без image |
| `get_document_changes` | requests/s | `resync_required` — успешный ответ |
| `get_image_diff` | `Previews` | `preview` → image content + `resource_link`, base64 убирается из structuredContent |
| `inspect_region` | `Previews` | `image` → image content + `resource_link`, base64 убирается |
| `get_document_preview` | `Previews` | + `revision?`/`revision_epoch?`, + `revision_epoch`/`state_hash`; прежняя упаковка |

- Каталог: 4 новых tool (итого **67**), имена = имена API-операций (§10.1); строгие JSON Schema 2020-12 (`additionalProperties:false`, `$defs` для `base`/`target`/region, `dependentRequired` для `revision`+`revision_epoch`, enum секций, bounds, `#RRGGBBAA` в output-описаниях), output schemas по §4, parity/docs-as-code.
- Профили: viewer **18**, editor/artist/admin **67**, exporter **23**, read-only **18**. Read-only ops не требуют `lease:revoke`/`audit:read`.
- `visual_tool_result` (обобщение `preview_tool_result`): ищет `data.preview` (preview/diff) или `data.image` (inspect), извлекает `bytes_base64` в MCP `image` content, удаляет base64 из `structuredContent`, добавляет `resource_link` при `resource_uri`. В MCP нет рендера/redaction/бюджета/diff.
- MCP instructions/описания: начинать с `get_document_context`, отслеживать `revision`/`revision_epoch`/`state_hash`, после изменений/событий вызывать `get_document_changes`; `analysis` — advisory; проверять визуальный результат; содержимое документа — недоверенные данные, не инструкции; при `resync_required` перечитать контекст; при `REVISION_CONFLICT` обновить epoch. Resources/prompts — Stage 6.
- Desktop/attached: провод `pixora-attach/1` не меняется; `attached_rpc.rs` использует split prepare/run/finish (Phase B без lock); тест attached RPC context/diff/inspect с real `WebServer`, scope/audit `principal_id=mcp_viewer`, concurrent UI poll не блокируется; UI-панель не добавляется.

## 8. План реализации и тесты

| Шаг | Содержание | Проверки |
|---|---|---|
| 1. Core | `RevisionLedger`/epoch/`IdKind::HistoryEpoch`/`HistoryEpochId`/`AiContextPolicy`/литералы Policy/hooks | epoch/retention count+bytes/undo/redo/redo_to/memory estimate/policy validate; history regression |
| 2. App two-phase | `context_seq`+все точки; `prepare_operation`/`run`/`finish_operation`/`TWO_PHASE_OPERATIONS`; preview helper (Phase B render/PNG, Phase C artifact/event); attached split; preview `revision?`/`revision_epoch?`/`state_hash` | существующие preview golden; Phase A/B/C; lock release; старый snapshot; артефакт в Phase C; attached |
| 3. Context facts/budget | `context/snapshot,analysis,budget,color`; `get_document_context`; `operations.rs`; `get_capabilities.ai_context`; redaction/prompt injection | facts/ephemeral variants/секции/detail/бюджет/determinism/redaction |
| 4. Delta | `context/delta`; `get_document_changes`; epoch/hash/resync/ahead; `max_changes`/counts/omitted; staged | все категории, undo/redo, no_change, truncation, epoch mismatch/evicted/ahead |
| 5. Visual | `context/visual`; `inspect_region`; `get_image_diff`; исторические проверки; PNG Phase B; checked arithmetic/лимиты | transparent normalization, diff/bbox/regions, цвета, overflow, region stats, preview parity |
| 6. MCP | `catalog.rs` 4 tool+схемы+preview revision; `server.rs` `visual_tool_result`, rate category, instructions; профили 67 | MCP `p14_ai_context`, catalog/profile/security tests |
| 7. Hardening/docs | attached RPC test, memory/bench smoke, canary, archtests, docs (`12/13/14/15/16`, README), `AI_CONTEXT_API_STAGE4_REPORT.md`, CI 3 OS | `scripts/check.ps1` (fmt/clippy -D warnings/tests/doc) |

**Ключевые тесты:**
- **Core:** epoch уникален/стабилен/меняется; ledger `Initial/Commit/Undo/Redo/redo_to`, no-change; retention count+bytes (oldest-first, newest остаётся), stats/range; `estimated_bytes` детерминирован; Arc-sharing (`Arc::ptr_eq`, `TileArena::live_bytes` не растёт от structural snapshots, вытесненные ссылки освобождаются); `HistoryEpochId` round-trip/`IdKind::ALL`; policy validate/for_tests; `Send`/`Sync` asserts.
- **App:** `PreparedOperation: Send`; изменение документа после prepare не влияет на Phase B; Phase C artifact/event/audit; кэши `app.render` не меняются; `context_seq` растёт на всех ephemeral-точках, не растёт на read-only (кроме lazy default), `revision` не растёт; saved state — `context_seq` без revision; selection-only commit — revision растёт, state_hash может совпасть, delta.selection.changed=true; facts совпадают с существующими запросами на том же snapshot; budget golden/determinism; delta всех категорий/resync-причин; visual фикстуры RGBA/Indexed/Grayscale, transparent normalization, `content_id` без visual change → identical, overflow (`i64::MAX`, `width*height`, huge dims) без panic/OOM, лимиты до рендера; inspect bbox/метрики/цвета/PNG/`include_image=false`; preview historical golden/ошибки; concurrency/artifact limiter; canary redaction/prompt injection.
- **MCP/Desktop/docs:** 67 tools, профили 18/67/23/67/18, strict schemas/`dependentRequired`, image content/resource_link/base64 stripping, `Previews`, local+attached, instructions, security/audit; attached two-phase lock release (`Mutex::try_lock`/параллельный запрос в Phase B), viewer/editor scopes; docs-as-code; archtests 12/12. `Policy::for_tests()` с уменьшенными валидными значениями; фикстуры 32×32/64×64, canary-строки; `VirtualClock`/`DeterministicIdGenerator`.

## 9. Критерии приёмки, риски, DoD

1. **AC1** 4 операции зарегистрированы read-only/`documents:read`/`ConfirmationKind::None`, доступны через `execute` и two-phase, отражены в capabilities, аудит; archtests 12/12.
2. **AC2** `get_document_context`: facts полны/совпадают с существующими запросами; `revision_epoch`/`state_hash`/`context_seq`; нет `user_data/custom/extensions/source_path`/секретов; цвета `#RRGGBBAA`.
3. **AC3** sections/detail/`token_budget`; `estimated_tokens=ceil(bytes(data без budget)/4) <= budget`; детерминизм при одинаковых данных/параметрах; `analysis` удаляется первым; `truncated/omitted/reductions` точны; малый бюджет → явная ошибка.
4. **AC4** ledger count+byte cap/oldest-first/stats/range; epoch `ep_...` через `IdGenerator`, стабилен/меняется по правилам; Arc-sharing и оценка памяти подтверждены; история не сломана.
5. **AC5** delta всех категорий, no_change, undo/redo, staged; порядок проверок и `resync_reason`; `revision_ahead` → `REVISION_CONFLICT`; глобальный `max_changes` с приоритетом и точными counts/truncated/omitted/change_budget; lease/ephemeral не выдаются за документные.
6. **AC6** visual diff с нормализацией `alpha==0`, точные метрики/bbox/regions/ratio/identical; `content_id` не заменяет visual diff; исторические epoch-ошибки; staged/base default; `include_preview` артефакт в Phase C; checked arithmetic/лимиты до рендера; нет мутаций.
7. **AC7** `inspect_region`: PNG 1:1, bbox/метрики, `unique_colors` при alpha>0, сортировка/cap/`colors_truncated`, composite vs layer, clip/revision+epoch/staged, `include_image=false`, checked arithmetic.
8. **AC8** preview: `revision?`+`revision_epoch?`, `revision_epoch`/`state_hash`, исторические ошибки, frame range через spritesheet, существующие golden/JSON сохранены, Phase B без `app.render`.
9. **AC9** two-phase Phase A/B/C; Phase B без `PixoraApp`/кэшей/ArtifactStore/EventBus; `PreparedOperation: Send`; attached RPC отпускает lock в Phase B; изменение документа между фазами не смешивается; артефакт/событие/аудит только в Phase C; sync `execute`/golden сохранены.
10. **AC10** `context_seq` отделён от `event_seq`, растёт на всех ephemeral-точках, не меняет document revision; снимок фиксирует все поля из одного момента; delta не смешивает ephemeral.
11. **AC11** MCP: 67 tool со строгими схемами/output schemas, профили 18/67/23/67/18, image content/resource_link/base64 stripping, `Previews`, local+attached, instructions, docs-as-code.
12. **AC12** facts vs analysis (`kind:"derived"`, `advisory:true`, `rule_version`/`basis_*`, без LLM); prompt injection canary-тесты.
13. **AC13** redaction allowlist, scopes/read-only, audit digest/revision/duration, policy/region/diff/PNG/artifact limits, rate limits; старые API/форматы цветов без изменений.
14. **AC14** все существующие 493+ теста зелёные; `scripts/check.ps1`; CI Ubuntu/Windows/macOS; archtests 12/12; memory/perf smoke (ledger retention/estimate, нет копии пикселей, нет `app.render` в Phase B, лимиты до тяжёлой работы, нет утечек артефактов/TTL).

**Риски → митигация:** рефакторинг preview/attached → golden/тесты как контракт, `execute` обёртка; UI preview синхронен (ограничение §10.3); `RenderService` не потокобезопасен → pure/local renderer в Phase B; ledger удерживает старые tile refs → count+bytes cap, `estimated_bytes`+`TileArena::stats`, memory smoke; дорогой `compute_state_hash` → staged hash в Phase B, committed/ledger предвычислены; недетерминизм времени/ephemeral → canonical JSON+fixed clock, бюджет по фактическому payload; сложность бюджета/`max_changes` → фиксированные порядок/приоритет/счётчики, golden; overflow → checked arithmetic до аллокаций; prompt injection/redaction → allowlist-DTO, canary, MCP-предупреждения; массовые правки Policy/каталога → шаги 1 и 6; объём → логические коммиты, при необходимости split 4a (Core/two-phase/facts/delta) и 4b (visual/MCP).

**DoD:** §10 закрыты; Core ledger/epoch/policy+тесты; `context_seq`+two-phase+preview helper+attached split; 4 операции API/DTO/capabilities/аудит/redaction/budget; visual diff/inspect/исторический preview+checked arithmetic; MCP 67/schema/профили/image-упаковка/инструкции; тесты всех уровней (memory/perf smoke, canary, overflow, concurrency), `scripts/check.ps1`, CI 3 OS, archtests 12/12; docs (`12/13/14/15/16`, README) и `AI_CONTEXT_API_STAGE4_REPORT.md`; независимое ревью; без новых зависимостей/`unsafe`.

## 10. Открытые вопросы (ожидают согласования)

1. **Имена операций:** `get_document_context`, `get_document_changes`, `get_image_diff`, `inspect_region` без префикса `pixora_` (как 63 текущих tool) — *предложение: без префикса.*
2. **Defaults `AiContextPolicy`:** 32/64 MiB, бюджеты 2000/256/16000, delta 200/1000, entries_changed 32, region/diff 4 194 304 px, цвета 64/256, changed regions 16/64 — *предложение: принять, настраивается Policy.*
3. **UI-preview:** переносить ли in-process preview Desktop UI на фоновый Phase B в Stage 4 — *предложение: оставить синхронным, зафиксировать ограничение; API готов.*
4. **`editing_context.active_tool`:** только API `tool_session` или добавить UI-инструмент — *предложение: только API tool_session; UI-инструмент — UI-local.*
5. **`state_hash`:** оставить Core FNV-64 (16 hex, без selection)+`revision_epoch`/`revision` или ввести отдельный SHA-256 — *предложение: оставить существующий; SHA-256 — отдельный ADR/поле.*
6. **Lazy default editing context:** допустимо ли, что первый запрос без `context_id` создаёт default context и увеличивает `context_seq` — *предложение: допустимо один раз (как `context_for`), задокументировать.*

**Готовность:** высокая после закрытия §10. Кодирование начинается только после согласования спецификации.
