# План этапа P3 — Application API · headless tools

- **Дата:** 19.12.2026
- **Статус:** завершён (задачи P3-01…P3-10 закрыты; отчёт — [`P3_CORE_REPORT.md`](P3_CORE_REPORT.md))
- **Основание:** [`../Architecture/21_DEVELOPMENT_ROADMAP.md`](../Architecture/21_DEVELOPMENT_ROADMAP.md) (§P3), `12_APPLICATION_API.md`, `07_TOOL_ENGINE.md`, ADR-0005, ADR-0009, ADR-0012, ADR-0015
- **Предусловие:** P2 завершён (см. [`P2_CORE_REPORT.md`](P2_CORE_REPORT.md))
- **Итог:** фактические контракты и отклонения от черновых формулировок плана — в [`P3_CORE_REPORT.md`](P3_CORE_REPORT.md) §5 и [`IADR-0004`](adr/IADR-0004-p3-application-api-decisions.md).

---

## 1. Цель и границы этапа

**Цель:** собрать `PixoraApp` — единый публичный API приложения (Command/Query/Preview/Subscription/Task/Workspace) и headless-инструменты (программные примитивы 12 инструментов, геометрия/ink/brush, интерактивные сессии) без UI, MCP-адаптера и полноценных файловых форматов.

**Входит в P3:**

- новый workspace-крейт `pixora-app` (Application layer) с `PixoraApp::execute(operation, params, &CallOptions) -> JsonValue`, `ResultEnvelope`/`ErrorEnvelope`, idempotency store, optimistic `expected_revision`, scopes/principal, контекстами, аудитом, `Artifact Store` в памяти и in-memory `TaskJournal`.
- `TransactionManager` поверх `HistoryEngine`/`TransactionScope`: один активный lease на документ, `begin/commit/rollback/renew/status/revoke_write_lease`, TTL/renew-on-use/max lifetime, ленивое истечение (housekeeping), идемпотентные commit/rollback, конфликты владельца/других писателей.
- мутации документа/слоёв/кадров/тегов/палитр/рисования/выделения/истории — только через `DocumentMutator`; auto-transaction для одиночных операций и явная транзакция для staged-сценариев; `apply_operations` (атомарный план и `atomic=false`, `background=true`-заготовка).
- `core/tools`: `ToolGeometry`, `Ink`/`Brush`/`BrushShape`, `ToolRegistry`/`ToolDescriptor` (JSON Schema), `ToolSession`/`PointerEvent`/`ToolPreview`/`ToolChangeSet`; API-уровень интерактивных сессий инструментов и паритет с программными примитивами.
- Query/Read: документ, структура, холст, слои, пиксель, выделение, timeline/анимация, кадр, палитры, артефакты; курсорная пагинация; чтение staged-состояния владельцем транзакции.
- Preview/Render: детерминированный PNG-энкодер (RGBA8, stored DEFLATE) в `pixora-app`; превью document/frame/layer/region/spritesheet с `scale`/лимитами/даунскейлом (`effective_scale`, `truncated`), фоном checker в итоговых координатах, onion skin и staged-preview внутри транзакции; сохранение PNG в Artifact Store.
- Subscription: in-process event bus с ограниченным журналом, `subscribe/unsubscribe/poll_events`, фильтры, `seq`, `resync_required`, события `dirty`/транзакций/задач/артефактов; аудит-журнал.
- Headless-драйвер для интеграционных тестов (in-process вызовы API в `crates/pixora-app/tests/common`), golden-тесты инструментов, parity-тесты API ↔ интерактивные сессии, property-проверки геометрии/форматов, smoke-бенчмарки B4/B6 (ignored).

**Не входит в P3:**

- MCP-адаптер/JSON-RPC/stdio/HTTP — P4/P7;
- полноценный Tool Engine с rich pointer preview, модификаторами/давлением/кистями всех форм в API — P5;
- `PlaybackPlanner`/`PlaybackSession`, UI playback, полный onion/анимационный UI — P5;
- preview-кэш, `get_render_tiles`, оптимизации CPU-рендера — P5;
- файловые форматы `.pixora`/PNG-декодер/ASE/GIF, `open_document/save_document/export_*`, path restrictions и реальные roots — P6;
- Desktop UI — P8; rate limiting/hardening/release — P9.

---

## 2. Задачи

### P3-01. Крейт `pixora-app`, `execute`, envelopes, idempotency, scopes, contexts, аудит

- `PixoraApp::{new, with_ports, with_event_log_capacity, execute, policy, tools, now_ms, audit_records}`; `CallOptions { principal, transaction_id, expected_revision, idempotency_key, context_id, origin, timeout_ms }`; `Principal` (`ui|mcp|read_only_mcp|system`) и scopes (`documents:read/create/write`, `export`, `lease:revoke`).
- `ResultEnvelope`/`ErrorEnvelope`: `ok`, `data`/`error`, `meta` (`api_version`, `request_id`, поднятые поля: `document_id`, `revision`, `base_revision`, `transaction_id`, `undo_entry_id`, `task_id`, `no_change`, `lease`, `staged`, `warnings`); для `apply_operations` — `operation_index`, `completed_count`, `rolled_back`, `conflicting_transaction_id` в `error`/`details`.
- Idempotency: ключ `(principal, operation, document_key, idempotency_key)`; FNV-1a 64-дайджест канонических параметров/опций; повтор с тем же ключом и параметрами возвращает сохранённый `ResultEnvelope`; другой параметр → `IDEMPOTENCY_CONFLICT`; окно — `Policy.idempotency.window_ms`; ошибки не кешируются.
- Editing contexts: lazy default-контекст на `(principal, document)`, явные `create/get/update_context`, TTL, лимит `Policy.context.max_per_document`, приватность principal’а; `set_foreground_color`/`set_background_color`; нормализация цветов под color mode (RGBA/Grayscale/Indexed).
- Аудит: запись на каждый `execute` (seq, timestamp, principal, operation, request_id, outcome, error_code, document/transaction/task id), `get_audit_log` с limit/offset; не-UI/system видят только свои записи.

### P3-02. Документ, workspace, окружение и базовые запросы

- `create_document` (RGBA/Indexed/Grayscale, canvas, pixel_ratio, duration_ms, name, background transparent/color, initial_palette; для Indexed — палитра по умолчанию из 16 цветов), `close_document` (discard/save-заготовка, каскад контекстов/артефактов/сессий), `get_workspace_state`, `set_active_document`, `list_roots` (пустая заготовка), `get_capabilities`.
- Query/Read: `get_document_info`, `get_document_structure` (секции, `truncated`, курсор `cs:<revision>:<offset>`), `get_canvas_info`, `get_layers` (`l:<offset>`), `get_layer_info` (`li:<offset>`), `get_pixel` (staged), `get_selection` (опционально bitmask base64), `get_timeline`, `get_animation_info`, `get_frame_info`, `get_palette(s)`, `get_artifact`/`list_artifacts` (`o:<offset>`) и `delete_artifact`.

### P3-03. `TransactionManager`: lease, TTL, renew, revoke, статус

- Явная транзакция — единственный владелец write-lease документа; owner/foreign различаются кодами `TRANSACTION_ACTIVE`/`WRITE_LEASE_HELD` (retryable, `details.holder`, `conflicting_transaction_id`).
- `begin_transaction` (`label`, `ttl_ms` в `Policy.transactions.min..max`, `renew_on_use`, `expected_revision`), `renew_transaction`, `get_transaction_status` (staged-детали только владельцу), `commit_transaction` (идемпотентный повтор для committed, `no_change`, одна запись Undo, expected_revision/base_revision), `rollback_transaction` (идемпотентный для rolled_back/expired), `revoke_write_lease` (scope `lease:revoke`, события revoke/rollback/lease change).
- TTL: `renew_on_use` продлевает аренду при staged-операциях до `created_at + max_lifetime`; housekeeping перед каждым `execute` истекает просроченные транзакции/контексты/артефакты/задачи; `undo`/`redo` запрещены при активной явной транзакции.
- Staged-чтение: query/preview с `transaction_id` владельца читают overlay (read-your-writes), другие принципалы получают `TRANSACTION_NOT_OWNER`; mainline не меняется до commit; откат освобождает lease и overlay.

### P3-04. Мутации: слои, рисование, выделение, анимация, палитра

- Все мутации — через `mutations::apply(&OpEnv, &mut DocumentMutator, op, params)`; окружение `OpEnv` (Policy, IdGenerator, principal kind, context); auto-transaction на вызов (lease на время вызова, одна запись Undo) либо staged-режим с `transaction_id`.
- Слои: `create_layer` (image/group/reference; parent/index/after_layer_id, order, flags, opacity, blend_mode, clipping), `delete_layer` (подтверждение через `confirm` при `ConfirmationPolicy != Disabled`, защита background/locked/last, удаление поддерева), `rename_layer`, `move_layer` (parent/anchor/index, cycle/clipping/background-инварианты), `set_layer_visibility/opacity/blend_mode/properties` (`locked`, `continuous`, `collapsed`, `clipping`, `user_data`; unlock только UI/system).
- Рисование: `draw_pixel`, `draw_line`, `draw_rectangle`, `draw_ellipse`, `draw_polygon`, `draw_polyline`, `fill_area`, `erase_area`, `move_layer_content`, `move_selection`, `delete_selection_content`, `sample_color`; поддержка RGBA8/Indexed8/Gray8A, background-слоя, `Ink::Normal|Copy`, `opacity`, `clip_to_selection`, `pixel_perfect`, tolerance/connectivity/`source` для заливок, `cel`-тримминг и удаление пустого cel’а.
- Выделение: `create_selection` (rectangle/ellipse/polygon/all/color_range, операции replace/add/subtract/intersect), `clear_selection`, `invert_selection`; `mask_revision`, `bounds`, `changed_region`, `NO_SELECTION`.
- Анимация: `create_frame`, `duplicate_frame` (auto/copy/link, include_in_tags, duration), `delete_frame` (confirm, перенос палитр удалённого кадра на ближайший свободный кадр, предупреждения `TAG_REMOVED`), `reorder_frames` (`normalize_tags`), `set_frame_duration(s)`, теги `create/update/delete_animation_tag` (forward/reverse/ping_pong/ping_pong_reverse, repeat, color, user_data).
- Палитры: `create_palette` (entries/transparent_index/name, activate), `add/remove/set_palette_color`, `set_palette`, `set_palette_transparent_index`; indexed-ограничения (append/remove-last-only, неизменное число записей при замене → `PALETTE_INDEX_REMAP_REQUIRED`).

### P3-05. `core/tools`: геометрия, ink/brush, реестр, сессии; доработки ядра

- `core::tools::geometry`: `PixelRun`, `line_points` (Bresenham, симметричный по перестановке концов), `pixel_perfect_filter` (инкрементальное удаление L-углов), `rect_runs` (толщина внутрь), `ellipse_runs` (целочисленный implicit-тест, внутренний контур), `polygon_runs` (even-odd scanline / brush-outline), `pixels_to_runs`, `brush_runs`, `flood_fill_mask` (4/8-связность или глобально, `allowed`-маска).
- `core::tools::ink`: `Ink::{Normal, Copy}`, `BrushShape::{Square, Circle, Pixel}`, `Brush` (`MAX_BRUSH_SIZE = 64`, детерминированные `stamp_offsets`), `paint_value`, `erase_value`, tolerance-функции.
- `core::tools::registry`: `ToolRegistry::builtin()` (12 обязательных инструментов, `catalog_version = "1.0"`), `ToolDescriptor` с JSON-schema-подобным описанием, `register` (расширяемость), `to_json`.
- `core::tools::session`: `ToolSession` (`Idle/Active/Committed/Cancelled/Failed`), `PointerEvent(Kind)`, `ToolPreview`, `ToolChangeSet`, `ViewIntent`; валидация давления `0..=1`.
- Ядро: `DocumentMutator::set_cel_content_with_delta` (замена контента существующего cel’а с `PixelContentDelta` + `SetCelContent`), `JsonValue::{as_object_mut, contains_key, as_f64}`, `From<usize> for JsonValue`.

### P3-06. `apply_operations`, `TaskJournal` и фоновый режим-заготовка

- `apply_operations`: только мутирующие операции, лимит `Policy.limits.max_plan_operations`, запрет вложенных `document_id/transaction_id/expected_revision/idempotency_key/context_id` в `params`, пустой план → `INVALID_ARGUMENT`.
- `atomic=true` (по умолчанию): собственный scope + один commit (одна запись Undo); ошибка → полный откат, `OUT_OF_BOUNDS`-подобная ошибка с `operation_index`, `completed_count`, `rolled_back: true`, `details.op/document_id`; присоединение к явной транзакции — без commit, ошибка плана откатывает всю транзакцию (lease освобождён, `TransactionRolledBack(reason=plan_failed)`).
- `atomic=false`: запрещён с `transaction_id`; каждая операция — отдельная auto-transaction (свои revision/Undo); `stop_on_error` (default true); частичные результаты `[ {index, op, ok, revision?, data?, error?} ]`.
- `background=true` (in-process baseline): план выполняется синхронно, создаётся `TaskRecord` (`task_...`, `status: completed|failed`, `result`/`error`), события `TaskCompleted`; `get_task_status(include_result)`, `list_tasks` (`o:<offset>`), `cancel_task` (только незавершённые `cancellable`); `Policy.tasks.ttl_ms`.

### P3-07. Preview/Render API, PNG-энкодер, Artifact Store

- `get_document_preview`/`render_preview`: targets `document|frame|layer|region|spritesheet`; `scale` 1..=16, `max_width/max_height` в `Policy.preview.min_side..max_side_limit` (дефолт `default_max_side`), nearest-neighbor up/downscale, `effective_scale`, `truncated`, `source_size`, `rendered_region`, `staged`.
- Фон `transparent|checker|#RRGGBB[AA]`: checker 8×8 в итоговых координатах; PNG-байты детерминированы (RGBA8 color type 6, stored DEFLATE, канонические CRC32/Adler32), base64 + `png_bytes`; лимит `Policy.preview.max_bytes` (даунскейл ×2 до влезания, иначе `LIMIT_EXCEEDED` при 1×1).
- Layer-превью рендерит поддерево слоя с принудительной видимостью корня; region клиппируется к холсту (`OUT_OF_BOUNDS` при отсутствии пересечения); staged-preview читает overlay владельца `transaction_id`.
- Spritesheet: `horizontal|vertical|columns|rows`, `columns/rows`, `border_padding/shape_padding/inner_padding`, `extrude`, `ignore_empty`, `frame_ids|frame_indices|tag_id`, лимиты `max_sheet_frames`/`sheet_max_pixels`; `trim`/`power_of_two` → `UNSUPPORTED_PARAMETER` (P5), `use_tag_repeat` зарезервирован.
- Onion skin в preview: `type merge|red_blue_tint`, `position behind|in_front`, `prev/next` 0..=8, `opacity_base/step`, `loop_tag`, `tag_id`, `current_layer_only` (только `target=layer`, scope layer = запрошенный слой), лимит `max_onion_ghosts`; на spritesheet запрещён.
- Artifact Store: in-memory `Artifact` (`art_...`, owner, document_id, media_type `image/png`, bytes, width/height, TTL `Policy.artifacts.ttl_ms`), общий лимит `Policy.artifacts.max_total_bytes`; `get_artifact` (`include_bytes`, `max_bytes`), `list_artifacts`, `delete_artifact` (scope `export`, owner/admin); событие `ArtifactCreated`.

### P3-08. События/подписки, интерактивные сессии инструментов

- EventBus: ограниченный журнал (`PixoraApp::with_event_log_capacity`, по умолчанию 4096), `seq` с 1, `subscribe` (без cursor — только будущие события), `unsubscribe`, `poll_events` (limit), фильтры `document_ids/event_types/include_tasks/include_workspace/include_previews`; при вытеснении курсора — `resync_required: true` и `events: []`.
- События: `DocumentCreated/Closed/Committed`, `UndoRedoApplied`, `TransactionStarted/Staged/Committed/RolledBack/Expired`, `TransactionLeaseRevoked`, `DocumentLeaseChanged`, `WorkspaceChanged`, `TaskCompleted`, `ArtifactCreated`; `dirty` в `DocumentCommitted`/`UndoRedoApplied`.
- Tool sessions API: `begin_tool_session`/`tool_pointer`/`tool_end`/`tool_cancel` (`session_id = sess_...`); мутирующие инструменты открывают собственную явную транзакцию (lease), read-only (`zoom`, `eyedropper`) — без lease; `tool_end` транслирует жест в примитивы (`pencil`→`draw_pixel`/`draw_polyline`, `eraser`→`erase_area`, `line`→`draw_line`, `rectangle/filled_rectangle`→`draw_rectangle`, `ellipse/filled_ellipse`→`draw_ellipse`, `paint_bucket`→`fill_area`, `move`→`move_layer_content`/`move_selection`, `selection`→`create_selection`); `zoom` → `ViewIntent`, `eyedropper` → `sample_color`; отмена/ошибка/истечение TTL откатывают транзакцию; паритет с прямыми примитивами.

### P3-09. Тесты, golden-эталоны, parity/property, бенчмарки, archtests

- `tests/p3_api.rs`: headless-сценарий (документ → фигуры/слои → кадры → теги/длительности → preview → undo/redo) + транзакции/lease/TTL/idempotency/revoke + `apply_operations` (atomic/partial/background) + preview/limits/layers/artifacts + queries/selection/contexts/close + события/фильтры/resync/audit.
- `tests/p3_tools.rs`: реестр/геометрия, property-инварианты геометрии и API pixel round-trip, RGBA-примитивы/ошибки, Indexed/Grayscale/background, fill/erase/selection/move/eyedropper, интерактивные сессии (parity через PNG и lifecycle/отмена/TTL), композитный план `apply_operations`.
- `tests/p3_tool_goldens.rs` + `tests/goldens/p3_*.png` (5 golden): RGBA-примитивы, Indexed-палитра, Grayscale, spritesheet кадров + сессии, RGBA tool sessions.
- `tests/p3_benchmarks.rs` (ignored): B4 auto-tx `draw_pixel`/`draw_line` 64×64; B6 `apply_operations` на 100/500/1000/2000 операций и `background=true` на 500.
- Archtests: `pixora-app` в обязательных крейтах; проверка зависимостей `pixora-app` (normal — только `pixora-core`, dev — только `pixora-testkit`, без внешних), запрет упоминаний адаптеров/сети в `crates/pixora-app/src`.

### P3-10. Интеграция, проверки, отчёт P3, README

- `fmt`/`clippy -D warnings`/`test --workspace --all-targets --locked`/`doc --no-deps --locked`/`scripts/check.ps1` зелёные.
- `Documentation/Implementation/P3_PLAN.md`, `P3_CORE_REPORT.md`, `adr/IADR-0004-p3-application-api-decisions.md`, обновление `Documentation/Implementation/README.md` и корневого `README.md`.

---

## 3. DoD P3

1. Headless-сценарий «создать документ → нарисовать фигуры/слои → создать/дублировать кадры → теги/длительности → preview → undo/redo → commit/rollback транзакций» проходит через `PixoraApp::execute` (тест `p3_api.rs`).
2. Golden-тесты инструментов (5 PNG-эталонов) и parity прямых API-примитивов с интерактивными сессиями; property/format-тесты геометрии и цветовых режимов зелёные.
3. Тесты lease/TTL/idempotency/revoke/конфликтов версий/ревокации зелёные; события/`dirty` согласованы с контрактом `12_APPLICATION_API.md`.
4. `apply_operations`: атомарный откат с `operation_index`/`completed_count`/`rolled_back`, `atomic=false` с частичными результатами, запреты вложенных control-параметров, `background=true` с `TaskJournal`.
5. Preview: PNG-байты детерминированы; лимиты/даунскейл (`effective_scale`, `truncated`) работают; staged-preview в транзакции; layer/region/spritesheet/onion; артефакты с TTL/лимитом.
6. Все заявленные операции (`12` §6) покрыты интеграционными тестами; коды ошибок соответствуют каталогу.
7. `pixora-app` — только Application layer (зависит только от `pixora-core`; dev — `pixora-testkit`), без внешних зависимостей и `unsafe`; `pixora-core` остаётся dependency-free; archtests зелёные (7/7).
8. `fmt`/`clippy`/`test`/`doc` зелёные; отчёт P3 и IADR-0004 заполнены; README/индекс обновлены.

---

## 4. Риски и меры

| Риск | Влияние | Мера |
|---|---|---|
| Нестабильность DTO до MCP | Переделка адаптера в P4 | Ранние интеграционные тесты API и единый `execute`/envelope; DTO зафиксированы в IADR-0004 |
| Расползание объёма API | Сроки, неполное покрытие | Строго по `12_APPLICATION_API.md`; всё лишнее (форматы, UI, MCP, playback) — P4+ |
| Сложность lease/TTL/idempotency | Потеря lease, двойные коммиты | Явная модель состояний `TxState`, housekeeping, тесты TTL/revoke/идемпотентных повторов |
| Производительность primitive-рисования | B6 суперлинеен на больших планах | Замеры B4/B6, фиксация ограничений в отчёте; оптимизация (инкрементальный редактор/дельты) — P5 |
| Некорректный preview (лимиты/масштаб/фон) | Неверные golden/лимиты | Детерминированный PNG-энкодер, golden PNG, тесты `effective_scale`/`truncated`/staged |
| Утечки/разрастание состояния | Память, приватность | TTL артефактов/контекстов/задач, лимит Artifact Store, приватность контекстов/подписок/задач/артефактов |
| Отклонения от архитектурных формулировок | Неоднозначность для P4+ | Все решения и ограничения зафиксированы в IADR-0004 |
