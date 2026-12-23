# 14. Спецификация MCP-инструментов Pixora 1.0

**Базовая ревизия MCP:** `2026-07-28`. **ADR:** 0010 (MCP), 0011 (UI/MCP), 0012 (Tool Engine), 0015 (preview). **Связанные документы:** `12_APPLICATION_API.md` (семантика операций), `13_MCP_ARCHITECTURE.md` (протокол, транспорты, ошибки, Tasks, MRTR), `15_MCP_RESOURCES_PROMPTS.md`, `16_MCP_SECURITY.md`.

---

## 1. Общие положения

### 1.1. Состав каталога

Каталог v1.0 содержит **59 уникальных инструментов**; post-1.0 расширения добавляют **`draw_pixels`**, **`import_image`**, **`outline_region`**, **`transform_region`**, 4 read-only инструмента AI Context API (**`get_document_context`**, **`get_document_changes`**, **`get_image_diff`**, **`inspect_region`**; см. §10.5–10.8) и планировщик **`plan_operations`** (§11.2) — итого **68** инструментов в текущем каталоге:

- **55 инструментов**, перечисленных в ТЗ (9 групп; `get_pixel` указан и в Drawing, и в Inspection — это **один** инструмент, описанный в §4.8);
- **4 вспомогательных инструмента**: `apply_operations` (атомарный массовый план), `get_history` (история/состояние Undo/Redo), `get_task_status` и `cancel_task` (фоновые задачи для клиентов без MCP Tasks extension и для единообразия).

| Группа | Кол-во | Инструменты | Раздел |
|---|---:|---|---|
| Document | 6 | `create_document`, `open_document`, `close_document`, `save_document`, `get_document_info`, `get_document_structure` | §3 |
| Layer | 8 | `create_layer`, `delete_layer`, `rename_layer`, `move_layer`, `set_layer_visibility`, `set_layer_opacity`, `set_layer_blend_mode`, `get_layers` | §3 |
| Drawing | 9 | `draw_pixel`, `draw_line`, `draw_rectangle`, `draw_ellipse`, `fill_area`, `erase_area`, `draw_polygon`, `get_pixel`, `sample_color` | §4 |
| Selection | 5 | `create_selection`, `clear_selection`, `invert_selection`, `move_selection`, `delete_selection_content` | §5 |
| Animation | 7 | `create_frame`, `delete_frame`, `duplicate_frame`, `set_frame_duration`, `create_animation_tag`, `get_timeline`, `get_animation_info` | §6 |
| Palette | 6 | `create_palette`, `add_palette_color`, `remove_palette_color`, `set_foreground_color`, `set_background_color`, `get_palette` | §7 |
| History | 5 | `undo`, `redo`, `begin_transaction`, `commit_transaction`, `rollback_transaction` | §8 |
| Export | 5 | `export_png`, `export_gif`, `export_spritesheet`, `export_json_metadata`, `export_ase` | §9 |
| Inspection | 5 (4 новых + `get_pixel`) | `get_canvas_info`, `get_layer_info`, `get_frame_info`, `get_pixel` (см. §4.8), `get_document_preview` | §10 |
| Batch / Tasks / History (доп.) | 4 | `apply_operations`, `get_history`, `get_task_status`, `cancel_task` | §11 |

**Порядок в `tools/list`:** детерминированный — группы в порядке таблицы выше, внутри группы — в порядке перечисления; пагинация по 50 инструментов (максимум 100), `nextCursor`.

### 1.2. Общие правила вызова

1. **Транспорт и обёртка.** Каждый инструмент вызывается через `tools/call` с `params: {name, arguments, _meta?}`; `arguments` — объект, соответствующий `inputSchema`. В разделах ниже `inputSchema` показан без общего блока `$defs` (§1.8); в реальном `tools/list` каждый `inputSchema` содержит `"$defs": CommonDefs` (полный набор) и `"additionalProperties": false`. Для каждого инструмента в `tools/list` публикуется также `outputSchema`, описывающий общий конверт ответа (`{ok:true, data, meta}` / `{ok:false, error, meta}`) и структуру `data`, приведённую в разделе «Ответ (`data`)» этого документа; для `get_document_preview` схема дополнительно отражает `image`/`resource_link` в `content` и метаданные в `structuredContent.data`.
2. **Строгая схема.** `additionalProperties: false` во всех схемах; неизвестные поля (включая зарезервированные P1-параметры: `corner_radius`, `rotation`, `gradient`, `feather`, `split_layers`, `split_tags`, `merge_duplicates`, `trim_by_grid`, `edit_linked`, `subtags`) → tool execution error `INVALID_ARGUMENT` (`details.field`). Это защищает от «тихого игнорирования» неподдерживаемых возможностей.
3. **Валидация.** Схема (типы/границы/enum) → tool execution error `INVALID_ARGUMENT` с `details.field`; затем семантическая валидация в Application API (сущности, инварианты, права, лимиты) с соответствующими кодами.
4. **Документ.** Почти все инструменты требуют `document_id`. Специальное значение `"active"` допустимо только там, где явно указано (по умолчанию в `get_document_info`, `get_canvas_info`, `get_document_preview`, `set_*_color`); оно резолвится AppHost в контексте principal’а, и **всегда возвращается реальный `doc_...`**. При отсутствии активного документа → `NO_ACTIVE_DOCUMENT` (с `retryable:false` и подсказкой создать/открыть документ).
5. **Кадр.** `frame_id` и `frame_index` (0-based) взаимоисключающи; если оба → `INVALID_ARGUMENT`. Если кадр не указан и операция это допускает — используется активный кадр контекста (`context_id` или контекст по умолчанию principal’а; по умолчанию первый кадр). Операции, где кадр обязателен, указывают это явно.
6. **Слой.** `layer_id` необязателен в операциях рисования/чтения пикселей/выделения — при отсутствии берётся активный слой контекста; если активный слой — группа или недопустим для операции → `CONFLICT`/`INVALID_ARGUMENT` (`details.reason`). Явный `layer_id` всегда предпочтителен.
7. **Транзакции.** Мутирующие инструменты принимают `transaction_id?` (участие в явной транзакции; без него — авто-транзакция), `expected_revision?` и `idempotency_key?`. Если `transaction_id` передан — он должен принадлежать вызывающему principal’у и быть активным, иначе `TRANSACTION_NOT_OWNER`/`TRANSACTION_EXPIRED`/`TRANSACTION_NOT_FOUND`/`LEASE_REVOKED`. Успешный ответ содержит `meta.revision` (ревизия после операции; в явной транзакции — `base_revision`, так как mainline ещё не изменён; фактическая ревизия появится после `commit_transaction`), `meta.transaction_id` и (если операция коммитила) `meta.undo_entry_id`.
8. **No-op.** Если операция не изменила состояние (например, рисование прозрачным по прозрачному, установка того же значения, пустое выделение), ответ успешен: `ok:true`, `meta.no_change:true`, `revision` не увеличивается, `undo_entry_id` отсутствует, запись истории не создаётся. Это не ошибка.
9. **Результат.** Успешный ответ: `resultType:"complete"`, `isError:false`, `structuredContent:{ok:true, data:{...}, meta:{...}}`, `content:[{type:"text", text:"<JSON>"}]` (+ `image`/`resource_link` для `get_document_preview`). Ошибка выполнения инструмента: `resultType:"complete"`, `isError:true`, `structuredContent:{ok:false, error:{...}, meta:{...}}`.
10. **Лимиты и пагинация.** Числовые границы в схемах (страницы: 1..200, по умолчанию 50–200; цвета: ≤256; точки: ≤1024; операции плана: ≤2000 и т.д.) — часть контракта v1.0; более крупные ограничения (размеры холста, файлов, preview-байты, staging-байты, rate limits) — **политики** (конфигурация), проверяются API и возвращают `LIMIT_EXCEEDED` с `details {limit, actual, allowed, parameter?}`.
11. **Безопасность.** Все аргументы не доверенные; пути — только относительные внутри `WorkspaceRoot`; никаких абсолютных путей; destructive-операции требуют подтверждения по политике (MRTR/elicitation или `NEEDS_CONFIRMATION`); агент не может изменить `origin`/principal.
12. **Язык.** `message` ошибок — английский (краткий, с рекомендацией действия); `description` инструментов — английский (для LLM); эта документация — русская.

### 1.3. Стандартный `meta` ответа

```
meta: {
  api_version: "1.0",
  request_id: "req_...",
  tool: "<tool name>",
  document_id?: "doc_...",              // resolved ID, если применимо
  revision?: integer,                   // ревизия после операции (или снимка чтения)
  base_revision?: integer,              // для операций в явной транзакции
  transaction_id?: "tx_...",
  undo_entry_id?: "undo_..." | null,    // null, если запись не создана (no-op, undo/redo, не документная операция)
  task_id?: "task_...",                 // если операция принята как фоновая задача
  no_change?: boolean,
  staged?: boolean,                     // чтение/preview staged-состояния владельца
  warnings: [ { code, message, details? } ]
}
```

### 1.4. Ошибки инструментов (tool execution errors)

```json
{
  "isError": true,
  "resultType": "complete",
  "content": [{ "type": "text", "text": "{\"ok\":false,\"error\":{...},\"meta\":{...}}" }],
  "structuredContent": {
    "ok": false,
    "error": {
      "code": "OUT_OF_BOUNDS",
      "message": "Pixel (64, 0) is outside the canvas 64x64.",
      "details": { "x": 64, "y": 0, "canvas": { "width": 64, "height": 64 } },
      "retryable": false
    },
    "meta": { "api_version": "1.0", "request_id": "req_...", "tool": "draw_pixel", "warnings": [] }
  }
}
```

**Общие коды (не повторяются в каждом инструменте):**

- Для **мутирующих** инструментов: `DOCUMENT_NOT_FOUND`, `NO_ACTIVE_DOCUMENT`, `INVALID_ARGUMENT`, `PERMISSION_DENIED`, `READ_ONLY_PRINCIPAL`, `WRITE_LEASE_HELD` (`retryable:true`, `details.holder`), `TRANSACTION_NOT_OWNER`, `TRANSACTION_EXPIRED`, `TRANSACTION_NOT_FOUND`, `LEASE_REVOKED`, `REVISION_CONFLICT` (`retryable:true`, `details.current_revision`), `LIMIT_EXCEEDED`, `CANCELLED`, `RATE_LIMITED` (`retryable:true`, `details.retry_after_ms`), `NEEDS_CONFIRMATION` (для destructive по политике), `INTERNAL_ERROR`.
- Для **читающих** инструментов: `DOCUMENT_NOT_FOUND`, `NO_ACTIVE_DOCUMENT` (где применимо), `INVALID_ARGUMENT`, `PERMISSION_DENIED`, `LIMIT_EXCEEDED`, `RATE_LIMITED`, `INTERNAL_ERROR`; плюс `TRANSACTION_NOT_OWNER` там, где принимается `transaction_id`.

**Специфические коды** перечисляются в каждом инструменте; полный словарь — `12` §4.3 и `13` §9. MCP-дополнения: `NEEDS_CONFIRMATION`, `CONFIRMATION_STATE_INVALID`, `RATE_LIMITED`, `NO_ACTIVE_DOCUMENT`, `SESSION_NOT_FOUND`, `UNSUPPORTED_OPERATION`, `TASK_NOT_CANCELLABLE`, `SAVE_PATH_REQUIRED`, `OVERWRITE_REQUIRES_CONFIRMATION` (не используется — применяется `NEEDS_CONFIRMATION`/`FILE_EXISTS`).

`details` ошибок содержит структурированные поля: `entity`, `id`, `field`, `reason`, `limit`, `actual`, `allowed`, `holder`, `current_revision`, `operation_index`, `completed_count`, `rolled_back`, `parameter`, `retry_after_ms`. `retryable` вычисляется API; адаптер его сохраняет.

### 1.5. Подтверждения и задачи

- **Подтверждения (MRTR/elicitation):** инструменты с `destructiveHint: true` (`erase_area`, `delete_selection_content`, `delete_layer`, `delete_frame`, `remove_palette_color`, `close_document` с `discard=true`, `rollback_transaction`? — нет, rollback не destructive) при включённой политике подтверждений требуют elicitation. У ряда инструментов есть необязательный `confirm?: boolean`: он принимается **только** если политика допускает явное подтверждение в аргументах (доверенная локальная/headless-конфигурация); в интерактивном режиме подтверждение запрашивается через `InputRequiredResult` (см. `13` §5.5). Если клиент не поддерживает elicitation и `confirm` не принят → `NEEDS_CONFIRMATION` (`details.operation`, `details.summary`, `retryable:false`).
- **Задачи:** `apply_operations`, `export_png`, `export_gif`, `export_spritesheet`, `export_json_metadata`, `export_ase`, `open_document`, `save_document` могут выполняться как Task (MCP Tasks extension): `resultType:"task"` (`taskId`, `status:"working"`, ...) вместо `resultType:"complete"`; инструменты `get_task_status`/`cancel_task` работают с тем же `taskId`. Имена параметров единообразны: в `apply_operations` — `background: boolean`; в экспортных инструментах — `background_task: boolean` (чтобы не конфликтовать с параметром цвета фона `background`); по умолчанию `false`. Правила: если клиент поддерживает Tasks и параметр равен `true` → возвращается `CreateTaskResult`; если клиент не поддерживает Tasks, параметр игнорируется и выполнение синхронное (а при превышении лимита синхронного вызова — `LIMIT_EXCEEDED` с рекомендацией уменьшить объём). Даже без явного флага адаптер/политика может выбрать фоновое выполнение по оценке объёма (клиент узнаёт об этом по `resultType:"task"`). Для `open_document`/`save_document` отдельного параметра нет: фон выбирается адаптером при поддержке Tasks и превышении порога. `[Р]`
- **Прогресс:** `progressToken` в `_meta` → `notifications/progress` в рамках запроса; при Task — `statusMessage`/`pollIntervalMs` и опционально `notifications/tasks`.

### 1.6. Идемпотентность

- `idempotency_key` (строка 1..128) поддерживается всеми мутирующими инструментами (указан в схемах как `idempotency_key?`) и экспортом. Повтор с тем же ключом и теми же аргументами возвращает сохранённый результат (включая `task_id` для фоновых задач); с другими аргументами → `IDEMPOTENCY_CONFLICT`.
- Для `export_*` ключ включает целевой путь/параметры; повтор не перезаписывает файл заново (возвращает прежний результат, если файл не изменён; политика).
- Ключи живут в окне хранения (политика, например 1 час) и уникальны в рамках `(principal, tool)`.

### 1.7. Ограничения размеров и «страницы»

| Параметр | Значение v1.0 | Где |
|---|---:|---|
| `limit`/`frame_limit`/`layer_limit`/`cel_limit`/`entry_limit` | 1..200 (по умолчанию 50 или 200; `get_palette` — до 256) | `get_layers`, `get_layer_info`, `get_document_structure`, `get_timeline`, `get_history`, `get_palette` |
| `get_timeline.layer_ids` / `maxTimelineLayers` | ≤200 | `get_timeline` |
| `apply_operations.operations` | 1..2000 (политика может снизить) | `apply_operations` |
| `draw_polygon.points` / `create_selection` polygon points | 3..1024 | §4/§5 |
| Палитра indexed / entries в `create_palette` | 1..256 | §7 |
| `frame_ids`/`frame_indices` в экспорте | 1..2000 | §9 |
| Preview: `max_width`/`max_height` | по умолчанию 1024×1024 (политика), допустимый диапазон 64..4096 | `get_document_preview` |
| Preview: `maxPreviewBytes` | по умолчанию 2 МиБ (политика) | `get_document_preview` |
| Onion skin: `prev_frames + next_frames` | ≤8 (политика) | `get_document_preview` |
| Export: `scale` | 1..16 | §9 |
| Export `power_of_two`/лист | размеры листа ≤ предела политики (`maxSpriteSheetPixels`, `maxSpriteSheetSide`) | §9 |
| GIF: кадры | ≤ `maxGifFrames` (политика) | `export_gif` |
| HSL/hex/цвета | каналы 0..255 | §1.8 |

### 1.8. Общие определения JSON Schema (`$defs`)

Следующий блок включается в `$defs` каждой входной схемы (в документе ссылки имеют вид `#/$defs/ColorValue` и т.д.):

```json
{
  "$defs": {
    "DocumentId": { "type": "string", "pattern": "^(doc_[0-9A-Za-z]+|active)$", "description": "ID документа (doc_...). Значение \"active\" — alias, резолвится в контексте вызывающего; в ответах всегда возвращается реальный doc_...." },
    "LayerId": { "type": "string", "pattern": "^lyr_[0-9A-Za-z]+$" },
    "FrameId": { "type": "string", "pattern": "^frm_[0-9A-Za-z]+$" },
    "ContentId": { "type": "string", "pattern": "^cnt_[0-9A-Za-z]+$" },
    "TagId": { "type": "string", "pattern": "^tag_[0-9A-Za-z]+$" },
    "PaletteId": { "type": "string", "pattern": "^pal_[0-9A-Za-z]+$" },
    "TransactionId": { "type": "string", "pattern": "^tx_[0-9A-Za-z]+$" },
    "TaskId": { "type": "string", "pattern": "^task_[0-9A-Za-z]+$" },
    "ContextId": { "type": "string", "pattern": "^ctx_[0-9A-Za-z]+$" },
    "ArtifactId": { "type": "string", "pattern": "^art_[0-9A-Za-z]+$" },
    "ColorValue": {
      "type": "object", "additionalProperties": false, "minProperties": 1,
      "description": "Цвет: hex (#RRGGBB или #RRGGBBAA), rgba {r,g,b,a} или palette_index (только indexed). Если заданы palette_index и hex/rgba — они должны совпадать, иначе COLOR_MISMATCH.",
      "properties": {
        "hex": { "type": "string", "pattern": "^#([0-9A-Fa-f]{6}|[0-9A-Fa-f]{8})$" },
        "rgba": {
          "type": "object", "additionalProperties": false, "required": ["r", "g", "b", "a"],
          "properties": {
            "r": { "type": "integer", "minimum": 0, "maximum": 255 },
            "g": { "type": "integer", "minimum": 0, "maximum": 255 },
            "b": { "type": "integer", "minimum": 0, "maximum": 255 },
            "a": { "type": "integer", "minimum": 0, "maximum": 255 }
          }
        },
        "palette_index": { "type": "integer", "minimum": 0, "maximum": 255, "description": "Только для indexed-документов; приоритет над hex/rgba." }
      }
    },
    "Point": {
      "type": "object", "additionalProperties": false, "required": ["x", "y"],
      "properties": {
        "x": { "type": "integer", "minimum": -1000000, "maximum": 1000000 },
        "y": { "type": "integer", "minimum": -1000000, "maximum": 1000000 }
      }
    },
    "Rect": {
      "type": "object", "additionalProperties": false, "required": ["x", "y", "width", "height"],
      "properties": {
        "x": { "type": "integer", "minimum": -1000000, "maximum": 1000000 },
        "y": { "type": "integer", "minimum": -1000000, "maximum": 1000000 },
        "width": { "type": "integer", "minimum": 1, "maximum": 1000000 },
        "height": { "type": "integer", "minimum": 1, "maximum": 1000000 }
      }
    },
    "HexColor": { "type": "string", "pattern": "^#([0-9A-Fa-f]{6}|[0-9A-Fa-f]{8})$" },
    "BlendMode": { "type": "string", "enum": ["normal","multiply","screen","overlay","darken","lighten","color_dodge","color_burn","hard_light","soft_light","difference","exclusion","hue","saturation","color","luminosity","addition","subtract","divide"] },
    "Direction": { "type": "string", "enum": ["forward","reverse","ping_pong","ping_pong_reverse"] },
    "Ink": { "type": "string", "enum": ["normal","copy"], "default": "normal", "description": "normal — source-over с opacity/alpha; copy — замена пикселя без смешения." },
    "IdempotencyKey": { "type": "string", "minLength": 1, "maxLength": 128 }
  }
}
```

**Примечания к валидации, не выражаемой одной JSON Schema:**

- `frame_id` и `frame_index` не могут присутствовать одновременно (`INVALID_ARGUMENT`, `details.reason="frame_selector_conflict"`).
- `ColorValue`: ровно один из вариантов или совпадающие `palette_index` + `hex`/`rgba`; `palette_index` запрещён в `entries` при создании палитры и в `add_palette_color.color`.
- `Rect`/`Point` в фигурах могут выходить за холст (клиппинг), но ограничены диапазоном ±1 000 000; иные значения → `INVALID_ARGUMENT`/`LIMIT_EXCEEDED`.
- `document_id`, `transaction_id`, `expected_revision`, `idempotency_key`, `context_id` запрещены внутри `operations[].params` в `apply_operations`.

### 1.9. Соглашения об ответах (структуры `data`)

Для краткости далее используются обозначения: `LayerId`, `FrameId`, `ContentId`, `TagId`, `PaletteId`, `DocumentId` — строки; `Rect` — `{x,y,width,height}`; `ColorOut` — `{hex: string, rgba: {r,g,b,a}, palette_index?: int}`; `Region` — `Rect|null`; `Warnings` — массив `{code, message, details?}`; `origin` — `{kind:"ui"|"mcp"|"import"|"system"|"recovery", principal_id?: string, agent?: {name, version, client_name?}, task_id?: string, transaction_id?: string, correlation_id?: string}`.

---

## 2. Группы инструментов (сводка)

| Группа | Инструменты | Read-only | Destructive | Task-capable |
|---|---|---|---|---|
| Document | `create_document`, `open_document`, `close_document`, `save_document`, `get_document_info`, `get_document_structure` | `get_document_info`, `get_document_structure` | `close_document` (при `discard=true`) | `open_document`, `save_document` (по порогу) |
| Layer | `create_layer`, `delete_layer`, `rename_layer`, `move_layer`, `set_layer_visibility`, `set_layer_opacity`, `set_layer_blend_mode`, `get_layers` | `get_layers` | `delete_layer` | — |
| Drawing | `draw_pixel`, `draw_line`, `draw_rectangle`, `draw_ellipse`, `fill_area`, `erase_area`, `draw_polygon`, `get_pixel`, `sample_color` | `get_pixel`, `sample_color` | `erase_area` | — |
| Selection | `create_selection`, `clear_selection`, `invert_selection`, `move_selection`, `delete_selection_content` | — | `delete_selection_content` | — |
| Animation | `create_frame`, `delete_frame`, `duplicate_frame`, `set_frame_duration`, `create_animation_tag`, `get_timeline`, `get_animation_info` | `get_timeline`, `get_animation_info` | `delete_frame` | — |
| Palette | `create_palette`, `add_palette_color`, `remove_palette_color`, `set_foreground_color`, `set_background_color`, `get_palette` | `get_palette` | `remove_palette_color` | — |
| History | `undo`, `redo`, `begin_transaction`, `commit_transaction`, `rollback_transaction` | — | — | — |
| Export | `export_png`, `export_gif`, `export_spritesheet`, `export_json_metadata`, `export_ase` | — (`readOnlyHint:false`: пишет файл/артефакт; документ не меняет) | — | все (по политике/флагу `background_task`) |
| Inspection | `get_canvas_info`, `get_layer_info`, `get_frame_info`, `get_pixel`, `get_document_preview` | все | — | — |
| Дополнительные | `apply_operations`, `get_history`, `get_task_status`, `cancel_task` | `get_history`, `get_task_status` | — | `apply_operations` |

---

## 3. Document и Layer tools

### 3.1. `create_document`

**Группа:** Document · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false`, `idempotentHint:false` · **Транзакция:** нет (создаёт документ; не входит в документный Undo; фиксируется в TaskJournal/аудите).

**Назначение:** создать новый пустой документ (холст, цветовой режим, первый слой/фон, первый кадр, при необходимости палитра).

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["width", "height"],
  "properties": {
    "width": { "type": "integer", "minimum": 1, "description": "Ширина холста в пикселях (≤ предела политики)." },
    "height": { "type": "integer", "minimum": 1, "description": "Высота холста в пикселях." },
    "color_mode": { "type": "string", "enum": ["rgba", "indexed", "grayscale"], "default": "rgba" },
    "pixel_ratio": {
      "type": "object", "additionalProperties": false,
      "properties": { "w": { "type": "integer", "minimum": 1, "maximum": 255 }, "h": { "type": "integer", "minimum": 1, "maximum": 255 } }
    },
    "background": {
      "description": "\"transparent\" (по умолчанию) — обычный пустой слой Layer 1; {\"color\": ColorValue} — непрозрачный фоновый слой (locked, order 0).",
      "oneOf": [
        { "const": "transparent" },
        { "type": "object", "additionalProperties": false, "required": ["color"], "properties": { "color": { "$ref": "#/$defs/ColorValue" } } }
      ]
    },
    "name": { "type": "string", "minLength": 1, "maxLength": 256, "description": "Заголовок документа (title)." },
    "initial_palette": {
      "type": "object", "additionalProperties": false, "required": ["entries"],
      "properties": {
        "entries": { "type": "array", "minItems": 1, "maxItems": 256, "items": { "$ref": "#/$defs/ColorValue" } },
        "transparent_index": { "type": "integer", "minimum": 0, "maximum": 255, "default": 0 },
        "name": { "type": "string", "maxLength": 64 }
      }
    },
    "duration_ms": { "type": "integer", "minimum": 1, "maximum": 65535, "default": 100 },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, revision: 1, created: {layer_id, frame_id, palette_id: PaletteId|null, canvas: {width, height, pixel_ratio}, color_mode, duration_ms}, context_id?: ContextId, warnings: Warnings}`. `meta.document_id` = resolved `document_id`.

**Ошибки:** общие для мутирующих (кроме `DOCUMENT_NOT_FOUND`/`WRITE_LEASE_HELD`/транзакционных) + `INVALID_ARGUMENT`, `INVALID_COLOR`, `INVALID_PALETTE`, `INVALID_PALETTE_INDEX`, `COLOR_MISMATCH`, `UNSUPPORTED_COLOR_MODE`, `LIMIT_EXCEEDED`, `PERMISSION_DENIED` (нужен scope `document:create`).

**Ограничения и условия:**

- `background` с цветом: alpha = 255 (иначе `INVALID_ARGUMENT`); для grayscale цвет конвертируется в `(V, 255)`; для indexed — по палитре (палитра должна быть задана или взята по умолчанию из конфигурации); фон — `flags.background=true`, `locked=true`, `order=0`, `blend_mode="normal"`.
- `indexed`: `initial_palette` обязательна, если в конфигурации нет палитры по умолчанию; `entries` 1..256; `transparent_index` в диапазоне `0..entries.length-1`; `palette_id` создаётся и привязывается к первому кадру.
- `rgba`/`grayscale`: `initial_palette`, если задана, создаёт справочную палитру; иначе палитр нет.
- Документ создаётся с `revision=1`, `currentEntryId=null`, `savedState={entryId:"initial", isModified:false}` (новый документ не считается «изменённым» до первой правки; `close_document` без сохранения для неизменённого документа не требует `discard`).
- Документ не привязан к файлу до `save_document`; `create_document` не является транзакцией и не отменяется через `undo`.

**Пример вызова:**

```json
{ "name": "create_document", "arguments": { "width": 64, "height": 64, "color_mode": "indexed", "background": "transparent", "name": "Hero", "initial_palette": { "entries": ["#00000000", "#1A1C2CFF", "#5D275DFF", "#B13E53FF"], "transparent_index": 0 }, "duration_ms": 120 } }
```

---

### 3.2. `open_document`

**Группа:** Document · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false` · **Транзакция:** нет; импорт создаёт новый документ (`revision=1`); для больших файлов возможен Task (`resultType:"task"`).

**Назначение:** открыть/импортировать файл из разрешённого workspace root как новый документ (`.pixora`, PNG, `.ase`/`.aseprite`; формат определяется по сигнатуре/расширению).

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["path"],
  "properties": {
    "path": { "type": "string", "minLength": 1, "maxLength": 1024, "description": "Относительный путь внутри разрешённого workspace root (POSIX-разделители или разделители ОС; без абсолютных путей и выхода через ..)." },
    "root_id": { "type": "string", "minLength": 1, "maxLength": 64, "description": "Идентификатор разрешённого корня (если их несколько); по умолчанию — единственный/основной." },
    "format": { "type": "string", "enum": ["auto", "pixora", "png", "aseprite"], "default": "auto" },
    "options": {
      "type": "object",
      "description": "Опции адаптера формата (например, для ASE: keep_groups, import_tilemaps, preserve_indexed, allow_partial; для PNG: preserve_indexed, background; для .pixora: recover_partial). Валидируются адаптером; неизвестные ключи → INVALID_ARGUMENT.",
      "additionalProperties": true
    },
    "bind_context": { "type": "boolean", "default": true, "description": "Создать/привязать контекст по умолчанию вызывающего к новому документу." },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" }
  }
}
```

**Ответ (`data`):** `{document_id, revision: 1, format, title?, canvas: {width, height, pixel_ratio}, color_mode, color_space, warnings: Warnings, loss_report?: {items: [{feature, severity, message}]}, already_open: boolean, source_path: string, context_id?: ContextId}`. При фоновом выполнении — `CreateTaskResult`; результат задачи (`tasks/get` → `completed.result`) содержит тот же `data`.

**Ошибки:** общие читающие/мутирующие (по контексту) + `PATH_NOT_ALLOWED`, `FILE_NOT_FOUND`, `FORMAT_UNSUPPORTED`, `FORMAT_CORRUPT`, `INVALID_IMPORT_RESULT`, `LIMIT_EXCEEDED`, `NEEDS_CONFIRMATION` (повреждённый файл/частичное восстановление), `PERMISSION_DENIED` (нужен `file:read` + `document:create`), `CANCELLED`, `FILE_CHANGED_ON_DISK`.

**Ограничения и условия:**

- Путь канонизируется и проверяется внутри разрешённого root (симлинки не выводят за root); размер файла и распакованный объём ≤ лимитов политики.
- Повторное открытие уже открытого файла (тот же канонический путь и `documentId` из `.pixora`) возвращает существующий `document_id` и `already_open:true` (после проверки, что файл на диске не изменился; иначе `FILE_CHANGED_ON_DISK`).
- `options.allow_partial=true` / `recover_partial=true` допускаются только с подтверждением (MRTR) или при явной политике; результат может иметь `warnings` с `severity:"loss"` и `loss_report`.
- Ошибка импорта не оставляет открытого/частичного документа. Документ получает новые runtime-ID; исходный `documentId` из `.pixora` сохраняется в метаданных (`sourceDocumentId`).
- Открытие не входит в документный Undo; запись в Workspace/TaskJournal/аудит.

**Пример вызова:**

```json
{ "name": "open_document", "arguments": { "path": "assets/hero.aseprite", "format": "auto", "options": { "keep_groups": true, "preserve_indexed": true } } }
```

---

### 3.3. `close_document`

**Группа:** Document · **Аннотации:** `readOnlyHint:false`, `destructiveHint:true` (при `discard=true`), `idempotentHint:true` · **Транзакция:** нет.

**Назначение:** закрыть документ, при необходимости сохранить или отбросить несохранённые изменения.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "save": { "type": "boolean", "default": false, "description": "Сохранить документ перед закрытием (требует известного пути или path в save_document заранее)." },
    "discard": { "type": "boolean", "default": false, "description": "Отбросить несохранённые изменения (destructive; требует подтверждения по политике)." },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" }
  }
}
```

**Ответ (`data`):** `{document_id, closed: true, saved: boolean}`.

**Ошибки:** общие + `UNSAVED_CHANGES`, `SAVE_PATH_REQUIRED`, `WRITE_LEASE_HELD` (чужая активная транзакция; `details.holder`), `EXPORT_FAILED` (при `save=true`), `NEEDS_CONFIRMATION` (`discard=true` при несохранённых изменениях), `INVALID_ARGUMENT` (`save=true` и `discard=true` одновременно), `DOCUMENT_NOT_FOUND`.

**Ограничения и условия:**

- Если `is_modified=true`: требуется `save=true` (сохранение в привязанный путь; если пути нет → `SAVE_PATH_REQUIRED`) или `discard=true` (с подтверждением); иначе `UNSAVED_CHANGES` с `details {is_modified:true, can_save:boolean}`.
- Если `is_modified=false`: `save`/`discard` не обязательны; `discard=true` не требует подтверждения (нечего терять).
- Собственная активная транзакция вызывающего откатывается; чужая — `WRITE_LEASE_HELD` (пользователь может сделать takeover). Завершённые/фоновые задачи по документу отменяются.
- После закрытия `document_id` недействителен (`DOCUMENT_NOT_FOUND`); контексты/подписки/артефакты, привязанные к документу, освобождаются (артефакты — по TTL).

**Пример вызова:**

```json
{ "name": "close_document", "arguments": { "document_id": "doc_01J9Z3K7", "discard": true } }
```

---

### 3.4. `save_document`

**Группа:** Document · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false` (перезапись существующего файла — только с `overwrite=true` + подтверждение) · **Транзакция:** нет (не меняет документ/историю; обновляет `savedState` после успешной записи). Для больших документов — Task.

**Назначение:** сохранить закоммиченное состояние документа в `.pixora` по привязанному пути или по новому относительному пути (`path` → «save as»).

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "path": { "type": "string", "minLength": 1, "maxLength": 1024, "description": "Новый относительный путь в разрешённом root (save as). Если не задан — используется текущий путь документа." },
    "overwrite": { "type": "boolean", "default": false },
    "options": {
      "type": "object", "additionalProperties": false,
      "properties": {
        "compression_level": { "type": "integer", "minimum": 0, "maximum": 9 },
        "include_thumbnails": { "type": "boolean", "default": true },
        "include_preview": { "type": "boolean", "default": true }
      }
    },
    "background": { "type": "boolean", "default": false, "description": "Выполнить как Task (если клиент поддерживает Tasks)." },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" }
  }
}
```

**Ответ (`data`):** `{document_id, path: string (относительный), revision: integer (сохранённая ревизия), saved_revision: integer, bytes_written: integer, format: "pixora", warnings: Warnings}`. (При Task — результат в `tasks/get`.)

**Ошибки:** общие + `SAVE_PATH_REQUIRED`, `PATH_NOT_ALLOWED`, `PERMISSION_DENIED` (нужен `file:write`), `FILE_EXISTS`, `NEEDS_CONFIRMATION` (перезапись при `overwrite=true` по политике), `EXPORT_FAILED`, `LIMIT_EXCEEDED`, `FILE_CHANGED_ON_DISK` (если целевой файл изменён извне с момента открытия/сохранения — политика), `CANCELLED`.

**Ограничения и условия:**

- Сохраняется только закоммиченный снимок (`DocumentSnapshot` текущей ревизии); staging чужой/своей незакоммиченной транзакции не входит. Сохранение во время чужой активной транзакции разрешено (читатель) и сохраняет закоммиченное состояние; после commit документа `is_modified` снова станет `true`.
- Если `path` задан и отличается от текущего — после успешной записи документ привязывается к новому пути (семантика save as: последующие сохранения идут туда).
- Существующий целевой файл без `overwrite=true` → `FILE_EXISTS` (`details.path`, `retryable:false`). С `overwrite=true` — подтверждение по политике (MRTR) и scope `file:write`; для headless-политик возможно явное `overwrite=true` без elicitation (настраивается).
- Атомарная запись temp+rename в том же каталоге; при ошибке целевой файл не изменяется; `savedState` обновляется только после успешной замены (`entryId = currentEntryId ?? "initial"`).
- Не создаёт запись Undo; `revision` документа не меняется.

**Пример вызова:**

```json
{ "name": "save_document", "arguments": { "document_id": "doc_01J9Z3K7", "path": "projects/hero.pixora", "overwrite": false, "options": { "include_thumbnails": true, "include_preview": true } } }
```

---

### 3.5. `get_document_info`

**Группа:** Document · **Аннотации:** `readOnlyHint:true` · **Транзакция:** чтение.

**Назначение:** сводная информация о документе: размеры, ревизия, счётчики, состояние сохранения, lease, метаданные.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId", "default": "active" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, title, canvas: {width, height, pixel_ratio: {w, h}}, color_mode, color_space, revision, counts: {layers, frames, tags, palettes}, selection: {non_empty: boolean, bounds: Rect|null}, saved: {is_modified: boolean, saved_revision?: integer, saved_entry_id?: string|null, saved_lost?: boolean}, source_path?: string, lease: {holder: {kind: "ui"|"mcp"|"system", transaction_id?: TransactionId, expires_at?: string, label?: string}} | null, created_at, modified_at, metadata: {title?: string, app_version?: string}}`.

**Ошибки:** `DOCUMENT_NOT_FOUND`, `NO_ACTIVE_DOCUMENT`, `PERMISSION_DENIED`, `INVALID_ARGUMENT`, `RATE_LIMITED`.

**Ограничения:** lease в ответе содержит только публичную сводку (без principal_id чужих пользователей и без staged-деталей); `saved_revision` — ревизия последнего успешного сохранения (если известна).

**Пример вызова:** `{ "name": "get_document_info", "arguments": { "document_id": "doc_01J9Z3K7" } }`

---

### 3.6. `get_document_structure`

**Группа:** Document · **Аннотации:** `readOnlyHint:true` · **Транзакция:** чтение (по закоммиченной ревизии; с `transaction_id` владельца — staged-состояние).

**Назначение:** структура документа по секциям: canvas, слои, кадры, теги, палитры (сводка), при необходимости cel’ы (пагинация), настройки, метаданные.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "sections": {
      "type": "array", "uniqueItems": true, "minItems": 1,
      "items": { "type": "string", "enum": ["canvas", "layers", "frames", "tags", "palettes", "cels", "settings", "metadata"] },
      "description": "По умолчанию: canvas, layers, frames, tags, palettes (без cels/settings/metadata)."
    },
    "layer_limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 200 },
    "frame_from": { "type": "integer", "minimum": 0, "default": 0 },
    "frame_limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 200 },
    "include_cels": { "type": "boolean", "default": false, "description": "Включить секцию cels (пагинация через cursor)." },
    "cel_limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 200 },
    "cursor": { "type": "string", "maxLength": 1024, "description": "Курсор следующей страницы cels из предыдущего ответа." },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, revision, staged?: boolean, canvas?: {width, height, pixel_ratio, color_mode, color_space}, layers?: [{id, parent_id: LayerId|null, kind, name, order, visible, locked, background, continuous, collapsed, opacity, blend_mode, clipping, has_children, cel_count?}], frames?: {items: [{frame_id, index, duration_ms}], total: integer, next_frame_from?: integer}, tags?: [{tag_id, name, start_frame_id, end_frame_id, start_index, end_index, direction, repeat, color}], palettes?: [{palette_id, frame_id, frame_index, name?, entry_count, transparent_index?, active}], cels?: {items: [{layer_id, frame_id, content_id, x, y, opacity, z_index}], next_cursor?: string}, settings?: {grid, snap_to_grid, background_preference, user_data?}, metadata?: {title?, created_at?, modified_at?, app_version?, custom?}, truncated?: {layers?: boolean, frames?: boolean, cels?: boolean}, warnings: Warnings}`.

**Ошибки:** `DOCUMENT_NOT_FOUND`, `NO_ACTIVE_DOCUMENT`, `TRANSACTION_NOT_OWNER`, `INVALID_ARGUMENT` (неизвестная секция, некорректный/устаревший курсор), `LIMIT_EXCEEDED`, `PERMISSION_DENIED`, `RATE_LIMITED`.

**Ограничения и условия:**

- `layers` — плоский список в порядке обхода дерева depth-first (siblings по `order` возрастанию, снизу вверх; родитель перед детьми); если слоёв больше `layer_limit` — возвращаются первые `layer_limit`, `truncated.layers=true`.
- `frames` — страница по индексу (`frame_from`, `frame_limit`); `next_frame_from` — для следующей страницы; теги возвращаются целиком (с индексными границами в текущем порядке кадров), даже если кадры страничные.
- `cels` — только при `include_cels=true` или наличии `"cels"` в `sections`; пагинация через `cursor`/`next_cursor` (непрозрачный, привязан к ревизии и позиции; при изменении документа — `INVALID_ARGUMENT`, требуется перечитать); порядок — по `(frame_index, порядок слоя, layer_id)`; пустые ячейки не перечисляются.
- `palettes` — сводка без записей (записи — через `get_palette`); `settings`/`metadata` возвращаются только при явном запросе.
- Staged-чтение (`transaction_id`) доступно только владельцу; `revision` = `base_revision` транзакции, `staged:true`.

**Пример вызова:**

```json
{ "name": "get_document_structure", "arguments": { "document_id": "doc_01J9Z3K7", "sections": ["canvas", "layers", "frames", "tags", "cels"], "include_cels": true, "frame_limit": 50, "cel_limit": 200 } }
```

---

### 3.7. `create_layer`

**Группа:** Layer · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false` · **Транзакция:** авто-транзакция или участие в `transaction_id`; одна запись Undo (`AddLayer`).

**Назначение:** создать слой изображения, reference-слой или группу.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "name": { "type": "string", "minLength": 1, "maxLength": 128, "description": "По умолчанию \"Layer N\"." },
    "kind": { "type": "string", "enum": ["image", "group", "reference"], "default": "image" },
    "parent_id": { "oneOf": [{ "$ref": "#/$defs/LayerId" }, { "type": "null" }], "description": "Группа-родитель; null/не задано — корень." },
    "index": { "type": "integer", "minimum": 0, "description": "Позиция среди детей целевого родителя (0 = нижний). По умолчанию — в конец (наверх)." },
    "after_layer_id": { "$ref": "#/$defs/LayerId", "description": "Вставить сразу над указанным sibling (взаимоисключающе с index)." },
    "visible": { "type": "boolean", "default": true },
    "locked": { "type": "boolean", "default": false },
    "opacity": { "type": "integer", "minimum": 0, "maximum": 255, "default": 255 },
    "blend_mode": { "$ref": "#/$defs/BlendMode", "default": "normal" },
    "clipping": { "type": "boolean", "default": false },
    "continuous": { "type": "boolean", "default": false },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, layer_id, parent_id: LayerId|null, order: integer, kind, revision, undo_entry_id: string|null, warnings: Warnings}`.

**Ошибки:** общие мутирующие + `LAYER_NOT_FOUND` (parent/anchor), `INVALID_ARGUMENT` (одновременно `index` и `after_layer_id`; `index` вне диапазона; недопустимый kind), `CONFLICT` (`clipping=true` без базового non-clipping sibling; `parent_id` не группа; иные правила `06` §7), `GRAPH_CYCLE`, `LIMIT_EXCEEDED` (лимит слоёв/глубины).

**Ограничения и условия:**

- `parent_id` должен ссылаться на существующую группу (`kind="group"`) или быть `null`.
- `clipping=true` запрещён для групп; для `image`/`reference` требует существования базового слоя (ближайший нижний non-clipping sibling того же родителя, не группа, не фон).
- Создание фонового слоя через `create_layer` невозможно (`INVALID_ARGUMENT`, `details.reason="background_layer_only_on_create_document"`).
- `reference` — слой-референс (не входит в экспорт по умолчанию).
- `order` siblings нормализуются; ответ содержит итоговый `order`.

**Пример вызова:**

```json
{ "name": "create_layer", "arguments": { "document_id": "doc_01J9Z3K7", "name": "Hero", "kind": "image", "parent_id": null, "after_layer_id": null, "opacity": 255, "blend_mode": "normal" } }
```

---

### 3.8. `delete_layer`

**Группа:** Layer · **Аннотации:** `readOnlyHint:false`, `destructiveHint:true` · **Транзакция:** авто-транзакция/`transaction_id`; `RemoveLayer` (обратима через Undo).

**Назначение:** удалить слой или группу (вместе со всеми потомками и cel’ами).

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id", "layer_id"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "layer_id": { "$ref": "#/$defs/LayerId" },
    "confirm": { "type": "boolean", "default": false, "description": "Явное подтверждение; принимается только если политика разрешает подтверждение в аргументах (доверенная локальная/headless-конфигурация). Иначе используется elicitation/MRTR." },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, revision, undo_entry_id: string|null, removed: {layers: integer, cels: integer}, warnings: Warnings}`.

**Ошибки:** общие мутирующие + `LAYER_NOT_FOUND`, `BACKGROUND_LAYER_PROTECTED`, `LAST_LAYER`, `LAYER_LOCKED`, `NEEDS_CONFIRMATION` (`details.operation="delete_layer"`, `details.summary`), `CONFLICT`.

**Ограничения и условия:**

- Нельзя удалить фоновый слой (`BACKGROUND_LAYER_PROTECTED`) и последний слой документа (`LAST_LAYER`).
- `locked=true` → `LAYER_LOCKED` (сначала снять блокировку в UI/через API `set_layer_properties`).
- Удаление группы удаляет всё поддерево; если в поддереве есть фон — `CONFLICT`/`BACKGROUND_LAYER_PROTECTED`.
- Подтверждение: при `confirm=true` и разрешённой политике — выполняется; иначе при включённой политике подтверждений и поддержке клиентом elicitation — `InputRequiredResult`; иначе `NEEDS_CONFIRMATION`. Undo восстанавливает слой/поддерево с теми же ID, cel’ами и позициями.

**Пример вызова:**

```json
{ "name": "delete_layer", "arguments": { "document_id": "doc_01J9Z3K7", "layer_id": "lyr_01J9ZA2B", "confirm": true } }
```

---

### 3.9. `rename_layer`

**Группа:** Layer · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false`, `idempotentHint:true` · **Транзакция:** авто-транзакция/`transaction_id`; `RenameLayer`.

**Назначение:** переименовать слой или группу.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id", "layer_id", "name"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "layer_id": { "$ref": "#/$defs/LayerId" },
    "name": { "type": "string", "minLength": 1, "maxLength": 128 },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, layer_id, name, revision, undo_entry_id: string|null}` (`meta.no_change:true`, если имя совпадает).

**Ошибки:** общие мутирующие + `LAYER_NOT_FOUND`, `LAYER_LOCKED`, `INVALID_ARGUMENT` (пустое/слишком длинное имя).

**Ограничения:** locked-слой (включая фон) переименовать нельзя (`LAYER_LOCKED`); уникальность имён не требуется; имя сохраняется как передано (без неявного trim; пробелы/эмодзи допустимы в пределах длины).

**Пример вызова:**

```json
{ "name": "rename_layer", "arguments": { "document_id": "doc_01J9Z3K7", "layer_id": "lyr_01J9ZA2B", "name": "Hero · outline" } }
```

---

### 3.10. `move_layer`

**Группа:** Layer · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false` · **Транзакция:** авто-транзакция/`transaction_id`; `MoveLayer`.

**Назначение:** переместить слой в другую группу (или корень) и/или изменить порядок среди siblings.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id", "layer_id"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "layer_id": { "$ref": "#/$defs/LayerId" },
    "parent_id": { "oneOf": [{ "$ref": "#/$defs/LayerId" }, { "type": "null" }], "description": "Новый родитель (группа) или null — корень." },
    "index": { "type": "integer", "minimum": 0, "description": "0-based позиция среди детей нового родителя (0 = нижний)." },
    "after_layer_id": { "$ref": "#/$defs/LayerId", "description": "Вставить сразу над указанным sibling нового родителя." },
    "before_layer_id": { "$ref": "#/$defs/LayerId", "description": "Вставить сразу под указанным sibling нового родителя." },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, layer_id, parent_id: LayerId|null, order: integer, revision, undo_entry_id: string|null, updated_orders?: [{layer_id, order}], warnings: Warnings}`.

**Ошибки:** общие мутирующие + `LAYER_NOT_FOUND` (layer/parent/anchor), `GRAPH_CYCLE` (перемещение в себя/потомка), `BACKGROUND_LAYER_PROTECTED` (фон), `LAYER_LOCKED`, `INVALID_ARGUMENT` (несколько позиционных параметров одновременно; `index` вне диапазона; anchor не из целевого родителя; `parent_id` не группа), `CONFLICT` (размещение ниже фона; нарушение clipping-инвариантов: clipping-слой без базового sibling), `LIMIT_EXCEEDED`.

**Ограничения и условия:**

- Позиционных параметров (`index`, `after_layer_id`, `before_layer_id`) — не более одного; если ни одного, слой добавляется в конец списка детей нового родителя (наверх).
- Если `parent_id` не передан — родитель не меняется (перемещение в пределах текущего родителя). Если передан `null` — корень.
- Перемещение в пределах того же родителя меняет `order` siblings (нормализация 0..n-1); ответ содержит `updated_orders` для затронутых siblings.
- Фон нельзя перемещать; ничего нельзя поместить ниже фона (`order=0` корня занят фоном).
- Перемещение clipping-слоя, нарушающее наличие базового non-clipping sibling, → `CONFLICT` (без неявного снятия `clipping`); перемещение базового слоя clip group анализируется целиком (если clipping-слои остаются после базового — допустимо).

**Пример вызова:**

```json
{ "name": "move_layer", "arguments": { "document_id": "doc_01J9Z3K7", "layer_id": "lyr_01J9ZA2B", "parent_id": "lyr_01J9ZGRP", "index": 0 } }
```

---

### 3.11. `set_layer_visibility`

**Группа:** Layer · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false`, `idempotentHint:true` · **Транзакция:** авто-транзакция/`transaction_id`; `SetLayerProperty`.

**Назначение:** показать или скрыть слой/группу.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id", "layer_id", "visible"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "layer_id": { "$ref": "#/$defs/LayerId" },
    "visible": { "type": "boolean" },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, layer_id, visible, revision, undo_entry_id: string|null}` (`no_change`, если значение совпадает).

**Ошибки:** общие мутирующие + `LAYER_NOT_FOUND`, `LAYER_LOCKED`, `CONFLICT` (скрытие фонового слоя запрещено — фон locked).

**Ограничения:** скрытие группы скрывает всё поддерево; на скрытом слое нельзя рисовать (`CONFLICT`, `reason="layer_hidden"`); изменение инвалидирует кэш всех кадров, где слой имеет видимых потомков.

**Пример вызова:**

```json
{ "name": "set_layer_visibility", "arguments": { "document_id": "doc_01J9Z3K7", "layer_id": "lyr_01J9ZA2B", "visible": false } }
```

---

### 3.12. `set_layer_opacity`

**Группа:** Layer · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false`, `idempotentHint:true` · **Транзакция:** авто-транзакция/`transaction_id`; `SetLayerProperty`.

**Назначение:** установить непрозрачность слоя/группы (0..255).

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id", "layer_id", "opacity"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "layer_id": { "$ref": "#/$defs/LayerId" },
    "opacity": { "type": "integer", "minimum": 0, "maximum": 255 },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, layer_id, opacity, revision, undo_entry_id: string|null}`.

**Ошибки:** общие мутирующие + `LAYER_NOT_FOUND`, `LAYER_LOCKED`, `CONFLICT` (фон: только 255), `INVALID_ARGUMENT`.

**Ограничения:** для групп opacity применяется к изолированному проходу группы; для clip group opacity базового слоя применяется к группе целиком; эффективная формула — `05` §3.3.

**Пример вызова:**

```json
{ "name": "set_layer_opacity", "arguments": { "document_id": "doc_01J9Z3K7", "layer_id": "lyr_01J9ZA2B", "opacity": 200 } }
```

---

### 3.13. `set_layer_blend_mode`

**Группа:** Layer · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false`, `idempotentHint:true` · **Транзакция:** авто-транзакция/`transaction_id`; `SetLayerProperty`.

**Назначение:** установить режим наложения слоя/группы (19 режимов).

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id", "layer_id", "blend_mode"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "layer_id": { "$ref": "#/$defs/LayerId" },
    "blend_mode": { "$ref": "#/$defs/BlendMode" },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, layer_id, blend_mode, revision, undo_entry_id: string|null}`.

**Ошибки:** общие мутирующие + `LAYER_NOT_FOUND`, `LAYER_LOCKED`, `CONFLICT` (фон: только `normal`), `INVALID_ARGUMENT` (неизвестный режим).

**Ограничения:** все 19 режимов поддерживаются CPU-эталоном; для clipping-слоя blend применяется внутри clip group; для групп — к изолированному проходу; формулы — `10` §4.

**Пример вызова:**

```json
{ "name": "set_layer_blend_mode", "arguments": { "document_id": "doc_01J9Z3K7", "layer_id": "lyr_01J9ZA2B", "blend_mode": "multiply" } }
```

---

### 3.14. `get_layers`

**Группа:** Layer · **Аннотации:** `readOnlyHint:true` · **Транзакция:** чтение (с `transaction_id` владельца — staged-состояние).

**Назначение:** получить слои документа (дерево/страница) с основными свойствами.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "parent_id": { "$ref": "#/$defs/LayerId", "description": "Если задан — только прямые дети этой группы; иначе обход от корня." },
    "depth": { "type": "integer", "minimum": -1, "maximum": 32, "default": -1, "description": "-1 — вся глубина; 1..32 — ограничение глубины обхода." },
    "include_hidden": { "type": "boolean", "default": true, "description": "false — исключать слои с visible=false (и потомков скрытых групп)." },
    "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 50 },
    "cursor": { "type": "string", "maxLength": 1024 },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, revision, staged?: boolean, layers: [{id, parent_id: LayerId|null, kind, name, order, visible, locked, background, continuous, collapsed, opacity, blend_mode, clipping, has_children: boolean, cel_count?: integer}], total: integer, next_cursor?: string, warnings: Warnings}`.

**Ошибки:** `DOCUMENT_NOT_FOUND`, `NO_ACTIVE_DOCUMENT`, `LAYER_NOT_FOUND` (parent), `TRANSACTION_NOT_OWNER`, `INVALID_ARGUMENT` (курсор/параметры), `PERMISSION_DENIED`, `RATE_LIMITED`.

**Ограничения:** порядок — depth-first, siblings по возрастанию `order` (снизу вверх), родитель перед детьми; пагинация курсором по этому порядку (курсор привязан к ревизии/параметрам обхода; несовпадение → `INVALID_ARGUMENT`); `cel_count` — число cel’ов слоя по всем кадрам (для групп — 0).

**Пример вызова:**

```json
{ "name": "get_layers", "arguments": { "document_id": "doc_01J9Z3K7", "depth": -1, "include_hidden": true, "limit": 50 } }
```

## 4. Drawing tools

> **Общие правила рисования (действуют для `draw_pixel`, `draw_line`, `draw_rectangle`, `draw_ellipse`, `draw_polygon`, `fill_area`, `erase_area`).**
> - Цель: `layer_id?` (по активному слою контекста) + `frame_id?`/`frame_index?` (по активному кадру контекста). Целевой cel создаётся при первой записи; координаты и результат клиппируются холстом и непустым выделением (`clip_to_selection=true` по умолчанию; параметр в MCP-схемах v1.0 не выносится — всегда включено; для игнорирования выделения используется `clear_selection`/`invert_selection` или API-параметр вне MCP).
> - Рисование запрещено на группе (`CONFLICT`, `reason="layer_is_group"`), на скрытом слое или слое со скрытым предком (`CONFLICT`, `reason="layer_hidden"`), на заблокированном слое (`LAYER_LOCKED`). Фон (`flags.background=true`) рисовать можно; прозрачные пиксели на фоне заменяются цветом фона (`background_color` контекста); частичное стирание фона не допускается.
> - `color` преобразуется в формат документа: RGBA8/Gray8A — напрямую (Gray — по формуле luma); Indexed8 — `palette_index` (если задан, с проверкой совпадения hex) либо точное/ближайшее совпадение в действующей палитре кадра (`10` §3.3–3.4). Если цвет не изменил ни одного пикселя — `meta.no_change:true`, без новой ревизии/записи истории.
> - Ответ всех пиксельных инструментов (если не указано иное): `{document_id, changed: {layer_id, frame_id, content_id, dirty_region: Rect, pixels_changed: integer}, color_used: {hex, rgba, palette_index?: integer}, warnings: Warnings}`; `meta.undo_entry_id` содержит запись, если она создана (вне общей транзакции).
> - `color_used` для `erase_area` отсутствует (вместо него `erase_mode: "clear"|"background_color"`, `cel_removed: boolean`).
> - Лимиты длины/площади/числа пикселей и времени — политики (`LIMIT_EXCEEDED`); огромные координаты вне диапазона `Point`/`Rect` отклоняются схемой (`INVALID_ARGUMENT`/`INVALID_COORDINATES`).

### 4.1. `draw_pixel`

**Группа:** Drawing · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false`, `idempotentHint:false` · **Транзакция:** авто-транзакция/`transaction_id`; `PixelContentDelta` + `SetCelContent`.

**Назначение:** нарисовать один пиксель заданным цветом в точке `(x,y)`.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id", "x", "y", "color"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "x": { "type": "integer", "minimum": 0, "maximum": 1000000, "description": "0-based X в пределах холста [0, width-1]." },
    "y": { "type": "integer", "minimum": 0, "maximum": 1000000, "description": "0-based Y в пределах холста [0, height-1]." },
    "color": { "$ref": "#/$defs/ColorValue" },
    "opacity": { "type": "integer", "minimum": 0, "maximum": 255, "default": 255 },
    "ink": { "$ref": "#/$defs/Ink" },
    "layer_id": { "$ref": "#/$defs/LayerId" },
    "frame_id": { "$ref": "#/$defs/FrameId" },
    "frame_index": { "type": "integer", "minimum": 0 },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, changed: {layer_id, frame_id, content_id, dirty_region: Rect, pixels_changed: integer}, color_used: {hex, rgba, palette_index?: integer}, warnings: Warnings}` (`meta.no_change` при отсутствии изменений).

**Ошибки:** общие мутирующие + `OUT_OF_BOUNDS` (координаты вне холста; `details {x, y, canvas}`), `LAYER_NOT_FOUND`, `FRAME_NOT_FOUND`, `LAYER_LOCKED`, `CONFLICT` (группа/скрытый слой/ограничения фона), `INVALID_COLOR`, `COLOR_MISMATCH`, `INVALID_PALETTE_INDEX`, `UNSUPPORTED_COLOR_MODE`, `UNSUPPORTED_PARAMETER` (`ink` вне `normal|copy` — отклоняется схемой).

**Ограничения и условия:** координаты обязаны быть внутри холста (в отличие от фигур/линий, где допускается клиппинг); `opacity=0` → `no_change`; при непустом выделении пиксель вне маски → `no_change`; для indexed `opacity<255` не создаёт полупрозрачных пикселей (индекс + предупреждение `INDEXED_OPACITY_APPROXIMATED` в `warnings`), для `ink="copy"` цвет заменяет пиксель полностью (alpha из `color`/`opacity` для RGBA — `mul8(alpha, opacity)`? — **правило:** `copy` записывает цвет как есть, `opacity` для `copy` игнорируется, кроме RGBA, где итоговая альфа = `mul8(color.a, opacity)`; для indexed `copy` записывает индекс).

**Пример вызова:**

```json
{ "name": "draw_pixel", "arguments": { "document_id": "doc_01J9Z3K7", "layer_id": "lyr_01J9ZA2B", "frame_index": 0, "x": 12, "y": 7, "color": { "hex": "#FF3366FF" }, "opacity": 255, "ink": "normal" } }
```

---

### 4.2. `draw_line`

**Группа:** Drawing · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false` · **Транзакция:** авто-транзакция/`transaction_id`; один `PixelContentDelta`.

**Назначение:** нарисовать прямую линию между двумя точками квадратной кистью ширины `width` (Bresenham; опционально pixel-perfect).

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id", "from", "to", "color"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "from": { "$ref": "#/$defs/Point" },
    "to": { "$ref": "#/$defs/Point" },
    "color": { "$ref": "#/$defs/ColorValue" },
    "width": { "type": "integer", "minimum": 1, "maximum": 256, "default": 1, "description": "Ширина кисти в пикселях (квадратная кисть)." },
    "opacity": { "type": "integer", "minimum": 0, "maximum": 255, "default": 255 },
    "ink": { "$ref": "#/$defs/Ink" },
    "pixel_perfect": { "type": "boolean", "default": false, "description": "Убирать одиночные «уголки» (L-образные изломы) при width=1." },
    "layer_id": { "$ref": "#/$defs/LayerId" },
    "frame_id": { "$ref": "#/$defs/FrameId" },
    "frame_index": { "type": "integer", "minimum": 0 },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** как в §4 (общий ответ пиксельных инструментов).

**Ошибки:** общие мутирующие + `LAYER_NOT_FOUND`, `FRAME_NOT_FOUND`, `LAYER_LOCKED`, `CONFLICT`, `INVALID_COLOR`, `COLOR_MISMATCH`, `INVALID_PALETTE_INDEX`, `UNSUPPORTED_COLOR_MODE`, `LIMIT_EXCEEDED` (длина/ширина/область), `INVALID_ARGUMENT` (`width` вне диапазона), `INVALID_COORDINATES` (выход за допустимый диапазон).

**Ограничения и условия:** `from`/`to` могут быть вне холста — линия клиппируется по холсту и выделению; длина линии и площадь кисти ограничены политикой (`LIMIT_EXCEEDED`); `pixel_perfect` действует только при `width=1` (при `width>1` игнорируется без ошибки? — **правило:** игнорируется с предупреждением `PIXEL_PERFECT_IGNORED`); `from == to` рисует один отпечаток кисти; одна линия = один `PixelDraft` (тайлы копируются один раз).

**Пример вызова:**

```json
{ "name": "draw_line", "arguments": { "document_id": "doc_01J9Z3K7", "from": { "x": 4, "y": 4 }, "to": { "x": 59, "y": 40 }, "color": { "hex": "#F4F4F4FF" }, "width": 2, "pixel_perfect": false } }
```

---

### 4.3. `draw_rectangle`

**Группа:** Drawing · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false` · **Транзакция:** авто-транзакция/`transaction_id`; один `PixelContentDelta`.

**Назначение:** нарисовать прямоугольник: контур толщиной `width` или залитый (`filled=true`).

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id", "color"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "rect": { "$ref": "#/$defs/Rect", "description": "Прямоугольник {x,y,width,height}. Задаётся либо rect, либо пара from+to." },
    "from": { "$ref": "#/$defs/Point", "description": "Первый угол (вместе с to)." },
    "to": { "$ref": "#/$defs/Point", "description": "Противоположный угол (вместе с from)." },
    "filled": { "type": "boolean", "default": false },
    "color": { "$ref": "#/$defs/ColorValue" },
    "width": { "type": "integer", "minimum": 1, "maximum": 256, "default": 1, "description": "Толщина контура (игнорируется при filled=true)." },
    "opacity": { "type": "integer", "minimum": 0, "maximum": 255, "default": 255 },
    "ink": { "$ref": "#/$defs/Ink" },
    "layer_id": { "$ref": "#/$defs/LayerId" },
    "frame_id": { "$ref": "#/$defs/FrameId" },
    "frame_index": { "type": "integer", "minimum": 0 },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** как в §4.

**Ошибки:** общие мутирующие + `LAYER_NOT_FOUND`, `FRAME_NOT_FOUND`, `LAYER_LOCKED`, `CONFLICT`, `INVALID_COLOR`, `COLOR_MISMATCH`, `INVALID_PALETTE_INDEX`, `UNSUPPORTED_COLOR_MODE`, `INVALID_ARGUMENT` (нет ни `rect`, ни пары `from`+`to`; заданы оба способа; `width` вне диапазона), `LIMIT_EXCEEDED`.

**Ограничения и условия:** `corner_radius` и `rotation` **не входят** в v1.0 (отсутствуют в схеме; передача → `INVALID_ARGUMENT`); нормализация `from`/`to` (min/max по осям); `filled=true` заливает весь прямоугольник (включая границы); контур толщиной `width` занимает пиксели, отстоящие от границы менее чем на `width` внутрь (для `width=1` — ровно граничные пиксели); координаты могут выходить за холст (клиппинг); `width/height` прямоугольника — целые ≥1; один `PixelDraft`: заливка построчными `writeSpan`.

**Пример вызова:**

```json
{ "name": "draw_rectangle", "arguments": { "document_id": "doc_01J9Z3K7", "rect": { "x": 8, "y": 8, "width": 24, "height": 16 }, "filled": true, "color": { "hex": "#5D275DFF" } } }
```

---

### 4.4. `draw_ellipse`

**Группа:** Drawing · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false` · **Транзакция:** авто-транзакция/`transaction_id`; один `PixelContentDelta`.

**Назначение:** нарисовать эллипс (контур толщиной `width` или залитый), вписанный в ограничивающий прямоугольник.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id", "color"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "rect": { "$ref": "#/$defs/Rect", "description": "Ограничивающий прямоугольник. Задаётся либо rect, либо пара from+to." },
    "from": { "$ref": "#/$defs/Point" },
    "to": { "$ref": "#/$defs/Point" },
    "filled": { "type": "boolean", "default": false },
    "color": { "$ref": "#/$defs/ColorValue" },
    "width": { "type": "integer", "minimum": 1, "maximum": 256, "default": 1, "description": "Толщина контура (игнорируется при filled=true)." },
    "opacity": { "type": "integer", "minimum": 0, "maximum": 255, "default": 255 },
    "ink": { "$ref": "#/$defs/Ink" },
    "layer_id": { "$ref": "#/$defs/LayerId" },
    "frame_id": { "$ref": "#/$defs/FrameId" },
    "frame_index": { "type": "integer", "minimum": 0 },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** как в §4.

**Ошибки:** общие мутирующие + `LAYER_NOT_FOUND`, `FRAME_NOT_FOUND`, `LAYER_LOCKED`, `CONFLICT`, `INVALID_COLOR`, `COLOR_MISMATCH`, `INVALID_PALETTE_INDEX`, `UNSUPPORTED_COLOR_MODE`, `INVALID_ARGUMENT` (способ задания rect/from/to; `width`), `LIMIT_EXCEEDED`.

**Ограничения и условия:** `rotation` не входит в v1.0; эллипс вписан в `rect` (ширина/высота 1 даёт одну точку/линию — вырожденные случаи детерминированы и покрыты golden-тестами); `filled=true` — построчная заливка (scanline по строкам ограничивающего прямоугольника); контур толщиной `width` (растеризация по срединной точке/параметрическая с фиксированными правилами для чётных/нечётных размеров); клиппинг холстом/выделением.

**Пример вызова:**

```json
{ "name": "draw_ellipse", "arguments": { "document_id": "doc_01J9Z3K7", "from": { "x": 10, "y": 10 }, "to": { "x": 49, "y": 39 }, "filled": false, "width": 2, "color": { "hex": "#FFCD75FF" } } }
```

---

### 4.5. `draw_polygon`

**Группа:** Drawing · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false` · **Транзакция:** авто-транзакция/`transaction_id`; один `PixelContentDelta`.

**Назначение:** нарисовать многоугольник: залитый (`filled=true`, по умолчанию) или контур (`filled=false`) по списку вершин.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id", "points", "color"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "points": { "type": "array", "minItems": 3, "maxItems": 1024, "items": { "$ref": "#/$defs/Point" } },
    "closed": { "type": "boolean", "default": true, "description": "Замкнуть контур (последняя вершина соединяется с первой). Для filled=true обязательно true." },
    "filled": { "type": "boolean", "default": true },
    "color": { "$ref": "#/$defs/ColorValue" },
    "width": { "type": "integer", "minimum": 1, "maximum": 256, "default": 1, "description": "Толщина контура при filled=false." },
    "opacity": { "type": "integer", "minimum": 0, "maximum": 255, "default": 255 },
    "ink": { "$ref": "#/$defs/Ink" },
    "layer_id": { "$ref": "#/$defs/LayerId" },
    "frame_id": { "$ref": "#/$defs/FrameId" },
    "frame_index": { "type": "integer", "minimum": 0 },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** как в §4.

**Ошибки:** общие мутирующие + `LAYER_NOT_FOUND`, `FRAME_NOT_FOUND`, `LAYER_LOCKED`, `CONFLICT`, `INVALID_COLOR`, `COLOR_MISMATCH`, `INVALID_PALETTE_INDEX`, `UNSUPPORTED_COLOR_MODE`, `INVALID_ARGUMENT` (`points` <3, не целые, `filled=true` при `closed=false`), `LIMIT_EXCEEDED` (число точек/площадь/время).

**Ограничения и условия:** заливка — scanline с правилом **even-odd** (самопересечения допустимы, детерминированы); контур — отрезки между последовательными вершинами (и замыкающий при `closed=true`) кистью `width`; вершины могут выходить за холст (клиппинг); `closed=false` + `filled=true` → `INVALID_ARGUMENT`; результат — один `PixelDraft`.

**Пример вызова:**

```json
{ "name": "draw_polygon", "arguments": { "document_id": "doc_01J9Z3K7", "points": [{ "x": 20, "y": 5 }, { "x": 35, "y": 28 }, { "x": 5, "y": 28 }], "filled": true, "color": { "hex": "#38B764FF" } } }
```

---

### 4.6. `fill_area`

**Группа:** Drawing · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false` · **Транзакция:** авто-транзакция/`transaction_id`; один `PixelContentDelta`.

**Назначение:** залить связную или несвязную область цветов с допуском (Paint Bucket), начиная с точки `(x,y)`.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id", "x", "y", "color"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "x": { "type": "integer", "minimum": 0, "maximum": 1000000, "description": "Стартовый пиксель (в пределах холста)." },
    "y": { "type": "integer", "minimum": 0, "maximum": 1000000 },
    "color": { "$ref": "#/$defs/ColorValue" },
    "tolerance": { "type": "integer", "minimum": 0, "maximum": 255, "default": 0, "description": "0 — точное совпадение; сравнение по каналам (RGBA: R,G,B,A; Gray: V,A; Indexed: индекс)." },
    "contiguous": { "type": "boolean", "default": true, "description": "true — только связная область; false — все подходящие пиксели холста/выделения." },
    "connectivity": { "type": "integer", "enum": [4, 8], "default": 4 },
    "source": { "type": "string", "enum": ["active_layer", "visible_composite"], "default": "active_layer", "description": "По какому изображению определяется область: целевой cel или видимый композит кадра." },
    "opacity": { "type": "integer", "minimum": 0, "maximum": 255, "default": 255 },
    "ink": { "$ref": "#/$defs/Ink" },
    "layer_id": { "$ref": "#/$defs/LayerId" },
    "frame_id": { "$ref": "#/$defs/FrameId" },
    "frame_index": { "type": "integer", "minimum": 0 },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** как в §4.

**Ошибки:** общие мутирующие + `OUT_OF_BOUNDS` (стартовая точка вне холста), `LAYER_NOT_FOUND`, `FRAME_NOT_FOUND`, `LAYER_LOCKED`, `CONFLICT` (группа/скрытый слой), `INVALID_COLOR`, `COLOR_MISMATCH`, `INVALID_PALETTE_INDEX`, `UNSUPPORTED_COLOR_MODE`, `INVALID_ARGUMENT` (`connectivity`/`tolerance`), `LIMIT_EXCEEDED` (область/время).

**Ограничения и условия:** `source="active_layer"` — сравнение по пикселям целевого cel’а (отсутствующий cel — прозрачная область; для indexed — по индексам с учётом `transparentIndex`); `source="visible_composite"` — по композиту кадра без onion/preview/staging (reference-слои исключены; видимость/blend/opacity учитываются), запись — в целевой слой; при `contiguous=false` заливаются все подходящие пиксели в пределах холста и выделения; `clip_to_selection` ограничивает и выборку, и запись; результат — построчные `writeSpan`; `tolerance=0` и полное совпадение с цветом заливки → `no_change`.

**Пример вызова:**

```json
{ "name": "fill_area", "arguments": { "document_id": "doc_01J9Z3K7", "x": 20, "y": 20, "color": { "hex": "#29366FFF" }, "tolerance": 0, "contiguous": true, "connectivity": 4, "source": "active_layer" } }
```

---

### 4.7. `erase_area`

**Группа:** Drawing · **Аннотации:** `readOnlyHint:false`, `destructiveHint:true` · **Транзакция:** авто-транзакция/`transaction_id`; `PixelContentDelta` (+ `RemoveCel`, если cel стал пуст).

**Назначение:** стереть прямоугольную область целевого cel’а (очистка пикселей; на фоновом слое — заполнение цветом фона контекста).

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id", "rect"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "rect": { "$ref": "#/$defs/Rect" },
    "opacity": { "type": "integer", "minimum": 0, "maximum": 255, "default": 255, "description": "255 — полная очистка; 0..254 — только RGBA8/Gray8A (уменьшение альфы); для indexed и фона допускается только 255." },
    "layer_id": { "$ref": "#/$defs/LayerId" },
    "frame_id": { "$ref": "#/$defs/FrameId" },
    "frame_index": { "type": "integer", "minimum": 0 },
    "confirm": { "type": "boolean", "default": false, "description": "Явное подтверждение (если разрешено политикой); иначе elicitation/MRTR или NEEDS_CONFIRMATION." },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, changed: {layer_id, frame_id, content_id?, dirty_region: Rect, pixels_changed: integer}, erase_mode: "clear" | "background_color", cel_removed: boolean, warnings: Warnings}`.

**Ошибки:** общие мутирующие + `LAYER_NOT_FOUND`, `FRAME_NOT_FOUND`, `LAYER_LOCKED`, `CONFLICT` (группа/скрытый слой), `INVALID_ARGUMENT` (`rect`), `UNSUPPORTED_PARAMETER` (`opacity != 255` для indexed или фона), `NEEDS_CONFIRMATION`, `LIMIT_EXCEEDED`.

**Ограничения и условия:**

- `rect` клиппируется холстом и выделением; если пересечение пусто или стирать нечего → `meta.no_change:true`.
- Обычный слой: RGBA8 — при `opacity=255` пиксель `(0,0,0,0)`, при `opacity<255` `A' = mul8(A, 255 - opacity)`, RGB не меняются (при `A'=0` RGB=0); Gray8A — аналогично для A (V сохраняется при A'>0, иначе 0); Indexed8 — `transparentIndex` (только `opacity=255`).
- Фон: заполнение цветом `background_color` из контекста (непрозрачным), `erase_mode="background_color"`; `opacity` только 255.
- Если после стирания все пиксели cel’а пусты — cel удаляется (`cel_removed:true`, `content_id` может отсутствовать в `changed`), семантика пустого cel’а и его отсутствия одинакова.
- Подтверждение — как в §1.5 (destructive). Undo восстанавливает пиксели/cel.

**Пример вызова:**

```json
{ "name": "erase_area", "arguments": { "document_id": "doc_01J9Z3K7", "layer_id": "lyr_01J9ZA2B", "rect": { "x": 0, "y": 0, "width": 16, "height": 16 }, "opacity": 255 } }
```

---

### 4.8. `get_pixel`

**Группа:** Drawing **и** Inspection (один инструмент; в `tools/list` присутствует один раз, в порядке группы Drawing) · **Аннотации:** `readOnlyHint:true`, `idempotentHint:true` · **Транзакция:** чтение (без композиции; с `transaction_id` владельца — staged-состояние).

**Назначение:** получить значение пикселя целевого cel’а (слоя/кадра) в точке `(x,y)` — без смешения слоёв. Для цвета композита используется `sample_color`.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id", "x", "y"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "x": { "type": "integer", "minimum": 0, "maximum": 1000000 },
    "y": { "type": "integer", "minimum": 0, "maximum": 1000000 },
    "layer_id": { "$ref": "#/$defs/LayerId", "description": "Целевой слой (image/reference); по умолчанию активный слой контекста." },
    "frame_id": { "$ref": "#/$defs/FrameId" },
    "frame_index": { "type": "integer", "minimum": 0 },
    "transaction_id": { "$ref": "#/$defs/TransactionId", "description": "Чтение staged-состояния владельца транзакции (read-your-writes)." },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, revision, staged?: boolean, pixel: {x, y, format: "rgba8"|"indexed8"|"gray8a", empty: boolean, color: {hex, rgba, palette_index?: integer}, alpha: integer, layer_id, frame_id, content_id?: ContentId}, warnings: Warnings}`.

**Ошибки:** общие читающие + `OUT_OF_BOUNDS` (координаты вне холста; `details {x, y, canvas}`), `LAYER_NOT_FOUND`, `FRAME_NOT_FOUND`, `TRANSACTION_NOT_OWNER`, `INVALID_ARGUMENT` (слой — группа: `reason="layer_is_group"`), `INVALID_ARGUMENT` (`frame_id` и `frame_index` одновременно).

**Ограничения и условия:**

- Возвращает пиксель без смешения: если cel’а нет или пиксель пуст — `empty:true`, `color` прозрачный (`#00000000`; для indexed — `palette_index = transparentIndex`, `hex:"#00000000"`), `alpha:0`.
- Для indexed непустой пиксель содержит `palette_index` и `hex`/`rgba` записи палитры (с учётом её alpha; если alpha записи 0 — `empty:true`? — **правило:** `empty:true` только если cel отсутствует, тайл пуст или индекс == `transparentIndex`; запись с alpha=0 без `transparentIndex` даёт `empty:false`, `alpha:0`, `hex:"#RRGGBB00"`).
- Не принимает `source="composite"`; для композита — `sample_color`.
- Координаты за пределами холста → `OUT_OF_BOUNDS` (не `empty:true`).
- Staged-чтение доступно только владельцу `transaction_id` (иначе `TRANSACTION_NOT_OWNER`).

**Пример вызова:**

```json
{ "name": "get_pixel", "arguments": { "document_id": "doc_01J9Z3K7", "layer_id": "lyr_01J9ZA2B", "frame_index": 0, "x": 12, "y": 7 } }
```

---

### 4.9. `sample_color`

**Группа:** Drawing · **Аннотации:** `readOnlyHint:true`, `idempotentHint:true` · **Транзакция:** чтение; документ и контекст не меняет.

**Назначение:** пипетка — получить цвет в точке из композита кадра или из конкретного слоя (Eyedropper). Возвращает `PickedColor`; не изменяет FG/BG и документ.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id", "x", "y"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "x": { "type": "integer", "minimum": 0, "maximum": 1000000 },
    "y": { "type": "integer", "minimum": 0, "maximum": 1000000 },
    "source": { "type": "string", "enum": ["composite", "active_layer"], "default": "composite" },
    "layer_id": { "$ref": "#/$defs/LayerId", "description": "Целевой слой для source=\"active_layer\"; по умолчанию активный слой контекста." },
    "frame_id": { "$ref": "#/$defs/FrameId" },
    "frame_index": { "type": "integer", "minimum": 0 },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, revision, picked: {color: {hex, rgba, palette_index?: integer}, format, alpha: integer, transparent: boolean, source, layer_id?: LayerId, frame_id: FrameId, pixel: {x, y}}, warnings: Warnings}`.

**Ошибки:** общие читающие + `OUT_OF_BOUNDS` (вне холста), `LAYER_NOT_FOUND`, `FRAME_NOT_FOUND`, `INVALID_ARGUMENT` (слой-группа для `active_layer`, одновременно `frame_id` и `frame_index`).

**Ограничения и условия:**

- `source="composite"`: цвет финального композита кадра (видимые слои, blend/opacity/clipping; reference-слои исключены; onion skin, preview-оверлеи и staging-транзакции **не** учитываются). Прозрачный результат → `transparent:true`, `alpha:0`, `#00000000`; для indexed-документа при точном попадании в индекс записи — `palette_index`, иначе (смешение цветов) только `hex`/`rgba`.
- `source="active_layer"`: пиксель целевого cel’а (как `get_pixel`): для indexed возвращает `palette_index`; отсутствие cel’а/пустой пиксель → `transparent:true`.
- Контекст (FG/BG) не изменяется; для изменения — `set_foreground_color`/`set_background_color` (в UI пипетка обновляет контекст отдельным действием).

**Пример вызова:**

```json
{ "name": "sample_color", "arguments": { "document_id": "doc_01J9Z3K7", "x": 12, "y": 7, "source": "composite", "frame_index": 0 } }
```

---

## 5. Selection tools

> **Общие правила выделения.** Маска — битовая в координатах холста; пустая маска = нет выделения. Все операции изменяют `Selection` документа (команда `SetSelection`), входят в историю (`affectsContent=false`, не делают документ «несохранённым»), не меняют пиксели (кроме `move_selection`/`delete_selection_content`, которые меняют и маску/пиксели). Общие ошибки мутирующих — §1.4. Формат ответа `selection`: `{non_empty: boolean, bounds: Rect|null, mask_revision: integer}`.

### 5.1. `create_selection`

**Группа:** Selection · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false` · **Транзакция:** авто-транзакция/`transaction_id`; `SetSelection`.

**Назначение:** создать или изменить выделение фигурой, диапазоном цветов или «весь холст».

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id", "shape"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "shape": {
      "oneOf": [
        { "type": "object", "additionalProperties": false, "required": ["type", "x", "y", "width", "height"], "properties": { "type": { "const": "rectangle" }, "x": { "type": "integer" }, "y": { "type": "integer" }, "width": { "type": "integer", "minimum": 1 }, "height": { "type": "integer", "minimum": 1 } } },
        { "type": "object", "additionalProperties": false, "required": ["type", "x", "y", "width", "height"], "properties": { "type": { "const": "ellipse" }, "x": { "type": "integer" }, "y": { "type": "integer" }, "width": { "type": "integer", "minimum": 1 }, "height": { "type": "integer", "minimum": 1 } } },
        { "type": "object", "additionalProperties": false, "required": ["type", "points"], "properties": { "type": { "const": "polygon" }, "points": { "type": "array", "minItems": 3, "maxItems": 1024, "items": { "$ref": "#/$defs/Point" } }, "closed": { "const": true, "default": true } } },
        { "type": "object", "additionalProperties": false, "required": ["type", "x", "y"], "properties": { "type": { "const": "color_range" }, "x": { "type": "integer" }, "y": { "type": "integer" }, "tolerance": { "type": "integer", "minimum": 0, "maximum": 255, "default": 0 }, "contiguous": { "type": "boolean", "default": true }, "connectivity": { "type": "integer", "enum": [4, 8], "default": 4 }, "source": { "type": "string", "enum": ["active_layer", "visible_composite"], "default": "active_layer" } } },
        { "type": "object", "additionalProperties": false, "required": ["type"], "properties": { "type": { "const": "all" } } }
      ]
    },
    "operation": { "type": "string", "enum": ["replace", "add", "subtract", "intersect"], "default": "replace" },
    "layer_id": { "$ref": "#/$defs/LayerId", "description": "Целевой слой для color_range с source=active_layer (по умолчанию активный слой контекста)." },
    "frame_id": { "$ref": "#/$defs/FrameId" },
    "frame_index": { "type": "integer", "minimum": 0 },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, selection: {non_empty, bounds: Rect|null, mask_revision}, changed_region: Rect|null, revision, undo_entry_id: string|null, warnings: Warnings}` (`meta.no_change` при неизменной маске).

**Ошибки:** общие мутирующие + `INVALID_ARGUMENT` (неизвестный `shape.type`, невалидная фигура, `operation`), `OUT_OF_BOUNDS` (`color_range`: стартовая точка вне холста), `LAYER_NOT_FOUND`, `FRAME_NOT_FOUND`, `UNSUPPORTED_PARAMETER` (`anti_alias`, `feather`), `LIMIT_EXCEEDED` (точек/область/время).

**Ограничения и условия:** фигуры клиппируются холстом (координаты могут выходить за холст); `polygon` замыкается всегда; `ellipse` — как в `draw_ellipse` (заливка, не контур); `color_range` — flood fill по цвету (правила как у `fill_area`, `contiguous=false` — все подходящие пиксели; результат — маска, пиксели не меняются), `operation` комбинирует новую маску с текущей (`replace` заменяет; пустой результат → пустая маска); `shape.type="all"` — весь холст; `feather`/`anti_alias` не поддерживаются в v1.0 (схемой не принимаются).

**Пример вызова:**

```json
{ "name": "create_selection", "arguments": { "document_id": "doc_01J9Z3K7", "shape": { "type": "rectangle", "x": 8, "y": 8, "width": 32, "height": 32 }, "operation": "replace" } }
```

---

### 5.2. `clear_selection`

**Группа:** Selection · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false`, `idempotentHint:true` · **Транзакция:** авто-транзакция/`transaction_id`; `SetSelection`.

**Назначение:** снять выделение (сделать маску пустой).

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, selection: {non_empty: false, bounds: null, mask_revision}, revision, undo_entry_id: string|null}` (`meta.no_change:true`, если выделения не было).

**Ошибки:** общие мутирующие.

**Ограничения:** пустое выделение → `no_change`; запись истории не создаётся.

**Пример вызова:** `{ "name": "clear_selection", "arguments": { "document_id": "doc_01J9Z3K7" } }`

---

### 5.3. `invert_selection`

**Группа:** Selection · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false` · **Транзакция:** авто-транзакция/`transaction_id`; `SetSelection`.

**Назначение:** инвертировать выделение в пределах холста.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, selection: {non_empty, bounds: Rect|null, mask_revision}, revision, undo_entry_id: string|null}`.

**Ошибки:** общие мутирующие.

**Ограничения:** инверсия пустого выделения (нет выделения) даёт выделение всего холста; инверсия полного холста даёт пустую маску (`non_empty:false`). Пиксели не меняются.

**Пример вызова:** `{ "name": "invert_selection", "arguments": { "document_id": "doc_01J9Z3K7" } }`

---

### 5.4. `move_selection`

**Группа:** Selection · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false` · **Транзакция:** авто-транзакция/`transaction_id`; `PixelContentDelta` (если пиксели изменились) + `SetSelection`.

**Назначение:** переместить выделенные пиксели целевого cel’а на `(dx,dy)` (режим `pixels` инструмента Move); маска выделения сдвигается вместе с пикселями и клиппируется холстом.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id", "dx", "dy"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "dx": { "type": "integer", "minimum": -1000000, "maximum": 1000000 },
    "dy": { "type": "integer", "minimum": -1000000, "maximum": 1000000 },
    "layer_id": { "$ref": "#/$defs/LayerId", "description": "Целевой слой (по умолчанию активный слой контекста)." },
    "frame_id": { "$ref": "#/$defs/FrameId" },
    "frame_index": { "type": "integer", "minimum": 0 },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, changed: {layer_id, frame_id, content_id?, dirty_region: Rect, pixels_changed: integer}, selection: {non_empty, bounds: Rect|null, mask_revision}, revision, undo_entry_id: string|null, warnings: Warnings}`.

**Ошибки:** общие мутирующие + `NO_SELECTION` (выделение пусто; `details.reason="empty_selection"`), `LAYER_NOT_FOUND`, `FRAME_NOT_FOUND`, `LAYER_LOCKED`, `CONFLICT` (слой-группа, скрытый слой, **фоновый слой** — `details.reason="background_layer"`), `INVALID_ARGUMENT` (|dx| или |dy| > 1 000 000), `LIMIT_EXCEEDED`.

**Ограничения и условия:**

- Требуется непустое выделение (`NO_SELECTION`); `(dx,dy) = (0,0)` → `meta.no_change:true`.
- Алгоритм: снимок выделенных пикселей целевого cel’а (с учётом маски) → очистка исходной области (правила стирания; фон запрещён) → вставка со сдвигом с клиппингом холстом (вышедшая за холст часть отбрасывается) → маска сдвигается на `(dx,dy)` и клиппируется холстом.
- Другие cel’ы, включая связанные общим `contentId` (linked cels), не затрагиваются (CoW-разрыв только для целевого cel’а).
- Если в выделении нет ни одного непустого пикселя (или cel’а нет), пиксели не меняются, но маска всё равно сдвигается (если это меняет маску — операция не no-op; `meta.no_change` только если ни пиксели, ни маска не изменились). `[Р]`
- Move всего cel’а (изменение `x,y`) через MCP v1.0 недоступен (нет инструмента; API — `move_layer_content`).

**Пример вызова:**

```json
{ "name": "move_selection", "arguments": { "document_id": "doc_01J9Z3K7", "layer_id": "lyr_01J9ZA2B", "frame_index": 0, "dx": 4, "dy": -2 } }
```

---

### 5.5. `delete_selection_content`

**Группа:** Selection · **Аннотации:** `readOnlyHint:false`, `destructiveHint:true` · **Транзакция:** авто-транзакция/`transaction_id`; `PixelContentDelta` (+ `RemoveCel`).

**Назначение:** очистить пиксели целевого cel’а в пределах текущего выделения (delete selection content).

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "layer_id": { "$ref": "#/$defs/LayerId" },
    "frame_id": { "$ref": "#/$defs/FrameId" },
    "frame_index": { "type": "integer", "minimum": 0 },
    "confirm": { "type": "boolean", "default": false, "description": "Явное подтверждение (если разрешено политикой); иначе elicitation/MRTR или NEEDS_CONFIRMATION." },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, changed: {layer_id, frame_id, content_id?, dirty_region: Rect, pixels_changed: integer}, cel_removed: boolean, selection: {non_empty, bounds: Rect|null, mask_revision}, revision, undo_entry_id: string|null, warnings: Warnings}`.

**Ошибки:** общие мутирующие + `NO_SELECTION`, `LAYER_NOT_FOUND`, `FRAME_NOT_FOUND`, `LAYER_LOCKED`, `CONFLICT` (слой-группа, скрытый слой), `NEEDS_CONFIRMATION`, `LIMIT_EXCEEDED`.

**Ограничения и условия:**

- Требуется непустое выделение (`NO_SELECTION`); маска **не** сбрасывается (остаётся как была).
- Очистка замаскированных пикселей: RGBA8 → `(0,0,0,0)`, Gray8A → `(0,0)`, Indexed8 → `transparentIndex`; на фоновом слое — заполнение `background_color` из контекста (маска), `erase_mode` не возвращается (фон не очищается до прозрачности).
- Нет cel’а или нечего менять → `meta.no_change:true`; полностью пустой cel удаляется (`cel_removed:true`).
- Подтверждение — по §1.5 (destructive). Undo восстанавливает пиксели/cel.

**Пример вызова:**

```json
{ "name": "delete_selection_content", "arguments": { "document_id": "doc_01J9Z3K7", "layer_id": "lyr_01J9ZA2B", "frame_index": 0, "confirm": true } }
```

---

## 6. Animation tools

> **Общие правила анимации.** Кадры адресуются `frame_id`/`frame_index` (0-based, взаимоисключающе); если не указаны и операция допускает — активный кадр контекста. Теги ссылаются на `FrameId`; границы включительны; `repeat=0` = бесконечно в playback (для экспорта — см. `export_gif`/`export_spritesheet`). Воспроизведение и onion skin не мутируют документ (в MCP инструменты playback не входят — это view-состояние клиента/UI). Общие ошибки мутирующих — §1.4.

### 6.1. `create_frame`

**Группа:** Animation · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false` · **Транзакция:** авто-транзакция/`transaction_id`; `AddFrame` (+ `AddCel`/`PixelContentDelta` при `source`); одна запись.

**Назначение:** создать новый кадр (пустой или с копированием/связыванием cel’ов из существующего кадра).

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "at_index": { "type": "integer", "minimum": 0, "description": "Позиция вставки 0..frame_count; по умолчанию — в конец." },
    "source": {
      "type": "object", "additionalProperties": false, "required": ["mode"],
      "description": "Если задан — новый кадр получает cel’ы из указанного кадра (frame_id или frame_index; по умолчанию — активный кадр контекста).",
      "properties": {
        "frame_id": { "$ref": "#/$defs/FrameId" },
        "frame_index": { "type": "integer", "minimum": 0 },
        "mode": { "type": "string", "enum": ["copy", "link"] }
      }
    },
    "duration_ms": { "type": "integer", "minimum": 1, "maximum": 65535, "description": "По умолчанию: длительность источника (если source задан) или 100." },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, frame_id, index: integer, duration_ms, inserted_at: integer, cels_created: integer, animation: {frame_count, total_duration_ms}, revision, undo_entry_id: string|null, warnings: Warnings}`.

**Ошибки:** общие мутирующие + `FRAME_NOT_FOUND` (источник), `INVALID_ARGUMENT` (`at_index` вне 0..frame_count; `frame_id`+`frame_index` одновременно; `duration_ms`), `LIMIT_EXCEEDED` (лимит кадров/cel’ов).

**Ограничения и условия:** без `source` — пустой кадр (cel’ов нет); `mode="link"` — новые cel’ы ссылаются на те же `contentId` (placement копируется, но независим: linked cels в Pixora разделяют только пиксели); `mode="copy"` — новые `contentId` (CoW-копия); вставка нового кадра **не** расширяет теги; индексы последующих кадров сдвигаются, `FrameId` стабильны; новые cel’ы получают `layerId`/`frameId` нового кадра и placement источника.

**Пример вызова:**

```json
{ "name": "create_frame", "arguments": { "document_id": "doc_01J9Z3K7", "at_index": 1, "source": { "frame_index": 0, "mode": "copy" }, "duration_ms": 120 } }
```

---

### 6.2. `delete_frame`

**Группа:** Animation · **Аннотации:** `readOnlyHint:false`, `destructiveHint:true` · **Транзакция:** авто-транзакция/`transaction_id`; `RemoveFrame` (обратима; хранит кадр, cel’ы, теги, палитры).

**Назначение:** удалить кадр и все его cel’ы во всех слоях; скорректировать теги и привязки палитр.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "frame_id": { "$ref": "#/$defs/FrameId", "description": "Удаляемый кадр: ровно один из frame_id или frame_index." },
    "frame_index": { "type": "integer", "minimum": 0 },
    "confirm": { "type": "boolean", "default": false, "description": "Явное подтверждение (если разрешено политикой); иначе elicitation/MRTR или NEEDS_CONFIRMATION." },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, deleted_frame_id: FrameId, deleted_index: integer, cels_removed: integer, tags_updated: integer, tags_removed: integer, animation: {frame_count, total_duration_ms}, revision, undo_entry_id: string|null, warnings: Warnings}`.

**Ошибки:** общие мутирующие + `FRAME_NOT_FOUND`, `INVALID_ARGUMENT` (не задан или заданы оба селектора кадра), `LAST_FRAME` (нельзя удалить единственный кадр), `NEEDS_CONFIRMATION`, `LIMIT_EXCEEDED` (staging).

**Ограничения и условия:**

- Требуется явный селектор (`frame_id` или `frame_index`); оба или ни одного → `INVALID_ARGUMENT`.
- Удаляются cel’ы кадра во всех слоях; контент, на который не осталось ссылок (кроме истории/кэшей), освобождается.
- **Теги:** внутренний кадр — диапазон сужается; удалённая граница — сдвигается к ближайшему кадру внутри диапазона; если внутри не осталось кадров — тег удаляется (`tags_removed`, предупреждение `TAG_REMOVED` в `warnings`). Все теги, содержавшие кадр, считаются обновлёнными (`tags_updated`).
- **Палитры:** палитра, привязанная к удалённому `FrameId`, переносится на следующий кадр (или предыдущий, если удалён последний; для единственной палитры — на новый первый кадр).
- Destructive: подтверждение по §1.5; Undo (`RemoveFrame`) восстанавливает кадр, cel’ы, теги и палитры с прежними ID/позициями.

**Пример вызова:**

```json
{ "name": "delete_frame", "arguments": { "document_id": "doc_01J9Z3K7", "frame_index": 3, "confirm": true } }
```

---

### 6.3. `duplicate_frame`

**Группа:** Animation · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false` · **Транзакция:** авто-транзакция/`transaction_id`; `AddFrame` + `AddCel`/`PixelContentDelta` (+ `UpdateTag` при `include_in_tags=true`); одна запись.

**Назначение:** дублировать кадр (со всеми слоями) с копированием или связыванием контента.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "source_frame": {
      "type": "object", "additionalProperties": false,
      "description": "Исходный кадр: frame_id или frame_index; по умолчанию — активный кадр контекста.",
      "properties": {
        "frame_id": { "$ref": "#/$defs/FrameId" },
        "frame_index": { "type": "integer", "minimum": 0 }
      }
    },
    "insert_at": { "type": "integer", "minimum": 0, "description": "Позиция вставки 0..frame_count; по умолчанию source_index + 1." },
    "mode": { "type": "string", "enum": ["auto", "copy", "link"], "default": "auto", "description": "auto: link для слоёв с continuous=true, иначе copy." },
    "include_in_tags": { "type": "boolean", "default": false, "description": "Расширить теги, содержащие исходный кадр, на новый кадр (если вставка внутрь/на границе диапазона)." },
    "duration_ms": { "type": "integer", "minimum": 1, "maximum": 65535, "description": "По умолчанию — длительность источника." },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, frame_id, index: integer, duration_ms, cels_created: integer, linked_cels: integer, copied_cels: integer, tags_updated: integer, animation: {frame_count, total_duration_ms}, revision, undo_entry_id: string|null, warnings: Warnings}`.

**Ошибки:** общие мутирующие + `FRAME_NOT_FOUND` (источник), `INVALID_ARGUMENT` (`source_frame` с обоими селекторами; `insert_at` вне 0..frame_count), `LIMIT_EXCEEDED`.

**Ограничения и условия:**

- `mode="auto"`: для каждого слоя с cel’ом в источнике — `link`, если `flags.continuous=true`, иначе `copy`; явные `copy`/`link` имеют приоритет. Пустые ячейки не копируются.
- `link`: новые cel’ы с теми же `contentId`; `placement` (`x,y,opacity,zIndex`) копируется, но **не разделяется** — изменение позиции/opacity одного cel’а не влияет на другой; редактирование пикселей целевого cel’а создаёт новый `contentId` только для него.
- `copy`: новые `contentId` (CoW-копия буферов; для RGBA-буферов разделяются незатронутые тайлы, но `contentId` новый — последующая запись не затронет источник).
- `include_in_tags=true`: теги, чей диапазон содержит исходный кадр, расширяются на новый кадр (если он вставлен внутри диапазона или на его границе); при `false` — границы остаются на прежних `FrameId`, новый кадр не входит в теги, даже если позиционно оказался внутри диапазона (тег по-прежнему охватывает кадры между своими `startFrameId` и `endFrameId`, включая вставленный? — **важно:** диапазон тега определяется позициями его границ в `frames[]`, поэтому вставленный между границами кадр позиционно попадает в диапазон; `include_in_tags` управляет только расширением границ при вставке на границе/за пределами. Для `include_in_tags=false` вставка *внутрь* диапазона не меняет границы, но кадр оказывается внутри диапазона по позиции — это ожидаемое поведение `08` §2.3). `[Р]`
- `duration_ms` по умолчанию равен длительности источника.

**Пример вызова:**

```json
{ "name": "duplicate_frame", "arguments": { "document_id": "doc_01J9Z3K7", "source_frame": { "frame_id": "frm_01J9Z001" }, "insert_at": 2, "mode": "auto", "include_in_tags": false } }
```

---

### 6.4. `set_frame_duration`

**Группа:** Animation · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false`, `idempotentHint:true` · **Транзакция:** авто-транзакция/`transaction_id`; `SetFrameDuration`.

**Назначение:** изменить длительность кадра (мс).

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id", "duration_ms"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "frame_id": { "$ref": "#/$defs/FrameId", "description": "Кадр: frame_id или frame_index; по умолчанию — активный кадр контекста." },
    "frame_index": { "type": "integer", "minimum": 0 },
    "duration_ms": { "type": "integer", "minimum": 1, "maximum": 65535 },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, frame_id, frame_index: integer, duration_ms, animation: {frame_count, total_duration_ms, fps_estimate: number}, revision, undo_entry_id: string|null}` (`meta.no_change` при совпадении значения).

**Ошибки:** общие мутирующие + `FRAME_NOT_FOUND`, `INVALID_ARGUMENT` (`duration_ms` вне 1..65535 — отклоняется схемой; оба селектора кадра).

**Ограничения и условия:** влияет на `total_duration_ms`, `fps_estimate = frame_count / (total_ms/1000)` (число, округление до 0.01), экспорт; активная playback-сессия применяет новую длительность со следующего тика (прошедшее время не отматывается); onion skin от длительности не зависит.

**Пример вызова:**

```json
{ "name": "set_frame_duration", "arguments": { "document_id": "doc_01J9Z3K7", "frame_index": 0, "duration_ms": 80 } }
```

---

### 6.5. `create_animation_tag`

**Группа:** Animation · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false` · **Транзакция:** авто-транзакция/`transaction_id`; `AddTag`.

**Назначение:** создать тег анимации (именованный диапазон кадров с направлением и повтором).

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id", "name"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "name": { "type": "string", "minLength": 1, "maxLength": 64 },
    "start_frame_id": { "$ref": "#/$defs/FrameId", "description": "Начало диапазона: start_frame_id или start_frame_index; по умолчанию — активный кадр контекста." },
    "start_frame_index": { "type": "integer", "minimum": 0 },
    "end_frame_id": { "$ref": "#/$defs/FrameId", "description": "Конец диапазона (включительно): end_frame_id или end_frame_index; по умолчанию — начало диапазона." },
    "end_frame_index": { "type": "integer", "minimum": 0 },
    "direction": { "$ref": "#/$defs/Direction", "default": "forward" },
    "repeat": { "type": "integer", "minimum": 0, "maximum": 65535, "default": 0, "description": "0 — бесконечно в playback; 1..65535 — число циклов." },
    "color": { "$ref": "#/$defs/HexColor", "default": "#CCCCCC", "description": "Цвет тега #RRGGBB (для UI/метаданных)." },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, tag: {tag_id, name, start_frame_id, end_frame_id, start_frame_index, end_frame_index, direction, repeat, color}, revision, undo_entry_id: string|null}`.

**Ошибки:** общие мутирующие + `FRAME_NOT_FOUND`, `INVALID_ARGUMENT` (пустое имя, одновременно id и index у одной границы, direction/color/repeat), `TAG_RANGE_INVALID` (начало позже конца в текущем порядке кадров), `LIMIT_EXCEEDED` (лимит тегов/имя).

**Ограничения и условия:** границы включительны; в текущем порядке `start_index <= end_index`; перекрывающиеся и вложенные теги допустимы (в v1.0 вложенность влияет только на выбор диапазона, без рекурсивного проигрывания подтегов); цвет — `#RRGGBB`; имена могут повторяться (рекомендуется уникальность); `repeat=0` — бесконечный цикл в playback.

**Пример вызова:**

```json
{ "name": "create_animation_tag", "arguments": { "document_id": "doc_01J9Z3K7", "name": "idle", "start_frame_index": 0, "end_frame_index": 3, "direction": "forward", "repeat": 0, "color": "#4A90E2" } }
```

---

### 6.6. `get_timeline`

**Группа:** Animation · **Аннотации:** `readOnlyHint:true` · **Транзакция:** чтение (с `transaction_id` владельца — staged-состояние).

**Назначение:** страница таймлайна: кадры (с `start_ms`), все теги, выбранные слои и cel-ячейки для диапазона кадров.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "frame_from": { "type": "integer", "minimum": 0, "default": 0 },
    "frame_limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 50 },
    "include_cels": { "type": "boolean", "default": true },
    "layer_ids": { "type": "array", "minItems": 1, "maxItems": 200, "items": { "$ref": "#/$defs/LayerId" }, "description": "Ограничить cel-матрицу этими слоями; по умолчанию — все слои с cel’ами (не более layer_limit)." },
    "layer_limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 200 },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, revision, staged?: boolean, frames: [{frame_id, index: integer, duration_ms, start_ms}], frame_range: {from, limit, total}, tags: [{tag_id, name, start_frame_id, end_frame_id, start_index, end_index, direction, repeat, color}], layers: [{layer_id, name, kind, order, parent_id: LayerId|null}], cels: [{layer_id, frame_id, content_id, x, y, opacity, z_index}], truncated: {frames?: boolean, layers?: boolean, cels?: boolean}, next_frame_from?: integer, warnings: Warnings}`.

**Ошибки:** `DOCUMENT_NOT_FOUND`, `NO_ACTIVE_DOCUMENT`, `LAYER_NOT_FOUND` (`layer_ids`), `TRANSACTION_NOT_OWNER`, `INVALID_ARGUMENT` (диапазон/лимиты), `LIMIT_EXCEEDED`, `PERMISSION_DENIED`, `RATE_LIMITED`.

**Ограничения и условия:**

- `frames` — только запрошенный диапазон (`frame_from`..`frame_from+frame_limit-1`, в пределах `frame_count`); `start_ms` — сумма длительностей предыдущих кадров (от начала документа); `next_frame_from = frame_from + returned_count`, если есть ещё кадры.
- `tags` — **все** теги документа с пересчитанными индексными границами (независимо от страницы кадров).
- `layers` — выбранные слои (`layer_ids` или первые `layer_limit` слоёв с cel’ами в порядке дерева); если слой в `layer_ids` не существует → `LAYER_NOT_FOUND`.
- `cels` (при `include_cels=true`) — только непустые ячейки для кадров страницы и выбранных слоёв; при превышении лимита по cel’ам — `truncated.cels=true` и рекомендуется сузить `layer_ids`/`frame_limit`; пустые ячейки не перечисляются.
- `truncated.frames` не используется (границы страницы задаются явно); `truncated.layers=true`, если слоёв с cel’ами больше `layer_limit` и `layer_ids` не задан.

**Пример вызова:**

```json
{ "name": "get_timeline", "arguments": { "document_id": "doc_01J9Z3K7", "frame_from": 0, "frame_limit": 50, "include_cels": true, "layer_limit": 100 } }
```

---

### 6.7. `get_animation_info`

**Группа:** Animation · **Аннотации:** `readOnlyHint:true` · **Транзакция:** чтение.

**Назначение:** сводка анимации: число кадров, суммарная длительность, оценка fps, теги; при указании `tag_id` — детали тега и порядок кадров за один проход.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "tag_id": { "$ref": "#/$defs/TagId" }
  }
}
```

**Ответ (`data`):** `{document_id, revision, frame_count: integer, total_duration_ms: integer, fps_estimate: number, tags: [{tag_id, name, start_index, end_index, frame_count, duration_ms, direction, repeat, color}], tag?: {tag_id, name, start_frame_id, end_frame_id, start_index, end_index, frame_count, duration_ms, direction, repeat, color, frame_ids: FrameId[]}, warnings: Warnings}`.

**Ошибки:** `DOCUMENT_NOT_FOUND`, `NO_ACTIVE_DOCUMENT`, `TAG_NOT_FOUND`, `INVALID_ARGUMENT`, `PERMISSION_DENIED`, `RATE_LIMITED`.

**Ограничения и условия:** `fps_estimate = frame_count / (total_duration_ms / 1000)` (округление до 0.01); `duration_ms` тега — сумма длительностей кадров диапазона за один проход **без учёта** `repeat`; `tag.frame_ids` — кадры тега в порядке `direction` за один цикл (без разворота `repeat`; `repeat=0` не разворачивается); `duration_ms` тега не зависит от `direction` (сумма одинакова); для `ping_pong` за один проход понимается прямой проход без повторной границы (конкретно: кадры в порядке направления от начала к концу для `forward`, обратно для `reverse`, и для `ping_pong` — прямой проход; `ping_pong`-разворот учитывается только при воспроизведении/экспорте с `repeat`). `[Р]`

**Пример вызова:**

```json
{ "name": "get_animation_info", "arguments": { "document_id": "doc_01J9Z3K7", "tag_id": "tag_01J9Z100" } }
```

## 7. Palette tools

> **Общие правила палитры.** Действующая палитра кадра — последняя по порядку кадров палитра, чей `frameId` не позже кадра. Для indexed-документа палитра обязательна (1..256 записей, `transparent_index` 0..entries-1); для rgba/grayscale — справочная. Изменение цвета записи не меняет пиксели; изменение числа/порядка записей indexed-палитры без remap запрещено (`PALETTE_INDEX_REMAP_REQUIRED`). Записи палитры неизменяемы: изменение = новая версия палитры (`UpdatePalette`/`AddPalette`), инвалидация кэша по `paletteVersion`. Общие ошибки мутирующих — §1.4.

### 7.1. `create_palette`

**Группа:** Palette · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false` · **Транзакция:** авто-транзакция/`transaction_id`; `AddPalette` (для indexed — привязка к свободному кадру).

**Назначение:** создать палитру документа, действующую с указанного кадра.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id", "entries"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "name": { "type": "string", "minLength": 1, "maxLength": 64 },
    "entries": { "type": "array", "minItems": 1, "maxItems": 256, "items": { "$ref": "#/$defs/ColorValue" }, "description": "Цвета записей (hex/rgba; palette_index запрещён). Для indexed допускается alpha записей (hex8/rgba)." },
    "transparent_index": { "type": "integer", "minimum": 0, "maximum": 255, "default": 0, "description": "Только для indexed-документа; должен быть < entries.length." },
    "frame_id": { "$ref": "#/$defs/FrameId", "description": "Кадр, с которого действует палитра: frame_id или frame_index; по умолчанию — первый кадр (index 0)." },
    "frame_index": { "type": "integer", "minimum": 0 },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, palette_id, frame_id, frame_index: integer, name?: string, entry_count: integer, transparent_index?: integer, revision, undo_entry_id: string|null, warnings: Warnings}`.

**Ошибки:** общие мутирующие + `FRAME_NOT_FOUND`, `INVALID_PALETTE` (пустые entries; >256; `transparent_index >= entries.length`; палитра для этого `FrameId` уже существует — `details.reason="frame_palette_exists"`), `INVALID_COLOR`, `COLOR_MISMATCH`, `INVALID_PALETTE_INDEX` (`palette_index` в entries), `UNSUPPORTED_COLOR_MODE` (`transparent_index` для rgba/grayscale), `INVALID_ARGUMENT` (frame_id+frame_index одновременно; имя), `LIMIT_EXCEEDED` (для справочной палитры — лимит политики).

**Ограничения и условия:**

- На один `FrameId` — не более одной палитры; для indexed-документа первая палитра (на первом кадре) уже создана `create_document`, поэтому `create_palette` для первого кадра indexed → `INVALID_PALETTE` (`frame_palette_exists`); новую палитру можно создать для другого кадра (например, для смены палитры по кадрам).
- `entries` — 1..256; для indexed `transparent_index` по умолчанию 0 и должен быть `< entries.length`; для rgba/grayscale `transparent_index` запрещён (`UNSUPPORTED_COLOR_MODE`).
- Цвета записей сохраняются как RGBA8 (alpha допускается); `hex`/`rgba` канонизируются; при `COLOR_MISMATCH` (несогласованные поля) — ошибка.
- Новая палитра не меняет пиксели; для indexed она действует на кадры с `frameId` и позже (до следующей палитры) — пиксели этих кадров начинают интерпретироваться по новой палитре (индексы 0..255, отсутствующие записи → валидация палитры требует, чтобы это было осознанно; для indexed-документа смена палитры на кадре меняет отображение — предупреждение `PALETTE_CHANGES_APPEARANCE` в `warnings`, если новая палитра отличается от предыдущей).

**Пример вызова:**

```json
{ "name": "create_palette", "arguments": { "document_id": "doc_01J9Z3K7", "name": "Night", "frame_index": 0, "entries": ["#00000000", "#1A1C2CFF", "#5D275DFF", "#B13E53FF", "#EF7D57FF"], "transparent_index": 0 } }
```

---

### 7.2. `add_palette_color`

**Группа:** Palette · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false` · **Транзакция:** авто-транзакция/`transaction_id`; `UpdatePalette`.

**Назначение:** добавить цвет в палитру.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id", "color"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "palette_id": { "$ref": "#/$defs/PaletteId", "description": "По умолчанию — действующая палитра активного кадра контекста (или первого кадра)." },
    "color": { "$ref": "#/$defs/ColorValue", "description": "Добавляемый цвет (RGBA; palette_index запрещён)." },
    "name": { "type": "string", "minLength": 1, "maxLength": 64 },
    "index": { "type": "integer", "minimum": 0, "maximum": 256, "description": "Позиция вставки; по умолчанию — в конец. Для indexed допускается только index == entry_count (append)." },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, palette_id, index: integer, entry_count: integer, added: {hex, rgba, name?: string}, revision, undo_entry_id: string|null, warnings: Warnings}`.

**Ошибки:** общие мутирующие + `PALETTE_NOT_FOUND`, `INVALID_PALETTE` (`entry_count >= 256` для indexed; попытка добавить сверх лимита), `INVALID_COLOR`, `COLOR_MISMATCH`, `PALETTE_INDEX_REMAP_REQUIRED` (вставка в середину indexed-палитры: `index < entry_count`), `INVALID_ARGUMENT` (`palette_index` в `color`; `index` вне 0..entry_count; имя), `LIMIT_EXCEEDED` (справочная палитра сверх лимита политики).

**Ограничения и условия:**

- Для **indexed**: добавление только в конец (`index` отсутствует или равен `entry_count`), `entry_count < 256`; новая запись получает индекс `entry_count_old` и сразу доступна для рисования; существующие индексы не меняются. `transparent_index` не меняется.
- Для **rgba/grayscale** (справочная палитра): допускается вставка в любую позицию `0..entry_count` (по умолчанию в конец); индексы записей сдвигаются, пиксели не меняются (они не индексные).
- `color` с `palette_index` запрещён (`INVALID_ARGUMENT`); alpha записи сохраняется; `hex`/`rgba` канонизируются; `name` — необязательное имя записи.

**Пример вызова:**

```json
{ "name": "add_palette_color", "arguments": { "document_id": "doc_01J9Z3K7", "color": { "hex": "#38B764FF" }, "name": "leaf" } }
```

---

### 7.3. `remove_palette_color`

**Группа:** Palette · **Аннотации:** `readOnlyHint:false`, `destructiveHint:true` · **Транзакция:** авто-транзакция/`transaction_id`; `UpdatePalette`.

**Назначение:** удалить цвет из палитры.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id", "index"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "palette_id": { "$ref": "#/$defs/PaletteId", "description": "По умолчанию — действующая палитра активного кадра контекста (или первого кадра)." },
    "index": { "type": "integer", "minimum": 0, "maximum": 255, "description": "Индекс удаляемой записи (0..entry_count-1)." },
    "confirm": { "type": "boolean", "default": false, "description": "Явное подтверждение (если разрешено политикой); иначе elicitation/MRTR или NEEDS_CONFIRMATION." },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, palette_id, index: integer, entry_count: integer, revision, undo_entry_id: string|null, warnings: Warnings}`.

**Ошибки:** общие мутирующие + `PALETTE_NOT_FOUND`, `INVALID_PALETTE` (удаление последней записи `entry_count == 1`; удаление записи с `transparent_index`), `INVALID_PALETTE_INDEX` (`index` вне диапазона), `PALETTE_INDEX_REMAP_REQUIRED` (для indexed удаление не последней записи: `index != entry_count - 1`), `NEEDS_CONFIRMATION`, `INVALID_ARGUMENT`.

**Ограничения и условия:**

- Для **indexed**: можно удалить только последнюю запись (`index == entry_count - 1`), при `entry_count > 1` и если `index != transparent_index`; иначе — `PALETTE_INDEX_REMAP_REQUIRED` (для не последней) или `INVALID_PALETTE` (последняя/transparent_index). Индексы существующих пикселей не меняются.
- Для **rgba/grayscale** (справочная палитра): допускается удаление любой записи при `entry_count > 1`; индексы следующих записей сдвигаются, пиксели не меняются (палитра справочная). Для indexed-политики удаление записи с `transparent_index` запрещено (сначала `set_palette`? — в MCP нет смены transparent_index; используйте API/UI; либо удалите другую запись).
- Destructive: подтверждение по §1.5 (для справочной палитры и indexed); Undo возвращает палитру.

**Пример вызова:**

```json
{ "name": "remove_palette_color", "arguments": { "document_id": "doc_01J9Z3K7", "index": 4, "confirm": true } }
```

---

### 7.4. `set_foreground_color`

**Группа:** Palette · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false`, `idempotentHint:true` · **Транзакция:** нет (изменяет `EditingContext`, не документ/историю).

**Назначение:** установить основной цвет (FG) контекста редактирования вызывающего.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["color"],
  "properties": {
    "color": { "$ref": "#/$defs/ColorValue" },
    "context_id": { "$ref": "#/$defs/ContextId", "description": "Если не задан — контекст по умолчанию вызывающего для document_id (или активного документа)." },
    "document_id": { "$ref": "#/$defs/DocumentId", "default": "active" },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" }
  }
}
```

**Ответ (`data`):** `{document_id, context_id, foreground: {hex, rgba, palette_index?: integer}, warnings: Warnings}`.

**Ошибки:** `INVALID_COLOR`, `COLOR_MISMATCH`, `INVALID_PALETTE_INDEX` (индекс вне палитры или `palette_index` для rgba/grayscale), `CONTEXT_NOT_FOUND`, `DOCUMENT_NOT_FOUND`, `NO_ACTIVE_DOCUMENT`, `INVALID_ARGUMENT`, `LIMIT_EXCEEDED`, `PERMISSION_DENIED`, `RATE_LIMITED`.

**Ограничения и условия:**

- Для **indexed**: `palette_index` — точный индекс действующей палитры активного кадра контекста (или указанной палитры? — контекст не имеет palette_id; используется действующая палитра активного кадра); `hex`/`rgba` маппятся в индекс: точное совпадение → этот индекс; иначе ближайший (§3.4 `10`) с предупреждением `COLOR_APPROXIMATED` и возвратом фактического цвета записи (`hex`, `palette_index`). `transparent_index` допустим как FG (например, для стирания/прозрачной заливки).
- Для **rgba/grayscale**: `palette_index` недопустим (`INVALID_PALETTE_INDEX`); `hex`/`rgba` сохраняются как есть (для grayscale — конвертация в V с предупреждением `HUE_LOST` в `warnings`, если оттенок был потерян; в контексте хранится исходный RGBA? — **правило:** контекст хранит `ColorValue` в формате документа: для grayscale — `(V,A)`, `hex` возвращается как `#VVVVVVAA`).
- Контекст по умолчанию создаётся лениво; контексты не разделяются между UI и MCP; изменение контекста не влияет на документ/историю и не требует write-lease.
- Если `context_id` задан, `document_id` (если тоже задан) должен совпадать с документом контекста, иначе `INVALID_ARGUMENT`.

**Пример вызова:**

```json
{ "name": "set_foreground_color", "arguments": { "document_id": "doc_01J9Z3K7", "color": { "hex": "#FF3366FF" } } }
```

---

### 7.5. `set_background_color`

**Группа:** Palette · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false`, `idempotentHint:true` · **Транзакция:** нет (изменяет `EditingContext`).

**Назначение:** установить фоновый цвет (BG) контекста редактирования (используется, например, для стирания на фоновом слое и заливки цветом фона в UI).

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["color"],
  "properties": {
    "color": { "$ref": "#/$defs/ColorValue" },
    "context_id": { "$ref": "#/$defs/ContextId" },
    "document_id": { "$ref": "#/$defs/DocumentId", "default": "active" },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" }
  }
}
```

**Ответ (`data`):** `{document_id, context_id, background: {hex, rgba, palette_index?: integer}, warnings: Warnings}`.

**Ошибки:** как у `set_foreground_color`.

**Ограничения и условия:** те же правила, что у `set_foreground_color`; `background` используется `erase_area`/`delete_selection_content` на фоновом слое и UI-инструментом Eraser на фоне; не влияет на документ, пока не использован в операции.

**Пример вызова:**

```json
{ "name": "set_background_color", "arguments": { "document_id": "doc_01J9Z3K7", "color": { "hex": "#FFFFFFFF" } } }
```

---

### 7.6. `get_palette`

**Группа:** Palette · **Аннотации:** `readOnlyHint:true` · **Транзакция:** чтение (с `transaction_id` владельца — staged-состояние).

**Назначение:** получить палитру документа (конкретную или действующую для кадра) с записями.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "palette_id": { "$ref": "#/$defs/PaletteId", "description": "Конкретная палитра; если не задана — действующая для кадра (frame_id/frame_index или активный кадр контекста/0)." },
    "frame_id": { "$ref": "#/$defs/FrameId" },
    "frame_index": { "type": "integer", "minimum": 0 },
    "entry_from": { "type": "integer", "minimum": 0, "default": 0 },
    "entry_limit": { "type": "integer", "minimum": 1, "maximum": 256, "default": 256 },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, revision, staged?: boolean, palette_id, frame_id, frame_index: integer, name?: string, source?: string, transparent_index?: integer, entry_count: integer, active: boolean, entries: [{index: integer, color: {hex, rgba}, name?: string}], warnings: Warnings}`.

**Ошибки:** `DOCUMENT_NOT_FOUND`, `NO_ACTIVE_DOCUMENT`, `PALETTE_NOT_FOUND` (в т.ч. `details.reason="no_palettes"` для rgba/grayscale без палитр; `palette_id` не существует), `FRAME_NOT_FOUND`, `TRANSACTION_NOT_OWNER`, `INVALID_ARGUMENT` (frame_id+frame_index; entry_from/limit), `PERMISSION_DENIED`, `RATE_LIMITED`.

**Ограничения и условия:**

- Если `palette_id` задан — `frame_id`/`frame_index` не используются (палитра возвращается как есть; `active` = совпадает ли она с действующей для активного кадра контекста/по умолчанию).
- Если `palette_id` не задан — берётся действующая палитра для указанного кадра (последняя с `frameId` не позже кадра в текущем порядке); `frame_index` вне диапазона → `FRAME_NOT_FOUND`.
- `entries` — срез `[entry_from, entry_from+entry_limit)`; `entry_count` — полное число записей; `color.hex` — `#RRGGBB` при alpha=255, иначе `#RRGGBBAA`; `transparent_index` присутствует только у indexed-палитр.
- Для rgba/grayscale без палитр → `PALETTE_NOT_FOUND` (`reason="no_palettes"`); после `create_palette` — возвращается.
- Staged-чтение доступно только владельцу `transaction_id`.

**Пример вызова:**

```json
{ "name": "get_palette", "arguments": { "document_id": "doc_01J9Z3K7", "frame_index": 0, "entry_from": 0, "entry_limit": 256 } }
```

---

## 8. History tools

> **Общие правила истории.** `undo`/`redo` — служебные транзакции: увеличивают `revision` на 1, не создают новой записи истории, требуют write-доступа и свободного lease (или авто-lease), запрещены внутри явной транзакции (`TRANSACTION_ACTIVE`). Явная транзакция создаёт одну запись Undo на commit (если были изменения); `apply_operations(atomic=true)` — одну. Подробности — `09_HISTORY_ENGINE.md`. Общие ошибки — §1.4.

### 8.1. `undo`

**Группа:** History · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false`, `idempotentHint:false` · **Транзакция:** служебная (авто-lease); `revision+1`, без новой записи.

**Назначение:** отменить последнюю доступную запись истории документа (включая закоммиченную AI-транзакцию как одну запись).

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" }
  }
}
```

**Ответ (`data`):** `{document_id, revision: integer, direction: "undo", entry_id: string, label: string, can_undo: boolean, can_redo: boolean, is_modified: boolean, dirty: {layer_ids: LayerId[], frame_ids: FrameId[], region?: Rect, structure_changed: boolean, palette_changed: boolean, selection_changed: boolean}}`.

**Ошибки:** общие мутирующие + `NOTHING_TO_UNDO` (`retryable:false`), `TRANSACTION_ACTIVE` (у вызывающего открыта явная транзакция; `details.transaction_id`), `WRITE_LEASE_HELD` (чужая транзакция; `retryable:true`), `HISTORY_STATE_MISMATCH` (внутренняя ошибка; состояние не изменено), `INVALID_ARGUMENT` (неизвестный `document_id`), `DOCUMENT_NOT_FOUND`.

**Ограничения и условия:**

- Отменяется запись `currentEntryId`; после успеха указатель переходит к её родителю (или к initial состоянию). `entry_id` в ответе — ID отменённой записи.
- `revision` увеличивается на 1 (монотонно); `undo_entry_id` отсутствует (`meta.undo_entry_id = null`).
- Если у текущего узла есть несколько веток, Undo всегда идёт к родителю; Redo затем выберет предпочтительную ветку (см. `redo`).
- При ошибке предусловия `Change` mainline не меняется, указатель не сдвигается (`HISTORY_STATE_MISMATCH`).
- Undo не удаляет записи из истории (ветка сохраняется для Redo/ветвления до вытеснения по памяти).

**Пример вызова:**

```json
{ "name": "undo", "arguments": { "document_id": "doc_01J9Z3K7" } }
```

---

### 8.2. `redo`

**Группа:** History · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false`, `idempotentHint:false` · **Транзакция:** служебная (авто-lease); `revision+1`, без новой записи.

**Назначение:** повторить отменённую запись (по предпочтительной ветке или явному `entry_id` — непосредственному ребёнку текущего узла).

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "entry_id": { "type": "string", "pattern": "^undo_[0-9]+$", "description": "Явный выбор дочерней записи (должна быть непосредственным ребёнком текущего узла); по умолчанию — предпочтительная ветка." },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" }
  }
}
```

**Ответ (`data`):** как у `undo`, `direction: "redo"`; `entry_id` — повторённая запись. Если `entry_id` не указан, возвращается также `redone_entry_id`? — **правило:** `entry_id` всегда заполнен выбранной записью.

**Ошибки:** общие мутирующие + `NOTHING_TO_REDO` (нет дочерних записей; `retryable:false`), `TRANSACTION_ACTIVE`, `WRITE_LEASE_HELD`, `INVALID_ARGUMENT` (`entry_id` не является непосредственным ребёнком текущего узла или не существует; `details.current_entry_id`), `HISTORY_STATE_MISMATCH`, `DOCUMENT_NOT_FOUND`.

**Ограничения и условия:**

- Без `entry_id`: выбирается `preferredChild(currentEntryId)` (последняя созданная/выбранная ветка); если предпочтение не задано — самый поздний по времени создания ребёнок.
- С `entry_id`: разрешён только непосредственный ребёнок текущего узла (проверка `parentId == currentEntryId`); переход к более глубокому узлу невозможен (сначала выполните redo для промежуточных записей).
- После успеха `currentEntryId = entry.id`, `preferredChild` родителей обновляется вдоль пути.

**Пример вызова:**

```json
{ "name": "redo", "arguments": { "document_id": "doc_01J9Z3K7" } }
```

---

### 8.3. `begin_transaction`

**Группа:** History · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false`, `idempotentHint:true` (с `idempotency_key`) · **Транзакция:** создаёт явную транзакцию (`Open`) и write-lease.

**Назначение:** начать явную транзакцию для группы операций (одна логическая задача → одна запись Undo при commit) и получить write-lease на документ.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "label": { "type": "string", "minLength": 1, "maxLength": 120, "description": "Метка будущей записи Undo (например, \"AI: draw hero idle frames\"); по умолчанию формируется адаптером." },
    "ttl_ms": { "type": "integer", "minimum": 1000, "maximum": 3600000, "description": "Время жизни транзакции (политика может сузить диапазон; по умолчанию — политика, например 300000)." },
    "expected_revision": { "type": "integer", "minimum": 1, "description": "Если задано — должно совпадать с текущей ревизией документа, иначе REVISION_CONFLICT." },
    "task_id": { "$ref": "#/$defs/TaskId", "description": "Привязать транзакцию к существующей задаче TaskManager." },
    "context_id": { "$ref": "#/$defs/ContextId" },
    "renew_on_use": { "type": "boolean", "default": true, "description": "Продлевать TTL при каждой операции в транзакции (до max_lifetime)." },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" }
  }
}
```

**Ответ (`data`):** `{transaction_id, document_id, base_revision: integer, expires_at: string (ISO 8601), label: string, lease: {holder_kind: "mcp"|"ui"|"system", expires_at: string}, warnings: Warnings}` (`meta.transaction_id` = `transaction_id`, `meta.revision` = `base_revision`).

**Ошибки:** `WRITE_LEASE_HELD` (`retryable:true`, `details.holder {kind, display_name?, transaction_id?, expires_at?, label?}`, `details.retry_after_ms?`), `REVISION_CONFLICT` (`retryable:true`, `details.current_revision`), `DOCUMENT_NOT_FOUND`, `NO_ACTIVE_DOCUMENT`, `INVALID_ARGUMENT` (`ttl_ms` вне политики, `label`), `PERMISSION_DENIED`, `READ_ONLY_PRINCIPAL`, `LIMIT_EXCEEDED` (лимит активных транзакций/staging), `TASK_NOT_FOUND` (указан чужой/несуществующий `task_id`), `RATE_LIMITED`.

**Ограничения и условия:**

- У документа может быть только один активный писатель: если lease занят (UI-жест, другой агент, задача) → `WRITE_LEASE_HELD`; агент не делает takeover (это привилегированная операция пользователя/UI).
- `base_revision` = текущая закоммиченная ревизия; все последующие операции с `transaction_id` пишут в staging-overlay поверх неё.
- `ttl_ms` ограничен политикой (минимум/максимум; по умолчанию, например, 300 000 мс); фактический `expires_at` возвращается; `renew_on_use=true` продлевает TTL при активности, но не далее `max_lifetime` (политика, например 30 мин).
- Метка `label`: если не задана, адаптер формирует `AI: <operation/agent>`; она попадёт в запись Undo при commit (может быть уточнена в `commit_transaction.label`).
- Повторный вызов с тем же `idempotency_key` возвращает ту же транзакцию (если она ещё активна/запись о ней сохранена), не создавая новую.

**Пример вызова:**

```json
{ "name": "begin_transaction", "arguments": { "document_id": "doc_01J9Z3K7", "label": "AI: create hero idle animation", "expected_revision": 1, "ttl_ms": 300000 } }
```

---

### 8.4. `commit_transaction`

**Группа:** History · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false`, `idempotentHint:true` (повтор с тем же `idempotency_key`/после успеха, пока запись хранится) · **Транзакция:** завершает явную транзакцию: атомарный commit → `revision+1`, одна запись Undo, события.

**Назначение:** атомарно опубликовать все staged-изменения транзакции как новую ревизию и одну запись истории «AI: …» (или иную метку).

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["transaction_id"],
  "properties": {
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1, "description": "Если задано — должно совпадать с base_revision (и текущей ревизией) на момент commit." },
    "label": { "type": "string", "minLength": 1, "maxLength": 120, "description": "Уточнить/переопределить метку записи Undo." },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" }
  }
}
```

**Ответ (`data`):** `{document_id, revision: integer, undo_entry_id: string|null, committed: true, no_change: boolean, summary: {changes: integer, layers: integer, frames: integer, pixel_changes: integer, bounds?: Rect}, warnings: Warnings}`. `meta.transaction_id` = `transaction_id`, `meta.undo_entry_id` = `undo_entry_id`, `meta.revision` = новая ревизия.

**Ошибки:** `TRANSACTION_NOT_FOUND`, `TRANSACTION_EXPIRED` (TTL истёк; `details.state="expired"`), `TRANSACTION_NOT_OWNER`, `LEASE_REVOKED` (takeover; `details.reason`), `REVISION_CONFLICT` (изменилась ревизия или `expected_revision != base_revision`), `CONFLICT` (инварианты/состояние `Failed`; `details.state`), `INVALID_ARGUMENT` (метка/параметры), `LIMIT_EXCEEDED`, `IDEMPOTENCY_CONFLICT`, `RATE_LIMITED`, `DOCUMENT_NOT_FOUND` (документ закрыт).

**Ограничения и условия:**

- Транзакция должна быть в состоянии `Open`/`Staging`; `Failed` → `CONFLICT` (`details.state="failed"`; требуется rollback); терминальные состояния: повторный commit с тем же `transaction_id` возвращает тот же результат, если запись о транзакции ещё хранится (идемпотентность), иначе `TRANSACTION_NOT_FOUND`; после `rollback` → `CONFLICT` (`details.state="rolled_back"`).
- Если изменений нет — `no_change:true`, `committed:true`, ревизия не увеличивается, `undo_entry_id:null`, запись истории не создаётся; lease освобождается.
- Если изменения есть — ровно одна запись `undo_<n>` с `label`, `origin {kind:"mcp", principal_id, agent, transaction_id, task_id?}`, `revision_after` = новая ревизия; запись охватывает **итоговую** разницу staged-состояния относительно `base_revision` (промежуточные вызовы схлопнуты); Undo отменяет всю задачу целиком.
- Атомарность: либо все изменения применяются и публикуются события `DocumentCommitted`/`TransactionCommitted`, либо (при ошибке валидации/инвариантов) mainline не изменяется, транзакция помечается `Failed`, lease освобождается? — **правило:** при ошибке commit транзакция переходит в `Failed`, overlay сохраняется до `rollback`/TTL (для диагностики), lease удерживается до rollback/TTL; mainline не изменён. `[Р]`
- После успешного commit lease освобождается; владелец может начинать новую транзакцию (повторно `begin_transaction`).

**Пример вызова:**

```json
{ "name": "commit_transaction", "arguments": { "transaction_id": "tx_01J9Z8QK", "label": "AI: create hero idle animation", "expected_revision": 1 } }
```

---

### 8.5. `rollback_transaction`

**Группа:** History · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false`, `idempotentHint:true` · **Транзакция:** отменяет явную транзакцию; mainline не меняется, lease освобождается.

**Назначение:** отменить все staged-изменения транзакции и освободить write-lease (в т.ч. после ошибки, когда транзакция в состоянии `Failed`).

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["transaction_id"],
  "properties": {
    "transaction_id": { "$ref": "#/$defs/TransactionId" }
  }
}
```

**Ответ (`data`):** `{document_id, transaction_id, rolled_back: true, revision: integer}` (`revision` — текущая ревизия документа, не изменённая rollback’ом).

**Ошибки:** `TRANSACTION_NOT_FOUND` (не существует/запись удалена), `TRANSACTION_NOT_OWNER`, `TRANSACTION_EXPIRED` (истекла и уже откатана — политика: идемпотентный успех, если запись ещё хранится; иначе `TRANSACTION_EXPIRED` с `details.state="expired"`), `CONFLICT` (транзакция уже `Committed`: `details.state="committed"`), `DOCUMENT_NOT_FOUND` (если документ уже закрыт — идемпотентный успех, если запись транзакции хранится), `RATE_LIMITED`.

**Ограничения и условия:**

- Повторный rollback той же транзакции (пока запись хранится) → идемпотентный успех `rolled_back:true`.
- Rollback освобождает lease; все новые `ContentId`/тайлы staging, не попавшие в mainline/историю, освобождаются; события `TransactionRolledBack`.
- Rollback после истечения TTL/после takeover: транзакция уже откатана; ответ идемпотентный при наличии записи, иначе `TRANSACTION_EXPIRED`/`TRANSACTION_NOT_FOUND`.

**Пример вызова:**

```json
{ "name": "rollback_transaction", "arguments": { "transaction_id": "tx_01J9Z8QK" } }
```

---

## 9. Export tools

> **Общие правила экспорта.** Экспорт читает **только закоммиченный снимок** (staging-транзакции не входят), не изменяет документ и историю. Целевой путь — относительный внутри разрешённого `WorkspaceRoot` с правом записи; если `path` не указан — результат сохраняется в Artifact Store (`output.artifact_id`, `output.resource_uri = "pixora://artifacts/art_..."`). Существующий файл без `overwrite=true` → `FILE_EXISTS`; `overwrite=true` требует scope `file:write` и подтверждения по политике (MRTR) — кроме конфигураций, где подтверждение отключено. Атомарная запись temp+rename. Долгие экспорты: `background_task=true` + поддержка клиентом Tasks → `CreateTaskResult`; иначе синхронно, а при превышении лимита времени/объёма — `LIMIT_EXCEEDED` с рекомендацией включить Tasks/уменьшить параметры. `progressToken` → `notifications/progress`. Общие ошибки: `DOCUMENT_NOT_FOUND`, `NO_ACTIVE_DOCUMENT`, `INVALID_ARGUMENT`, `PERMISSION_DENIED`, `READ_ONLY_PRINCIPAL`? (экспорт требует `export`/`file:write`, не требует `document:write`), `PATH_NOT_ALLOWED`, `FILE_EXISTS`, `NEEDS_CONFIRMATION`, `LIMIT_EXCEEDED`, `EXPORT_FAILED`, `CANCELLED`, `RATE_LIMITED`, `INTERNAL_ERROR`.

### 9.1. `export_png`

**Группа:** Export · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false`, `idempotentHint:false` · **Транзакция:** нет (снимок; запись файла/артефакта). Task-capable.

**Назначение:** экспортировать кадр (или его регион) в PNG с масштабированием nearest и выбором цветового режима.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "path": { "type": "string", "minLength": 1, "maxLength": 1024, "description": "Относительный путь PNG в разрешённом root; если не задан — артефакт." },
    "frame_id": { "$ref": "#/$defs/FrameId", "description": "Кадр: frame_id или frame_index; по умолчанию — активный кадр контекста (или первый)." },
    "frame_index": { "type": "integer", "minimum": 0 },
    "region": { "$ref": "#/$defs/Rect", "description": "Область кадра в координатах холста (клиппируется холстом); по умолчанию — весь холст." },
    "background": {
      "description": "\"transparent\" (по умолчанию) или цвет фона (#RRGGBB / #RRGGBBAA), запекаемый в RGB/альфу.",
      "oneOf": [{ "const": "transparent" }, { "$ref": "#/$defs/HexColor" }],
      "default": "transparent"
    },
    "color_mode": { "type": "string", "enum": ["auto", "rgba", "rgb", "indexed", "grayscale"], "default": "auto", "description": "auto: RGBA8 (или RGB8 при явном rgb); indexed — только при точном индексном композите; grayscale — конвертация с потерей оттенка." },
    "scale": { "type": "integer", "minimum": 1, "maximum": 16, "default": 1, "description": "Целочисленный nearest-масштаб." },
    "compression_level": { "type": "integer", "minimum": 0, "maximum": 9 },
    "overwrite": { "type": "boolean", "default": false },
    "background_task": { "type": "boolean", "default": false, "description": "Предпочесть фоновую задачу (если клиент поддерживает Tasks)." },
    "context_id": { "$ref": "#/$defs/ContextId" },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" }
  }
}
```

**Ответ (`data`):** `{document_id, revision, output: {kind: "file"|"artifact", path?: string, artifact_id?: ArtifactId, resource_uri?: string, bytes: integer, media_type: "image/png"}, width: integer, height: integer, effective_scale: integer, frame_id: FrameId, frame_index: integer, color_mode_used: "rgba"|"rgb"|"indexed"|"grayscale", warnings: Warnings}`. При Task — результат в `tasks/get` (`completed.result.structuredContent.data`).

**Ошибки:** общие экспортные + `FRAME_NOT_FOUND`, `UNSUPPORTED_COLOR_MODE` (`color_mode="indexed"` при невозможности точного индексного экспорта; `grayscale` при строгой политике), `INVALID_ARGUMENT` (`region` без пересечения с холстом; одновременно `frame_id` и `frame_index`), `UNSUPPORTED_PARAMETER` (неизвестные поля).

**Ограничения и условия:**

- `auto` → RGBA8 (color type 6); `rgb` → RGB8 (композит поверх фона: если `background="transparent"` и есть прозрачные пиксели — они становятся непрозрачными чёрными? — **правило:** для `rgb` прозрачные пиксели композитятся на чёрный `(0,0,0)` с предупреждением `TRANSPARENCY_DROPPED`; рекомендуется задать `background`); `indexed` — только если кадр (включая регион) является точным индексным композитом (документ indexed, все видимые слои normal, opacity 255, нет полупрозрачных записей/смешения; фон/регион не вносят смешения) — пишется PNG color type 3 + PLTE + tRNS для `transparentIndex`/alpha записей; иначе `UNSUPPORTED_COLOR_MODE`; `grayscale` — Gray8A (type 4) или Gray (type 0, если непрозрачно) с предупреждением `HUE_LOST` при цветных пикселях (если политика не запрещает).
- `scale` — nearest (каждый пиксель дублируется `scale×scale`); область `region` клиппируется холстом (если пересечение пусто → `INVALID_ARGUMENT`).
- `background` цветом: композит поверх цвета (alpha результата 255); `transparent` — сохраняет альфу композита.
- Лимиты: `width*scale`, `height*scale`, байты PNG — политика (`LIMIT_EXCEEDED`).
- Не входит в документный Undo; `revision` — ревизия снимка.

**Пример вызова:**

```json
{ "name": "export_png", "arguments": { "document_id": "doc_01J9Z3K7", "frame_index": 0, "path": "exports/hero.png", "background": "transparent", "color_mode": "auto", "scale": 4 } }
```

---

### 9.2. `export_gif`

**Группа:** Export · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false` · **Транзакция:** нет. Task-capable.

**Назначение:** экспортировать анимированный GIF89a (все кадры, тег или явный список кадров) с длительностями, зацикливанием, прозрачностью и квантованием палитры.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "path": { "type": "string", "minLength": 1, "maxLength": 1024, "description": "Относительный путь .gif в разрешённом root; если не задан — артефакт." },
    "tag_id": { "$ref": "#/$defs/TagId", "description": "Экспортировать кадры тега (с учётом direction); взаимоисключающе с frame_ids/frame_indices." },
    "frame_ids": { "type": "array", "minItems": 1, "maxItems": 2000, "items": { "$ref": "#/$defs/FrameId" }, "description": "Явный список кадров; взаимоисключающе с frame_indices и tag_id." },
    "frame_indices": { "type": "array", "minItems": 1, "maxItems": 2000, "items": { "type": "integer", "minimum": 0 }, "description": "Явный список индексов кадров (0-based); взаимоисключающе с frame_ids и tag_id." },
    "use_tag_repeat": { "type": "boolean", "default": false, "description": "Учитывать repeat тега (repeat=0 → один проход + предупреждение TAG_REPEAT_ZERO_AS_ONE)." },
    "loop": { "type": "integer", "minimum": 0, "maximum": 65535, "default": 0, "description": "Число повторов GIF (0 = бесконечно)." },
    "scale": { "type": "integer", "minimum": 1, "maximum": 16, "default": 1 },
    "background": { "oneOf": [{ "const": "transparent" }, { "$ref": "#/$defs/HexColor" }], "default": "transparent" },
    "palette": { "type": "string", "enum": ["auto", "global", "per_frame"], "default": "auto" },
    "max_colors": { "type": "integer", "minimum": 2, "maximum": 256, "default": 256, "description": "Максимум цветов (включая прозрачный, если он нужен)." },
    "dither": { "type": "string", "enum": ["none", "floyd_steinberg", "bayer"], "default": "none", "description": "Режим дизеринга палитры: none, floyd_steinberg или bayer." },
    "optimize_frames": { "type": "boolean", "default": false, "description": "Кодировать diff-кадры изменённым прямоугольником (disposal 1), если нет стираний; fallback на полные кадры." },
    "overwrite": { "type": "boolean", "default": false },
    "background_task": { "type": "boolean", "default": false },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" }
  }
}
```

**Ответ (`data`):** `{document_id, revision, output: {kind, path?, artifact_id?, resource_uri?, bytes, media_type: "image/gif"}, frame_count: integer, width: integer, height: integer, loop: integer, total_duration_ms: integer, effective_scale: integer, frames_used: [{frame_id, frame_index, duration_ms, delay_cs: integer}], color_handling: {global_palette: boolean, per_frame_palettes: integer, colors_reduced: boolean, dither: string, optimized_frames: boolean}, warnings: Warnings}`. При Task — результат в `tasks/get`.

**Ошибки:** общие экспортные + `TAG_NOT_FOUND`, `FRAME_NOT_FOUND`, `INVALID_ARGUMENT` (одновременно несколько селекторов; пустой выбор; неизвестный `dither`; размеры), `UNSUPPORTED_PARAMETER` (неизвестные поля), `LIMIT_EXCEEDED` (кадры > `maxGifFrames`, размеры/байты/время), `TAG_REPEAT_ZERO_AS_ONE` (warning).

**Ограничения и условия:**

- Селекторы: `tag_id` **или** `frame_ids` **или** `frame_indices` (не более одного); если ничего не задано — все кадры в текущем порядке `frames[]`. Направление тега разворачивается: `forward` — прямой порядок, `reverse` — обратный, `ping_pong` — прямой + обратный без повторения крайних кадров? — **правило:** `ping_pong` = кадры `[0..n-1]` затем `[n-2..1]` для тега длины n≥2; `ping_pong_reverse` = `[n-1..0]` затем `[1..n-2]`; `repeat` учитывается только при `use_tag_repeat=true` (N циклов; `0` → один цикл + `TAG_REPEAT_ZERO_AS_ONE`). Явный `loop` задаёт NETSCAPE2.0 loop count независимо от `repeat`.
- Задержка: `delay_cs = clamp(round(duration_ms / 10), 1, 65535)`; при `duration_ms % 10 != 0` — предупреждение `GIF_DELAY_ROUNDED`; `duration_ms < 10` → `delay_cs=1` + `GIF_DELAY_ROUNDED`.
- Палитра: если все кадры укладываются в `max_colors - (нужен ли прозрачный ? 1 : 0)` цветов — точная глобальная палитра (без потерь); иначе при `palette="auto"`/`per_frame` — локальные палитры с квантованием median cut, `colors_reduced=true`, предупреждение `COLORS_REDUCED`; `palette="global"` при нехватке цветов — глобальная квантованная палитра (median cut по объединению) с `colors_reduced=true`; `dither` (`none`/`floyd_steinberg`/`bayer`) применяется при отображении пикселей на палитру; `max_colors` учитывает прозрачный цвет (резервируется 1 запись, если `background="transparent"` и есть прозрачность или включён `optimize_frames`; если фон цветом и оптимизация выключена — прозрачный индекс не нужен).
- Кадры по умолчанию полные, disposal = 2 (restore to background) при прозрачности/смещении, иначе 1 (do not dispose); при `optimize_frames=true` и отсутствии стираний «непрозрачный → прозрачный» кадры после первого кодируются diff-прямоугольником (disposal 1, неизменённые пиксели — прозрачный индекс; идентичный кадр — 1×1), `optimized_frames=true`; иначе fallback на полные кадры (`optimized_frames=false`); `scale` nearest; `background` цветом запекает фон (прозрачность не нужна).
- Лимиты: число кадров (`maxGifFrames`), размеры (`width*height`, `maxGifPixels`), байты, время; отмена и прогресс.
- Не входит в документный Undo.

**Пример вызова:**

```json
{ "name": "export_gif", "arguments": { "document_id": "doc_01J9Z3K7", "tag_id": "tag_01J9Z100", "path": "exports/hero_idle.gif", "loop": 0, "scale": 4, "background": "transparent", "palette": "auto", "max_colors": 256 } }
```

---

### 9.3. `export_spritesheet`

**Группа:** Export · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false` · **Транзакция:** нет. Task-capable.

**Назначение:** экспортировать кадры (все, тег или выбранные) в Sprite Sheet PNG + JSON-метаданные (`hash` или `array`).

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "path": { "type": "string", "minLength": 1, "maxLength": 1024, "description": "Относительный путь PNG-листа; если не задан — artifact-bundle (лист и JSON — артефакты)." },
    "data_path": { "type": "string", "minLength": 1, "maxLength": 1024, "description": "Относительный путь JSON; по умолчанию — путь листа с расширением .json (требует path)." },
    "overwrite": { "type": "boolean", "default": false },
    "type": { "type": "string", "enum": ["horizontal", "vertical", "rows", "columns", "packed"], "default": "horizontal" },
    "columns": { "type": "integer", "minimum": 1, "maximum": 4096, "description": "Число колонок для type=\"columns\" (или rows/columns по политике). Взаимоисключающе с rows." },
    "rows": { "type": "integer", "minimum": 1, "maximum": 4096, "description": "Число строк для type=\"rows\". Взаимоисключающе с columns." },
    "border_padding": { "type": "integer", "minimum": 0, "maximum": 1024, "default": 0 },
    "shape_padding": { "type": "integer", "minimum": 0, "maximum": 1024, "default": 0 },
    "inner_padding": { "type": "integer", "minimum": 0, "maximum": 1024, "default": 0 },
    "trim": { "type": "boolean", "default": false, "description": "Обрезать прозрачные края каждого кадра (с spriteSourceSize/sourceSize в JSON)." },
    "extrude": { "type": "integer", "minimum": 0, "maximum": 16, "default": 0, "description": "Дублировать краевые пиксели кадра наружу на N пикселей." },
    "ignore_empty": { "type": "boolean", "default": false },
    "scale": { "type": "integer", "minimum": 1, "maximum": 16, "default": 1 },
    "power_of_two": { "type": "boolean", "default": false, "description": "Дополнить лист до степени двойки (прозрачным)." },
    "frames": {
      "type": "object", "additionalProperties": false,
      "description": "Явный выбор кадров: frame_ids или frame_indices (взаимоисключающе); взаимоисключающе с tag_id.",
      "properties": {
        "frame_ids": { "type": "array", "minItems": 1, "maxItems": 2000, "items": { "$ref": "#/$defs/FrameId" } },
        "frame_indices": { "type": "array", "minItems": 1, "maxItems": 2000, "items": { "type": "integer", "minimum": 0 } }
      }
    },
    "tag_id": { "$ref": "#/$defs/TagId", "description": "Экспортировать кадры тега (с учётом direction); взаимоисключающе с frames." },
    "use_tag_repeat": { "type": "boolean", "default": false },
    "layer_id": { "$ref": "#/$defs/LayerId", "description": "Экспортировать только указанный слой (для группы — её композит); reference-слои исключаются." },
    "background": { "oneOf": [{ "const": "transparent" }, { "$ref": "#/$defs/HexColor" }], "default": "transparent" },
    "data_format": { "type": "string", "enum": ["hash", "array"], "default": "hash" },
    "image_filename": { "type": "string", "minLength": 1, "maxLength": 256, "description": "Имя PNG в JSON meta.image; по умолчанию — имя файла листа (или \"spritesheet.png\" для артефакта)." },
    "compression_level": { "type": "integer", "minimum": 0, "maximum": 9 },
    "background_task": { "type": "boolean", "default": false },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" }
  }
}
```

**Ответ (`data`):** `{document_id, revision, outputs: {sheet: {kind: "file"|"artifact", path?: string, artifact_id?: ArtifactId, resource_uri?: string, width: integer, height: integer, bytes: integer, media_type: "image/png"}, data: {kind: "file"|"artifact", path?: string, artifact_id?: ArtifactId, resource_uri?: string, bytes: integer, media_type: "application/json"}}, frame_count: integer, frames: [{frame_id, frame_index, name: string, frame: {x, y, w, h}, duration_ms, trimmed: boolean, sprite_source_size: {x, y, w, h}, source_size: {w, h}}], sheet: {width: integer, height: integer, format: "RGBA8888"|"RGB888"|"INDEXED8"}, revision: integer, warnings: Warnings}`. При Task — результат в `tasks/get`.

**Ошибки:** общие экспортные + `TAG_NOT_FOUND`, `FRAME_NOT_FOUND`, `LAYER_NOT_FOUND`, `INVALID_ARGUMENT` (одновременно `columns` и `rows`; `frames` и `tag_id`; `frame_ids` и `frame_indices`; `data_path` без `path`; нет кадров после `ignore_empty`; padding/extrude вне диапазона; `frames` пуст), `UNSUPPORTED_PARAMETER` (`split_layers`, `split_tags`, `merge_duplicates`, `trim_by_grid`, `filename_format` и др. — отсутствуют в схеме), `LIMIT_EXCEEDED` (площадь/сторона листа, байты JSON/PNG, число кадров), `EXPORT_FAILED` (в т.ч. частичный сбой записи пары файлов).

**Ограничения и условия:**

- **Выбор кадров:** `frames` (`frame_ids` или `frame_indices`) **или** `tag_id` **или** ничего (= все кадры по порядку); тег разворачивается по `direction` (как в `export_gif`), `use_tag_repeat` учитывает `repeat` (0 → один проход + `TAG_REPEAT_ZERO_AS_ONE`). `ignore_empty=true` исключает кадры, чей композит полностью прозрачен (после выбора слоя/фона).
- **Компоновка кадров:** композит кадра (или только `layer_id`; для группы — её изолированный композит; reference-слои исключены; onion/preview нет); фон `transparent` или цвет; `scale` nearest; `trim=true` обрезает прозрачные края (пустой кадр при `trim=true` получает размер 1×1? — **правило:** пустой кадр не обрезается до нуля: represents 1×1 прозрачный с `spriteSourceSize` = исходная позиция/размер? — для пустого кадра `frame.w=h=1` при `trim` и `trimmed=false`; политика может запретить пустые кадры без `ignore_empty` — оставляем 1×1). `extrude` дублирует краевые пиксели кадра наружу на N пикселей (в пределах ячейки; ячейка расширяется на `extrude` с каждой стороны), `inner_padding` добавляет отступ вокруг кадра внутри ячейки; `shape_padding` — между ячейками; `border_padding` — от краёв листа.
- **Раскладка:** `horizontal` — одна строка; `vertical` — один столбец; `columns` — сетка с заданным числом колонок (строки вычисляются); `rows` — сетка с заданным числом строк (колонки вычисляются); `packed` — детерминированная упаковка полками (shelf): сортировка по невозрастанию высоты, затем ширины, затем исходного индекса; выбор ширины полки и итогового размера — детерминированный перебор (см. `11` §5.2, `18`). `power_of_two=true` дополняет ширину/высоту до степеней двойки (прозрачным/фоном). Кадры в JSON перечисляются в порядке выбранной последовательности; `frame.name` = `<title> <index>.png` (index — 0-based в выбранной последовательности; `title` без расширения; санитизация имён файлов).
- **JSON:** `data_format="hash"` → `{frames: {"<name>": {frame, rotated:false, trimmed, spriteSourceSize, sourceSize, duration}}, meta: {app:"Pixora", version:"1.0.0", image, format, size:{w,h}, scale, frameTags?: [...], layers?: [...]}}`; `data_format="array"` → `{frames: [{filename, ...те же поля, duration}], meta: {...}}`. `meta.frameTags`: если выбран `tag_id` — один тег с пересчитанными `from=0, to=n-1` и direction/color; иначе — все теги документа, чьи границы пересекаются с выбранной последовательностью? — **правило:** без `tag_id`/`frames` (все кадры) — все теги документа; при явном `frames` — только теги, полностью лежащие в выбранных кадрах, с пересчитанными индексами (или пусто, если таковых нет); `meta.layers` — сводка слоёв документа (name, opacity, blendMode) либо только выбранный слой при `layer_id`. Цвет `meta.frameTags[].color` — `#RRGGBB`; `format` — `RGBA8888` (или `RGB888`/`INDEXED8` если фон непрозрачен и т.п. — **правило:** всегда `RGBA8888`, PNG пишется RGBA8 с alpha; фон цветом делает альфу 255).
- **Файлы/артефакты:** если `path` задан — лист пишется в `path`, JSON — в `data_path` (по умолчанию тот же путь с `.json`); оба файла пишутся через temp+rename; при ошибке записи JSON ранее переименованный лист откатывается (или возвращается `EXPORT_FAILED` с деталями, если откат невозможен). Если `path` не задан — оба результата в Artifact Store (`outputs.sheet.artifact_id`, `outputs.data.artifact_id`, `resource_uri`); `artifact-bundle` доступен для скачивания по отдельности.
- Не входит в документный Undo; `revision` — ревизия снимка.

**Пример вызова:**

```json
{ "name": "export_spritesheet", "arguments": { "document_id": "doc_01J9Z3K7", "path": "exports/hero_idle.png", "type": "columns", "columns": 4, "shape_padding": 2, "data_format": "hash", "tag_id": "tag_01J9Z100", "scale": 1, "overwrite": false } }
```

---

### 9.4. `export_json_metadata`

**Группа:** Export · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false` · **Транзакция:** нет. Task-capable (для очень больших документов).

**Назначение:** экспортировать метаданные и структуру документа в JSON (слои, кадры, теги, палитры, cel’ы, настройки, пользовательские данные) — без растеризации изображения.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "path": { "type": "string", "minLength": 1, "maxLength": 1024, "description": "Относительный путь .json; если не задан — артефакт." },
    "include_cels": { "type": "boolean", "default": true },
    "include_palette_entries": { "type": "boolean", "default": true },
    "include_user_data": { "type": "boolean", "default": false },
    "include_settings": { "type": "boolean", "default": true },
    "pretty": { "type": "boolean", "default": true },
    "overwrite": { "type": "boolean", "default": false },
    "background_task": { "type": "boolean", "default": false },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" }
  }
}
```

**Ответ (`data`):** `{document_id, revision, output: {kind, path?, artifact_id?, resource_uri?, bytes, media_type: "application/json"}, schema_version: "1.0", counts: {layers: integer, frames: integer, tags: integer, cels: integer, palettes: integer, palette_entries: integer}, warnings: Warnings}`.

**Ошибки:** общие экспортные + `INVALID_ARGUMENT`, `LIMIT_EXCEEDED` (объём JSON), `EXPORT_FAILED`.

**Ограничения и условия:**

- Схема JSON (`schema_version:"1.0"`): `{app: {name:"Pixora", version:"1.0.0"}, schema_version:"1.0", document: {title, canvas: {width, height, pixel_ratio}, color_mode, color_space, revision, created_at?, modified_at?}, layers: [{id, parent_id, kind, name, order, visible, locked, background, continuous, collapsed, opacity, blend_mode, clipping, user_data? (при include_user_data)}], frames: [{index, frame_id, duration_ms, start_ms}], tags: [{tag_id, name, start_frame_id, end_frame_id, start_index, end_index, direction, repeat, color}], palettes: [{palette_id, frame_id, frame_index, name?, source?, transparent_index?, entries?: [{index, hex, name?}] (при include_palette_entries), palette_index? нет}], cels?: [{layer_id, frame_id, content_id, x, y, opacity, z_index}] (при include_cels), settings?: {grid, snap_to_grid, background_preference, user_data?}, metadata?: {title?, created_at?, modified_at?, app_version?, custom? (при include_user_data)}}`.
- Цвета палитры — `#RRGGBB`/`#RRGGBBAA`; cel’ы — в порядке `(frame_index, порядок слоя, layer_id)`; пустые ячейки не перечисляются; JSON детерминирован (порядок полей фиксирован; `pretty=false` — компактный).
- Не зависит от `export_spritesheet` (нет `frames`-координат листа); не входит в документный Undo.

**Пример вызова:**

```json
{ "name": "export_json_metadata", "arguments": { "document_id": "doc_01J9Z3K7", "path": "exports/hero.json", "include_cels": true, "include_palette_entries": true, "pretty": true } }
```

---

### 9.5. `export_ase`

**Группа:** Export · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false` · **Транзакция:** нет. Task-capable.

**Назначение:** экспортировать документ в `.aseprite` (ASE) с слоями, группами, cel’ами, палитрами, тегами, user data и сохранёнными ASE-расширениями.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "path": { "type": "string", "minLength": 1, "maxLength": 1024, "description": "Относительный путь .aseprite/.ase; если не задан — артефакт." },
    "overwrite": { "type": "boolean", "default": false },
    "compression_level": { "type": "integer", "minimum": 0, "maximum": 9, "default": 6, "description": "Уровень zlib-сжатия (0..9)." },
    "skip_unsupported_layers": { "type": "boolean", "default": false, "description": "true — пропускать слои, не представимые в ASE (с предупреждением); false — ошибка UNSUPPORTED_LAYER." },
    "background_task": { "type": "boolean", "default": false },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" }
  }
}
```

**Ответ (`data`):** `{document_id, revision, output: {kind, path?, artifact_id?, resource_uri?, bytes, media_type: "application/x-aseprite"}, frame_count: integer, layer_count: integer, cel_count: integer, written: {layers: integer, cels: integer, tags: integer, palettes: integer}, warnings: Warnings}`. При Task — результат в `tasks/get`.

**Ошибки:** общие экспортные + `UNSUPPORTED_LAYER` (tilemap-слой без сериализуемого tileset и т.п. при `skip_unsupported_layers=false`; `details.layer_id`), `VALUE_OUT_OF_RANGE` (координаты/размеры cel’а вне допустимых для ASE int16/uint16; `details.layer_id`, `frame_id`, `x`, `y`), `UNSUPPORTED_COLOR_MODE` (режим не представим), `LIMIT_EXCEEDED` (размеры/байты/время), `EXPORT_FAILED`.

**Ограничения и условия:**

- Экспортируются все кадры документа (выбор подмножества кадров в v1.0 не поддерживается — параметр отсутствует).
- Маппинг модели: canvas/pixel ratio/color mode; слои снизу вверх с `child level` для групп; флаги (visible, locked→editable=0, background, continuous, reference, collapsed); opacity; blend mode (обратный маппинг 19 режимов; для непредставимых — normal с предупреждением); clipping; cel’ы: `x,y` (int16), opacity, zIndex (int16); cel type 1 (linked) пишется только если контент и **placement** (x,y,opacity,zIndex) совпадают с более ранним cel’ом того же слоя; иначе type 2 (zlib-сжатое изображение). Cel’ы с полностью пустым контентом не пишутся.
- Палитры: chunk `0x2019` для каждой палитры (RGBA + имена записей); per-frame палитры — в соответствующем кадре; `transparent_index` в заголовке для indexed; для справочных палитр >256 записей — big-palette + сохранение избытка в `0x2019` (если политика/формат позволяют; индексы пикселей 0..255).
- Теги: `0x2018` + User Data (RGBA-цвет); direction/repeat по модели; `repeat=0` пишется как 0; `from`/`to` — текущие индексы границ.
- User Data/свойства: `userData`/`metadata.custom`/импортированные ASE-данные записываются, где представимо; несериализуемое — предупреждение `METADATA_NOT_EXPORTED`. ASE slices/tilesets/color profile/external files, сохранённые в `Sprite.assets`/`extensions`, пишутся обратно; собственные расширения Pixora — по возможности в user data (пространство `pixora`) или warning.
- Порядок чанков — как в ASE-кодировщике (Color Profile → Palettes → User Data → Tilesets → Tags → Layers → Slices → Cel’ы; в последующих кадрах — Palette при смене → Cel’ы); `file_size` и размеры патчатся; zlib-поток; заголовок с корректными размерами/флагами.
- Не входит в документный Undo; `revision` — ревизия снимка.

**Пример вызова:**

```json
{ "name": "export_ase", "arguments": { "document_id": "doc_01J9Z3K7", "path": "exports/hero.aseprite", "overwrite": false, "compression_level": 6, "skip_unsupported_layers": false } }
```

## 10. Inspection tools

> `get_pixel` входит и в группу Drawing (§4.8), и в группу Inspection по ТЗ; это один инструмент. Ниже описаны остальные четыре инструмента Inspection.

### 10.1. `get_canvas_info`

**Группа:** Inspection · **Аннотации:** `readOnlyHint:true`, `idempotentHint:true` · **Транзакция:** чтение.

**Назначение:** параметры холста и цветового режима документа.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId", "default": "active" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, revision, width: integer, height: integer, pixel_ratio: {w, h}, color_mode: "rgba"|"indexed"|"grayscale", color_space: "sRGB"|"linear-srgb"|"unspecified", total_pixels: integer, tile_size: 64, frame_count: integer, transparent_index?: integer, has_background_layer: boolean, background_layer_id?: LayerId, warnings: Warnings}`.

**Ошибки:** `DOCUMENT_NOT_FOUND`, `NO_ACTIVE_DOCUMENT`, `INVALID_ARGUMENT`, `PERMISSION_DENIED`, `RATE_LIMITED`.

**Ограничения:** `transparent_index` присутствует только для indexed (действующая палитра первого/активного кадра? — **правило:** `transparent_index` действующей палитры первого кадра; палитры по кадрам могут иметь свои значения — для конкретного кадра см. `get_palette`); `total_pixels = width*height`; `tile_size` — константа движка v1.0 (64); `background_layer_id` — ID фонового слоя, если он есть.

**Пример вызова:** `{ "name": "get_canvas_info", "arguments": { "document_id": "doc_01J9Z3K7" } }`

---

### 10.2. `get_layer_info`

**Группа:** Inspection · **Аннотации:** `readOnlyHint:true` · **Транзакция:** чтение (с `transaction_id` владельца — staged-состояние).

**Назначение:** детальная информация о слое: свойства, счётчики, при необходимости — страница cel’ов по кадрам.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id", "layer_id"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "layer_id": { "$ref": "#/$defs/LayerId" },
    "include_cels": { "type": "boolean", "default": false },
    "frame_from": { "type": "integer", "minimum": 0, "default": 0, "description": "Начальный индекс кадра для страницы cel’ов." },
    "frame_limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 50 },
    "cursor": { "type": "string", "maxLength": 1024 },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, revision, staged?: boolean, layer: {id, parent_id: LayerId|null, kind, name, order, visible, locked, background, continuous, collapsed, opacity, blend_mode, clipping, user_data?: object, child_count: integer, cel_count: integer}, cels?: {items: [{frame_id, frame_index: integer, content_id, x, y, opacity, z_index}], next_cursor?: string}, warnings: Warnings}`.

**Ошибки:** `DOCUMENT_NOT_FOUND`, `NO_ACTIVE_DOCUMENT`, `LAYER_NOT_FOUND`, `TRANSACTION_NOT_OWNER`, `INVALID_ARGUMENT` (frame_from/limit/cursor), `PERMISSION_DENIED`, `RATE_LIMITED`.

**Ограничения и условия:**

- `cel_count` — общее число cel’ов слоя по всем кадрам (для группы — 0); `child_count` — число прямых детей (для не-группы — 0).
- `cels` (при `include_cels=true`) — cel’ы слоя, чьи кадры попадают в диапазон `[frame_from, frame_from+frame_limit)` (по индексу кадра), в порядке возрастания `frame_index`; пагинация — `cursor`/`next_cursor` (привязан к ревизии/параметрам; устаревший → `INVALID_ARGUMENT`); пустые ячейки не перечисляются.
- `user_data` возвращается, если задано и не превышает лимит; для групп `cels=[]`.

**Пример вызова:**

```json
{ "name": "get_layer_info", "arguments": { "document_id": "doc_01J9Z3K7", "layer_id": "lyr_01J9ZA2B", "include_cels": true, "frame_from": 0, "frame_limit": 50 } }
```

---

### 10.3. `get_frame_info`

**Группа:** Inspection · **Аннотации:** `readOnlyHint:true` · **Транзакция:** чтение (с `transaction_id` владельца — staged-состояние).

**Назначение:** детали кадра: длительность, позиция, теги, cel’ы по слоям.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "frame_id": { "$ref": "#/$defs/FrameId", "description": "Кадр: frame_id или frame_index; по умолчанию — активный кадр контекста." },
    "frame_index": { "type": "integer", "minimum": 0 },
    "include_cels": { "type": "boolean", "default": true },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, revision, staged?: boolean, frame: {frame_id, index: integer, duration_ms, start_ms, tags: [{tag_id, name}]}, cels?: [{layer_id, layer_name, content_id, x, y, opacity, z_index}], warnings: Warnings}`.

**Ошибки:** `DOCUMENT_NOT_FOUND`, `NO_ACTIVE_DOCUMENT`, `FRAME_NOT_FOUND`, `TRANSACTION_NOT_OWNER`, `INVALID_ARGUMENT` (оба селектора кадра), `PERMISSION_DENIED`, `RATE_LIMITED`.

**Ограничения и условия:**

- `cels` (при `include_cels=true`) — все непустые cel’ы кадра, в порядке обхода дерева слоёв снизу вверх (siblings по `order`, родитель перед детьми; cel’ы только у image/reference/tilemap); группы не имеют cel’ов.
- `start_ms` — сумма длительностей предыдущих кадров; `tags` — теги, чей диапазон включает кадр (в порядке списка тегов).
- Селектор кадра: `frame_id` или `frame_index` (взаимоисключающе); если не задан — активный кадр контекста (по умолчанию первый).

**Пример вызова:**

```json
{ "name": "get_frame_info", "arguments": { "document_id": "doc_01J9Z3K7", "frame_index": 2, "include_cels": true } }
```

---

### 10.4. `get_document_preview`

**Группа:** Inspection · **Аннотации:** `readOnlyHint:true`, `idempotentHint:true` · **Транзакция:** чтение/рендер (не меняет документ; с `transaction_id` владельца — staged-preview). **Основной визуальный инструмент агента.**

**Назначение:** получить визуальное PNG-превью документа: кадр (по умолчанию), конкретный кадр, слой, регион или Sprite Sheet Preview; проверить результат после изменений (включая промежуточный staged-результат до commit).

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId", "default": "active" },
    "target": { "type": "string", "enum": ["document", "frame", "layer", "region", "spritesheet"], "default": "document" },
    "frame_id": { "$ref": "#/$defs/FrameId", "description": "Кадр для target=document/frame/layer/region; по умолчанию — активный кадр контекста (или первый)." },
    "frame_index": { "type": "integer", "minimum": 0 },
    "layer_id": { "$ref": "#/$defs/LayerId", "description": "Обязателен для target=layer." },
    "region": { "$ref": "#/$defs/Rect", "description": "Обязателен для target=region; клиппируется холстом." },
    "scale": { "type": "integer", "minimum": 1, "maximum": 16, "default": 1, "description": "Желаемый целочисленный nearest-масштаб (может быть уменьшен лимитами; см. effective_scale)." },
    "max_width": { "type": "integer", "minimum": 64, "maximum": 4096, "description": "Максимальная ширина превью (по умолчанию — политика, например 1024)." },
    "max_height": { "type": "integer", "minimum": 64, "maximum": 4096, "description": "Максимальная высота превью (по умолчанию — политика, например 1024)." },
    "background": {
      "oneOf": [{ "enum": ["transparent", "checker"] }, { "$ref": "#/$defs/HexColor" }],
      "default": "transparent",
      "description": "transparent — PNG с альфой; checker — шахматный узор, запечённый в RGBA/RGB; #RRGGBB(AA) — цвет фона."
    },
    "onion_skin": {
      "type": "object", "additionalProperties": false,
      "description": "Призраки соседних кадров (только для target=document/frame/layer).",
      "properties": {
        "enabled": { "type": "boolean", "default": false },
        "type": { "type": "string", "enum": ["merge", "red_blue_tint"], "default": "merge" },
        "position": { "type": "string", "enum": ["behind", "in_front"], "default": "behind" },
        "prev_frames": { "type": "integer", "minimum": 0, "maximum": 8, "default": 1 },
        "next_frames": { "type": "integer", "minimum": 0, "maximum": 8, "default": 1 },
        "opacity_base": { "type": "integer", "minimum": 0, "maximum": 255, "default": 68 },
        "opacity_step": { "type": "integer", "minimum": 0, "maximum": 255, "default": 28 },
        "loop_tag": { "type": "boolean", "default": true },
        "current_layer_only": { "type": "boolean", "default": false },
        "tag_id": { "$ref": "#/$defs/TagId" }
      }
    },
    "include_reference_layers": { "type": "boolean", "default": false },
    "transaction_id": { "$ref": "#/$defs/TransactionId", "description": "Staged-preview незакоммиченных изменений владельца транзакции." },
    "context_id": { "$ref": "#/$defs/ContextId" },
    "revision": { "type": "integer", "minimum": 1, "description": "Retained committed revision (>= 1); requires revision_epoch; mutually exclusive with transaction_id." },
    "revision_epoch": { "$ref": "#/$defs/HistoryEpochId", "description": "History generation identifier (ep_...) required when revision is specified." },
    "sheet": {
      "type": "object", "additionalProperties": false,
      "description": "Параметры для target=spritesheet (подмножество параметров export_spritesheet без JSON).",
      "properties": {
        "type": { "type": "string", "enum": ["horizontal", "vertical", "rows", "columns", "packed"], "default": "horizontal" },
        "columns": { "type": "integer", "minimum": 1, "maximum": 4096 },
        "rows": { "type": "integer", "minimum": 1, "maximum": 4096 },
        "border_padding": { "type": "integer", "minimum": 0, "maximum": 1024, "default": 0 },
        "shape_padding": { "type": "integer", "minimum": 0, "maximum": 1024, "default": 0 },
        "inner_padding": { "type": "integer", "minimum": 0, "maximum": 1024, "default": 0 },
        "trim": { "type": "boolean", "default": false },
        "extrude": { "type": "integer", "minimum": 0, "maximum": 16, "default": 0 },
        "ignore_empty": { "type": "boolean", "default": false },
        "power_of_two": { "type": "boolean", "default": false },
        "frame_ids": { "type": "array", "minItems": 1, "maxItems": 2000, "items": { "$ref": "#/$defs/FrameId" } },
        "frame_indices": { "type": "array", "minItems": 1, "maxItems": 2000, "items": { "type": "integer", "minimum": 0 } },
        "tag_id": { "$ref": "#/$defs/TagId" },
        "use_tag_repeat": { "type": "boolean", "default": false },
        "layer_id": { "$ref": "#/$defs/LayerId" }
      }
    }
  }
}
```

**Ответ (MCP `result`):**

- `resultType:"complete"`, `isError:false`;
- `content[0]`: `{ "type": "image", "data": "<base64 PNG>", "mimeType": "image/png" }`;
- `content[1]`: `{ "type": "text", "text": "<JSON-сводка structuredContent>" }`;
- `content[2]` (опционально): `{ "type": "resource_link", "uri": "pixora://artifacts/art_...", "name": "preview.png", "mimeType": "image/png" }`;
- `structuredContent`: `{ok:true, data:{document_id, revision: integer, target, width: integer, height: integer, effective_scale: number, source_size: {width: integer, height: integer}, rendered_region: {x, y, width, height}, staged: boolean, artifact_id?: ArtifactId, resource_uri?: string, truncated: boolean, warnings: Warnings}, meta: {...}}`.

**Ошибки:** `DOCUMENT_NOT_FOUND`, `NO_ACTIVE_DOCUMENT`, `LAYER_NOT_FOUND`, `FRAME_NOT_FOUND`, `TAG_NOT_FOUND`, `TRANSACTION_NOT_OWNER`, `INVALID_ARGUMENT` (для `target=layer` не задан `layer_id`; для `target=region` не задан `region`; одновременно `frame_id`/`frame_index`; `columns`+`rows`; пустой выбор кадров; параметры onion skin), `LIMIT_EXCEEDED` (невозможно уложиться в лимиты размеров/байт; слишком много призраков/кадров), `UNSUPPORTED_PARAMETER` (неизвестные поля), `PERMISSION_DENIED`, `CANCELLED`, `RATE_LIMITED`, `INTERNAL_ERROR` (ошибка рендера).

**Семантика `target`:**

| target | Что рендерится | Обязательные параметры |
|---|---|---|
| `document` | Композит кадра по умолчанию: активный кадр контекста (или первый, если контекст не задан); видимые слои, clip groups, isolated groups; reference-слои только при `include_reference_layers=true`; onion skin — если включён в `onion_skin` | — |
| `frame` | Композит указанного кадра (`frame_id`/`frame_index`; по умолчанию активный кадр контекста/первый) | — |
| `layer` | Только указанный слой: для `image`/`reference`/`tilemap` — его cel в кадре (без остальных слоёв); для `group` — изолированный композит поддерева группы (с её opacity/blend/clipping-взаимодействиями внутри); onion skin для `layer` применяется к тому же слою/группе покадрово; если `current_layer_only=true` — только этот слой и для призраков | `layer_id` |
| `region` | Композит кадра, обрезанный до `region` (координаты холста; регион клиппируется холстом; отрицательные x/y допустимы) | `region` |
| `spritesheet` | Sprite Sheet Preview по параметрам `sheet` (кадры/тег/слой/раскладка/padding/trim/extrude/ignore_empty/power_of_two); без JSON; лимит кадров/площади/байт | — (если `sheet` не задан — значения по умолчанию: все кадры, horizontal) |

**Ограничения и лимиты (политики, не perf-обещания):**

- `max_width`/`max_height` по умолчанию — политика (например, 1024×1024); допустимый диапазон 64..4096. `maxPreviewBytes` — например, 2 МиБ на PNG.
- **Масштаб и уменьшение:** базовый размер — `source_size` (холст/регион/лист). Требуемый размер = `ceil(source_size * scale)` (для листа — с учётом раскладки и `scale` из `sheet`; для `target=spritesheet` параметр `scale` верхнего уровня не используется — масштаб листа задаётся в `sheet`? — **правило:** для `spritesheet` используется `scale` верхнего уровня как масштаб листа (по умолчанию 1), а `sheet` не имеет собственного `scale`; см. схему). Если ширина/высота превышают `max_width`/`max_height`: `effective_scale = min(scale, max(1, floor(max_width/width)), max(1, floor(max_height/height)))`; если и при `effective_scale=1` сторона больше лимита — дополнительное целочисленное уменьшение `down = max(ceil(width/max_width), ceil(height/max_height))` (выборка каждого `down`-го пикселя, nearest); итоговый `effective_scale` = `scale_reduced / down` (число с плавающей точкой; например, 0.5, 0.25); `truncated=true`. Если PNG-байты превышают `maxPreviewBytes` — дополнительное уменьшение (down ×2) до соблюдения лимита; если и это невозможно (даже 1×1/минимальный размер не проходит) → `LIMIT_EXCEEDED`. Клиент может задать меньшие `max_width`/`max_height`, чтобы получить компактное превью.
- **Фон:** `transparent` — RGBA8 PNG с альфой (прозрачные пиксели сохраняются); `checker` — шахматный узор (фиксированный размер клетки, например 8×8 пикселей экрана; цвета — фиксированная пара, детерминированно) запекается в RGB, альфа 255; `#RRGGBB`/`#RRGGBBAA` — композит поверх цвета (для `#RRGGBBAA` с alpha<255 итоговая альфа соответственно).
- **Onion skin:** `prev_frames + next_frames <= 8` (политика); прозрачность `opacity_k = clamp(opacity_base - opacity_step*(k-1), 0, 255)`; выбор соседей с учётом `loop_tag`/`tag_id`; `position` behind/in_front; `type` merge/red_blue_tint (формулы — `10` §4.4); призраки не попадают в `SceneTileCache`; onion skin недоступен для `region` и `spritesheet`? — **правило:** для `region` onion skin применяется к тому же региону покадрово (если задан), для `spritesheet` игнорируется с предупреждением `ONION_SKIN_IGNORED` (или `INVALID_ARGUMENT`, если `onion_skin.enabled=true` и target=spritesheet — **выбираем `INVALID_ARGUMENT`**, чтобы не было тихого игнорирования).
- **Staged-preview:** при `transaction_id` владельца рендерится staged-состояние (overlay транзакции) с `staged:true`, `revision = base_revision`; onion skin/фон/лимиты применяются как обычно; чужой `transaction_id` → `TRANSACTION_NOT_OWNER`. Staged-preview не включает незакоммиченные изменения других принципалов и не меняет кэш сцены mainline.
- **Слои/видимость:** скрытые слои исключаются; reference-слои исключаются, если `include_reference_layers=false`; группы — по правилам `05` (pass-through/isolated); clipping — по `05` §3.2; cel’ы, выходящие за холст (Move cel), клиппируются.
- **Артефакт:** если создаётся артефакт превью (для `resource_link`), он живёт в Artifact Store по TTL и доступен через `pixora://artifacts/art_...`/`get_artifact`; `artifact_id`/`resource_uri` могут отсутствовать, если политика не сохраняет превью-артефакты (тогда только `image` content).
- **Детерминизм:** одинаковые вход и ревизия → одинаковые PNG-байты (кодировщик детерминирован); превью без onion/preview-оверлеев при `scale=1` и `background="transparent"` побайтово совпадает с `export_png` (RGBA8, без `region`-отличий) — используется в parity-тестах.

**Пример вызова:**

```json
{ "name": "get_document_preview", "arguments": { "document_id": "doc_01J9Z3K7", "target": "frame", "frame_index": 0, "scale": 2, "background": "checker", "transaction_id": "tx_01J9Z8QK" } }
```

---


### 10.5. `get_document_context`

**Группа:** AI Context · **Аннотации:** `readOnlyHint:true`, `destructiveHint:false`, `idempotentHint:true` · **Транзакция:** чтение (с `transaction_id` владельца — staged-снимок).

**Назначение:** компактный детерминированный снимок фактов документа/editing context/lease с `revision`, `revision_epoch`, `state_hash`, `context_seq`, секциями, `detail`, `token_budget` (`pixora-token-v1`), `truncated`/`omitted`/`budget` и отдельной производной advisory-секцией `analysis`. Цвета новых DTO — `#RRGGBBAA`. Строки документа — недоверенные данные.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId", "default": "active" },
    "sections": { "type": "array", "minItems": 1, "maxItems": 12, "items": { "type": "string", "enum": ["document", "animation", "layers", "frames", "tags", "palette", "selection", "history", "lease", "editing_context", "cels", "analysis"] } },
    "detail": { "type": "string", "enum": ["summary", "standard", "full"], "default": "standard" },
    "token_budget": { "type": "integer", "minimum": 256, "maximum": 16000, "default": 2000 },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ:** `data:{context_version, document_id, revision, revision_epoch, state_hash, context_seq, staged, base_revision, event_seq, revision_window, document, animation, layers, frames, tags, palette, selection, history, lease, editing_context, cels?, analysis, truncated, omitted, budget, warnings}`; `budget:{requested_tokens, estimated_tokens, estimator, detail, sections_requested, sections_included, omitted_sections, reductions, truncated}`. Ошибки: `DOCUMENT_NOT_FOUND`, `NO_ACTIVE_DOCUMENT`, `INVALID_ARGUMENT`, `VALUE_OUT_OF_RANGE`, `LIMIT_EXCEEDED` (малый бюджет с `minimum_required_tokens`), транзакционные ошибки, `PERMISSION_DENIED`.

### 10.6. `get_document_changes`

**Группа:** AI Context · **Аннотации:** `readOnlyHint:true`, `destructiveHint:false`, `idempotentHint:true` · **Транзакция:** чтение (с `transaction_id` владельца — delta до staged-overlay).

**Назначение:** точный структурный delta от `since_revision` до текущей committed/staged ревизии с проверками `revision_epoch` и `since_state_hash`. `resync_required:true` — успешный ответ (`changes:null`, полная invalidation); `revision_ahead` → `REVISION_CONFLICT`. Глобальная квота `max_changes` с приоритетом `layers → frames → palettes → tags → cels → history_entries`.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["since_revision", "revision_epoch", "since_state_hash"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId", "default": "active" },
    "since_revision": { "type": "integer", "minimum": 0, "default": 0 },
    "revision_epoch": { "$ref": "#/$defs/HistoryEpochId" },
    "since_state_hash": { "$ref": "#/$defs/StateHash" },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "include_history": { "type": "boolean", "default": true },
    "max_changes": { "type": "integer", "minimum": 1, "maximum": 1000, "default": 200 }
  }
}
```

**Ответ:** `data:{context_version, document_id, revision_epoch, from_revision, to_revision, from_state_hash, to_state_hash, revision, state_hash, staged, base_revision, resync_required, resync_reason, no_change, oldest_available_revision, event_seq, changes, history_entries, counts, truncated, omitted, change_budget, invalidation, warnings}`. Ошибки: `DOCUMENT_NOT_FOUND`, `INVALID_ARGUMENT`, `VALUE_OUT_OF_RANGE`, `REVISION_CONFLICT` (`details.reason:"revision_ahead"`), транзакционные ошибки, `PERMISSION_DENIED`.

### 10.7. `get_image_diff`

**Группа:** AI Context / Visual · **Аннотации:** `readOnlyHint:true`, `destructiveHint:false`, `idempotentHint:true` · **Транзакция:** чтение; `base`/`target` могут быть historical revision (с `revision_epoch`) или staged-overlay владельца.

**Назначение:** визуальное попиксельное сравнение двух композитов после рендера: прозрачные пиксели (`alpha==0`) нормализуются к `(0,0,0,0)`, для `alpha>0` сравниваются 4 канала; возвращаются `changed_pixels`, `bbox`, `changed_regions` (16×16 tile-runs), `changed_ratio`, стороны `base`/`target`; опционально PNG-превью целевой стороны (артефакт создаётся в Phase C). Checked arithmetic/лимиты применяются до рендера/аллокаций.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId", "default": "active" },
    "base": { "type": "object", "additionalProperties": false, "dependentRequired": {"revision": ["revision_epoch"]}, "properties": { "revision": { "type": "integer", "minimum": 1 }, "revision_epoch": { "$ref": "#/$defs/HistoryEpochId" }, "transaction_id": { "$ref": "#/$defs/TransactionId" }, "frame_id": { "$ref": "#/$defs/FrameId" }, "frame_index": { "type": "integer", "minimum": 0 }, "layer_id": { "$ref": "#/$defs/LayerId" } } },
    "target": { "type": "object", "additionalProperties": false, "dependentRequired": {"revision": ["revision_epoch"]}, "properties": { "revision": { "type": "integer", "minimum": 1 }, "revision_epoch": { "$ref": "#/$defs/HistoryEpochId" }, "transaction_id": { "$ref": "#/$defs/TransactionId" }, "frame_id": { "$ref": "#/$defs/FrameId" }, "frame_index": { "type": "integer", "minimum": 0 }, "layer_id": { "$ref": "#/$defs/LayerId" } } },
    "region": { "$ref": "#/$defs/Rect" },
    "include_changed_regions": { "type": "boolean", "default": true },
    "max_changed_regions": { "type": "integer", "minimum": 1, "maximum": 64, "default": 16 },
    "include_preview": { "type": "boolean", "default": false }
  }
}
```

**Ответ:** `data:{context_version, document_id, revision, revision_epoch, state_hash, identical, changed_pixels, unchanged_pixels, total_pixels, changed_ratio, bbox, changed_regions, changed_regions_truncated, changed_regions_included, region, base, target, preview, warnings}`; MCP `content` содержит `image` и `resource_link` при `include_preview=true`. Ошибки: `DOCUMENT_NOT_FOUND`, `LAYER_NOT_FOUND`, `FRAME_NOT_FOUND`, `INVALID_ARGUMENT`, `OUT_OF_BOUNDS`, `CONFLICT` (`canvas_size_changed`), `REVISION_CONFLICT` (`revision_epoch_mismatch|revision_evicted|revision_ahead`), `LIMIT_EXCEEDED`, `PERMISSION_DENIED`, транзакционные ошибки.

### 10.8. `inspect_region`

**Группа:** AI Context / Visual · **Аннотации:** `readOnlyHint:true`, `destructiveHint:false`, `idempotentHint:true` · **Транзакция:** чтение (historical revision или staged-overlay владельца).

**Назначение:** рендер области/слоя/кадра 1:1 и детерминированная статистика (opaque/semi/transparent, coverage, opaque_bbox/content_bbox, уникальные цвета top-N в `#RRGGBBAA`) с опциональным PNG 1:1 и артефактом (Phase C). Область клиппируется холстом; checked arithmetic/лимиты до рендера/аллокаций.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["x", "y", "width", "height"],
  "dependentRequired": {"revision": ["revision_epoch"]},
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId", "default": "active" },
    "frame_id": { "$ref": "#/$defs/FrameId" },
    "frame_index": { "type": "integer", "minimum": 0 },
    "layer_id": { "$ref": "#/$defs/LayerId" },
    "x": { "type": "integer", "minimum": -1000000, "maximum": 1000000 },
    "y": { "type": "integer", "minimum": -1000000, "maximum": 1000000 },
    "width": { "type": "integer", "minimum": 1, "maximum": 1000000 },
    "height": { "type": "integer", "minimum": 1, "maximum": 1000000 },
    "revision": { "type": "integer", "minimum": 1 },
    "revision_epoch": { "$ref": "#/$defs/HistoryEpochId" },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "context_id": { "$ref": "#/$defs/ContextId" },
    "include_image": { "type": "boolean", "default": true },
    "max_colors": { "type": "integer", "minimum": 1, "maximum": 256, "default": 64 }
  }
}
```

**Ответ:** `data:{context_version, document_id, revision, revision_epoch, state_hash, staged, base_revision, frame_id, frame_index, layer_id, requested_region, region, clipped, size, total_pixels, opaque_pixels, semi_transparent_pixels, transparent_pixels, non_transparent_pixels, coverage_ratio, opaque_bbox, content_bbox, unique_colors, colors, colors_truncated, image, warnings}`; MCP `content` содержит `image` и `resource_link` при `include_image=true`. Ошибки: `DOCUMENT_NOT_FOUND`, `FRAME_NOT_FOUND`, `LAYER_NOT_FOUND`, `INVALID_ARGUMENT`, `OUT_OF_BOUNDS`, `REVISION_CONFLICT`, `LIMIT_EXCEEDED`, `PERMISSION_DENIED`, транзакционные ошибки.

## 11. Дополнительные инструменты (Batch / History / Tasks)

### 11.1. `apply_operations`

**Группа:** Batch (дополнительный) · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false`, `idempotentHint:false` (с `idempotency_key` — true) · **Транзакция:** одна явная/внутренняя транзакция при `atomic=true`; при `atomic=false` — по авто-транзакции на операцию. Task-capable (`background=true`).

**Назначение:** выполнить массовый план операций документа за один вызов: атомарно (по умолчанию — полный откат при любой ошибке, одна запись Undo) или с частичным выполнением (`atomic=false`); при необходимости — как фоновую задачу.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id", "operations"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "operations": {
      "type": "array", "minItems": 1, "maxItems": 2000,
      "items": {
        "type": "object", "additionalProperties": false, "required": ["op"],
        "properties": {
          "op": { "type": "string", "description": "Имя мутирующей операции документа (см. список ниже)." },
          "params": { "type": "object", "description": "Параметры операции; document_id, transaction_id, expected_revision, expected_revision_epoch, expected_state_hash, idempotency_key, context_id запрещены." }
        }
      }
    },
    "transaction_id": { "$ref": "#/$defs/TransactionId", "description": "Присоединиться к открытой явной транзакции (тогда atomic=false запрещён)." },
    "atomic": { "type": "boolean", "default": true },
    "stop_on_error": { "type": "boolean", "default": true, "description": "Только при atomic=false: остановиться на первой ошибке (true) или продолжить (false)." },
    "label": { "type": "string", "minLength": 1, "maxLength": 120, "description": "Метка записи Undo (для atomic=true); по умолчанию — авто (\"AI: apply_operations (N)\")." },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "expected_revision_epoch": { "$ref": "#/$defs/HistoryEpochId", "description": "Ожидаемое поколение истории (ep_...); несовпадение → REVISION_CONFLICT (revision_epoch_mismatch)." },
    "expected_state_hash": { "$ref": "#/$defs/StateHash", "description": "Ожидаемый state_hash базового состояния (16 lowercase hex); несовпадение → REVISION_CONFLICT (state_hash_mismatch)." },
    "background": { "type": "boolean", "default": false, "description": "Выполнить как Task (возвращает CreateTaskResult при поддержке Tasks клиентом)." },
    "task_id": { "$ref": "#/$defs/TaskId", "description": "Привязать план к существующей задаче." },
    "context_id": { "$ref": "#/$defs/ContextId" },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" }
  }
}
```

**Разрешённые операции в `operations[].op` (v1.0):**

- **Layer:** `create_layer`, `delete_layer`, `rename_layer`, `move_layer`, `set_layer_visibility`, `set_layer_opacity`, `set_layer_blend_mode`, `set_layer_properties`;
- **Drawing:** `draw_pixel`, `draw_pixels` (пакет пикселей/горизонтальных runs), `outline_region` (автоматическая внешняя обводка существующего cel на 1..8 px), `draw_line`, `draw_rectangle`, `draw_ellipse`, `draw_polygon`, `fill_area`, `erase_area`, `move_layer_content`, `draw_polyline` (API-примитив);
- **Transforms/Copy (API-примитивы внутри плана):** `flip_layer` (`axis: horizontal|vertical`), `rotate_layer` (`angle: 90|180|270`, 90/270 требуют квадратный холст), `flip_frame`, `rotate_frame`, `replace_color` (`from`/`to` ColorValue или hex-строка), `copy_region` (`rect`, `dest_x`, `dest_y`, опционально `dest_layer_id`/`dest_frame_id`/`dest_frame_index`, `flip_horizontal`, `flip_vertical`, `include_transparent`), `transform_region` (`rect`, `dx`/`dy`, `angle: 0|90|180|270`, `flip_horizontal`/`flip_vertical`, `erase_source`, опционально `dest_layer_id`/`dest_frame_id`/`dest_frame_index`), `duplicate_layer`;
- **Import:** `import_image` (PNG из workspace root в слой/кадр: `mode=replace|overlay`);
- **Selection:** `create_selection`, `clear_selection`, `invert_selection`, `move_selection`, `delete_selection_content`;
- **Animation:** `create_frame`, `delete_frame`, `duplicate_frame`, `reorder_frames`, `set_frame_duration`, `set_frame_durations`, `create_animation_tag`, `update_animation_tag`, `delete_animation_tag`;
- **Palette:** `create_palette`, `add_palette_color`, `remove_palette_color`, `set_palette_color`, `set_palette`, `set_palette_transparent_index`.

**Запрещены в плане** (→ `UNSUPPORTED_OPERATION` с `operation_index`): `create_document`, `open_document`, `save_document`, `close_document`, `begin_transaction`, `commit_transaction`, `rollback_transaction`, `undo`, `redo`, `apply_operations` (вложенность), `export_*`, `set_foreground_color`, `set_background_color`, `set_active_document`, `revoke_write_lease`, `cancel_task`, `playback_*`, а также любые операции вне списка.

**Ответ (`data`) — синхронный режим:**

- `atomic=true`, успех: `{document_id, revision: integer, undo_entry_id: string|null, atomic: true, completed: integer, failed_count: 0, results: [{index: integer, op: string, ok: true, revision: integer (для atomic — итоговая ревизия после commit; в явной транзакции — base_revision), data: object, error: null}], warnings: Warnings}`; `meta.undo_entry_id`, `meta.revision`, `meta.transaction_id?`.
- `atomic=false`: `{document_id, revision: integer (текущая ревизия после выполненных операций), atomic: false, completed: integer, failed_count: integer, results: [{index, op, ok: boolean, revision?: integer (ревизия после успешной операции), data?: object, error?: {code, message, details?, retryable}}], warnings: Warnings}`; ответ `ok:true`, даже если часть операций не удалась; `meta.undo_entry_id` отсутствует (записи создавались по операциям).
- **Фоновый режим:** `CreateTaskResult` (`resultType:"task"`, `taskId`, `status:"working"`, ...); по завершении `tasks/get` → `completed.result` = CallToolResult с тем же `data`, что в синхронном режиме (или `failed.error`).

**Ошибки (синхронный `atomic=true`, ошибка любой операции):** tool execution error с кодом ошибки операции, `details: {operation_index: integer (0-based), op: string, completed_count: integer (число успешно выполненных до ошибки), rolled_back: true, cause?: {...}}`; mainline не изменён, ревизия не увеличена, запись Undo не создана. Дополнительно: `INVALID_ARGUMENT` (пустой список; > лимита; `atomic=false` вместе с `transaction_id`; запрещённые поля внутри `params`; неизвестная структура), `UNSUPPORTED_OPERATION` (`op` не разрешён; `details.operation_index`), `LIMIT_EXCEEDED` (размер плана/staging/время), `WRITE_LEASE_HELD`, `TRANSACTION_*`, `REVISION_CONFLICT` (первая операция/начало транзакции), `CANCELLED` (отмена запроса → полный rollback незакоммиченной транзакции), `DOCUMENT_NOT_FOUND`, `NO_ACTIVE_DOCUMENT`, `PERMISSION_DENIED`, `RATE_LIMITED`.

**Ограничения и условия:**

- Все операции плана выполняются над одним `document_id`; вложенные `params` **не могут** содержать `document_id`, `transaction_id`, `expected_revision`, `idempotency_key`, `context_id` (наследуются/не применимы) — иначе `INVALID_ARGUMENT` (`details.operation_index`, `details.field`). `expected_revision` проверяется один раз: для собственной транзакции — на начало выполнения; для переданной `transaction_id` — на commit/начало (см. `12` §5.3).
- `atomic=true` + собственная транзакция: все операции идут в одном staging; при ошибке overlay отбрасывается; при успехе — один commit (`revision+1`) и одна запись Undo с `origin.kind="mcp"`, `label`, `task_id?`.
- `atomic=true` + переданный `transaction_id`: операции добавляются в существующую транзакцию; commit выполняет **клиент** отдельным `commit_transaction` (запись Undo создаётся там); ошибка операции → транзакция `Failed`, ответ с `operation_index`/`rolled_back:false`? — **правило:** для переданной транзакции при ошибке overlay сохраняется в состоянии `Failed` до `rollback`/TTL, `rolled_back:false`, `rolled_back` не применимо; клиент обязан вызвать `rollback_transaction`. При успехе ревизия не меняется до `commit_transaction` (`revision` = base).
- `atomic=false`: каждая операция — отдельная авто-транзакция (со своей записью Undo, если есть изменения): ошибка не откатывает предыдущие успешные; `stop_on_error` управляет продолжением; `revision` в ответе — текущая после всех выполненных; `results[i].revision` — ревизия после операции.
- Отмена in-flight запроса (`notifications/cancelled`/закрытие SSE) → cooperative cancel: для `atomic=true` — rollback незакоммиченной транзакции; для `atomic=false` — остановка после текущей операции (уже выполненные остаются).
- Фоновая задача (`background=true` или решение адаптера): `CreateTaskResult`; прогресс — `TaskProgress`/`statusMessage`; отмена — `tasks/cancel`/`cancel_task` (кооперативная; незакоммиченная транзакция откатывается); результат — `tasks/get`/`get_task_status`.
- План не может менять документ частично «наполовину» при `atomic=true`; для «черновых» многошаговых задач с промежуточным просмотром рекомендуется явная транзакция `begin_transaction` → операции → `get_document_preview(transaction_id)` → `commit_transaction`.

**Пример вызова:**

```json
{
  "name": "apply_operations",
  "arguments": {
    "document_id": "doc_01J9Z3K7",
    "label": "AI: add two frames and draw",
    "atomic": true,
    "operations": [
      { "op": "duplicate_frame", "params": { "source_frame": { "frame_index": 0 }, "mode": "auto", "include_in_tags": false } },
      { "op": "set_frame_duration", "params": { "frame_index": 1, "duration_ms": 90 } },
      { "op": "draw_rectangle", "params": { "frame_index": 1, "rect": { "x": 8, "y": 8, "width": 24, "height": 16 }, "filled": true, "color": { "hex": "#B13E53FF" } } }
    ]
  }
}
```

---

### 11.2. `plan_operations`

**Группа:** Batch / Planning · **Аннотации:** `readOnlyHint:true`, `destructiveHint:false`, `idempotentHint:true` · **Транзакция:** чтение/dry-run (не меняет документ, историю, revision или lease; с `transaction_id` владельца планирует поверх текущего staged-overlay). Двухфазное выполнение: Phase A — снимок базового состояния, Phase B — симуляция плана на изолированном overlay и pure-рендер preview, Phase C — артефакт preview.

**Назначение:** проверить будущий план операций без применения: валидация шагов, оценка структурного влияния (counts/changed sections/dirty/pixel_changes), список destructive-шагов, базовые `revision`/`revision_epoch`/`state_hash_before` для guard-коммита и опциональный PNG-превью результата. После успешной проверки тот же план применяется через `apply_operations` с `expected_revision`, `expected_revision_epoch`, `expected_state_hash` из ответа планировщика; любое изменение базы между plan и apply даёт `REVISION_CONFLICT`. Строки документа — недоверенные данные.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["operations"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId", "default": "active" },
    "operations": {
      "type": "array", "minItems": 1, "maxItems": 2000,
      "items": {
        "type": "object", "additionalProperties": false, "required": ["op"],
        "properties": {
          "op": { "type": "string", "description": "Имя мутирующей операции документа (тот же список, что в apply_operations)." },
          "params": { "type": "object", "description": "Параметры операции; document_id, transaction_id, expected_revision, expected_revision_epoch, expected_state_hash, idempotency_key, context_id запрещены." }
        }
      }
    },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "context_id": { "$ref": "#/$defs/ContextId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "expected_revision_epoch": { "$ref": "#/$defs/HistoryEpochId" },
    "expected_state_hash": { "$ref": "#/$defs/StateHash" },
    "include_preview": { "type": "boolean", "default": false, "description": "Отрендерить PNG-превью планируемого результата (артефакт/лейбл plan_preview.png) при валидном плане." }
  }
}
```

**Ответ (`data`):** `{plan_version:"1.0", document_id, revision (base_revision), revision_epoch, state_hash_before, staged, base_revision, transaction_id, valid, no_change, predicted_revision, operations_total, completed_count, failed_count, results:[{index, op, ok, error?}], failed_step: null|{index, op, error}, impact: null|{changed, document_changed, canvas_changed, selection_changed, changed_sections, counts:{layers, frames, tags, palettes, cels}, pixel_changes:{changed, layer_count, frame_count}, dirty}, destructive_steps:[{index, op}], contains_destructive, preview: null|{media_type, bytes_base64, width, height, png_bytes}, warnings}`. Для `include_preview=true` дополнительно добавляются `artifact_id`/`resource_uri` (Phase C), а MCP-адаптер упаковывает `image` content + `resource_link` и удаляет `bytes_base64` из `structuredContent`.

- **Семантика:** `valid:false` — успешный ответ планировщика (`ok:true`), означающий ошибку шага при runtime-валидации: `completed_count` — число успешных шагов до ошибки, `failed_step.error` содержит код/детали (с `operation_index`, `completed_count`, `rolled_back:true`, `op`, `document_id`), `impact`/`preview` = `null`; документ не менялся. Структурные ошибки плана (пустой список, > `limits.max_plan_operations`, неизвестная/неразрешённая операция, запрещённые ключи во вложенных params, неверные guard-форматы) возвращаются обычным `ErrorEnvelope` (`INVALID_ARGUMENT`/`LIMIT_EXCEEDED`/`UNSUPPORTED_OPERATION`). Предусловия `expected_revision`/`expected_revision_epoch`/`expected_state_hash` проверяются до симуляции (несовпадение → `REVISION_CONFLICT` с `details.reason`: `revision_ahead`/`revision_epoch_mismatch`/`state_hash_mismatch`); для staged-overlay `state_hash_before` — хэш overlay.
- **Dry-run изоляция:** симуляция идёт на `DocumentMutator` поверх копии базового документа с локальным детерминированным ID-генератором (не расходует `IdGenerator` AppHost и не создаёт транзакцию/lease); preview рендерится pure `Compositor` (полный кадр: активный кадр контекста или первый, transparent, 1:1) и ограничен `preview.max_bytes`. `predicted_revision` = `base_revision + 1` для собственного будущего commit при изменениях, иначе `base_revision` (для `transaction_id` — `base_revision`, т.к. применение только stage-ит overlay).
- **Destructive:** `destructive_steps`/`contains_destructive` строятся по статической классификации реестра (`delete_layer`, `delete_frame`, `erase_area`, `delete_selection_content`, `remove_palette_color`); для destructive-операций внутри плана параметры должны удовлетворять действующей confirmation policy (например, `confirm:true` при `elicitation`).
- **Ошибки:** `DOCUMENT_NOT_FOUND`, `NO_ACTIVE_DOCUMENT`, `INVALID_ARGUMENT`, `LIMIT_EXCEEDED`, `UNSUPPORTED_OPERATION`, `REVISION_CONFLICT`, транзакционные ошибки, `PERMISSION_DENIED`. Rate category — общий requests/s (preview-артефакт не переводит инструмент в `Previews`).

**Пример вызова:**

```json
{
  "name": "plan_operations",
  "arguments": {
    "document_id": "doc_01J9Z3K7",
    "include_preview": true,
    "operations": [
      { "op": "draw_rectangle", "params": { "rect": { "x": 8, "y": 8, "width": 24, "height": 16 }, "filled": true, "color": { "hex": "#B13E53FF" } } }
    ]
  }
}
```

---

### 11.3. `get_history`

**Группа:** History (дополнительный) · **Аннотации:** `readOnlyHint:true` · **Транзакция:** чтение.

**Назначение:** история документа: состояние Undo/Redo и страница записей вдоль текущей ветки (от текущей к более старым) с метками, origin, ревизиями и признаками.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 50 },
    "cursor": { "type": "string", "maxLength": 1024, "description": "Курсор следующей страницы из предыдущего ответа." }
  }
}
```

**Ответ (`data`):** `{document_id, revision, state: {current_entry_id: string|null, can_undo: boolean, can_redo: boolean, redo_entry_id?: string, undo_depth: integer, is_modified: boolean, history_truncated: boolean}, entries: [{id: "undo_...", parent_id: string|null, label: string, origin: {kind: "ui"|"mcp"|"import"|"system"|"recovery", principal_id?: string, agent?: {name, version, client_name?}, task_id?: string, transaction_id?: string, correlation_id?: string}, revision_after: integer, created_at: string, affects_content: boolean, contains_pixel_changes: boolean, memory_bytes?: integer, current: boolean, has_redo_branch: boolean}], next_cursor?: string, warnings: Warnings}`.

**Ошибки:** `DOCUMENT_NOT_FOUND`, `NO_ACTIVE_DOCUMENT`, `INVALID_ARGUMENT` (курсор), `CONFLICT` (устаревший курсор: изменился `current_entry_id`; `details.reason="cursor_stale"` — перечитайте историю без курсора), `PERMISSION_DENIED`, `RATE_LIMITED`.

**Ограничения и условия:**

- `state.current_entry_id = null` означает начальное состояние (записей нет или все отменены до initial); `undo_depth` — число записей от текущего узла до корня ветки (доступных Undo); `can_redo` — есть ли дочерняя запись; `redo_entry_id` — какую запись выберет `redo` без `entry_id` (предпочтительная ветка); `history_truncated` — были ли вытеснены старые записи (компактизация/лимит памяти).
- `entries` — от текущей записи к более старым по `parent_id` (текущая — первая, `current:true`, если `current_entry_id != null`); в `entries` попадают только записи текущей ветки (предки `currentEntryId`); записи других веток не перечисляются, но их наличие отражено в `has_redo_branch` у соответствующего узла (ветка доступна через `redo`/`redo(entry_id)`).
- Курсор привязан к `current_entry_id` и последней позиции; при изменении указателя (commit/undo/redo) устаревший курсор → `CONFLICT`.
- `origin.principal_id` может быть сокращён/псевдонимизирован для чужих принципалов (политика); `agent` — имя/версия клиента; `memory_bytes` может отсутствовать (политика).
- После закрытия/повторного открытия документа история пуста (`current_entry_id:null`, `entries:[]`).

**Пример вызова:**

```json
{ "name": "get_history", "arguments": { "document_id": "doc_01J9Z3K7", "limit": 20 } }
```

---

### 11.4. `get_task_status`

**Группа:** Tasks (дополнительный) · **Аннотации:** `readOnlyHint:true` · **Транзакция:** чтение.

**Назначение:** статус фоновой задачи (принятой через `background=true`, Task-capable экспорт/импорт или `CreateTaskResult`): прогресс, результат или ошибка; для клиентов без MCP Tasks extension и для единообразия.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["task_id"],
  "properties": {
    "task_id": { "$ref": "#/$defs/TaskId" },
    "include_result": { "type": "boolean", "default": true, "description": "Включать полный result/error по завершении." }
  }
}
```

**Ответ (`data`):** `{task_id, kind: "apply_operations"|"transaction"|"import"|"export"|"save"|"recovery"|"composite", label?: string, status: "queued"|"running"|"input_required"|"completed"|"failed"|"cancelled", created_at: string, started_at?: string, finished_at?: string, progress?: {current: integer, total?: integer, message?: string}, document_ids: DocumentId[], history_entry_ids?: string[], artifacts?: [{artifact_id, name?, media_type, bytes}], result?: object (при include_result=true и status=completed), error?: {code: string, message: string, details?: object, retryable?: boolean} (при include_result=true и status=failed), cancellable: boolean, ttl_ms?: integer, expires_at?: string, warnings: Warnings}`.

**Ошибки:** `TASK_NOT_FOUND` (`details.task_id`; включает истёкшие/чужие без раскрытия), `PERMISSION_DENIED` (чужая задача — политика: `TASK_NOT_FOUND` без раскрытия деталей), `INVALID_ARGUMENT`, `RATE_LIMITED`.

**Ограничения и условия:**

- Задача видима только владельцу (principal’у, создавшему её) или администратору; для остальных — `TASK_NOT_FOUND`.
- `queued`/`running` (TaskManager) соответствуют `working` в MCP Tasks extension; `input_required` — задача ждёт ввода (например, подтверждения перезаписи в фоновом экспорте); `completed`/`failed`/`cancelled` — терминальные.
- `result` для `apply_operations` — `{results, revision, undo_entry_id?, completed, failed_count, atomic}`; для экспорта — `data` соответствующего `export_*` (включая `output(s)`); для `open_document`/`save_document` — `data` соответствующего инструмента. `error` — структурированная ошибка (для TaskManager: `{code, message, details?, retryable?}`; в MCP Tasks `failed.error` — JSON-RPC error object с `data`, содержащим эти поля).
- TTL записи задачи после завершения — политика; после истечения `TASK_NOT_FOUND`. Прогресс может обновляться с ограничением частоты; `current/total` — целые (например, кадры/операции).
- `cancellable` = `true` для `queued`/`running`/`input_required`, `false` для терминальных.

**Пример вызова:**

```json
{ "name": "get_task_status", "arguments": { "task_id": "task_01J9Z7T2", "include_result": true } }
```

---

### 11.5. `cancel_task`

**Группа:** Tasks (дополнительный) · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false`, `idempotentHint:true` · **Транзакция:** не документная (кооперативная отмена задачи).

**Назначение:** запросить отмену выполняющейся/ожидающей задачи. Отмена кооперативная: незавершённые шаги прекращаются, незакоммиченная транзакция задачи откатывается; уже закоммиченные изменения и записи Undo сохраняются (их можно отменить обычным `undo`).

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["task_id"],
  "properties": {
    "task_id": { "$ref": "#/$defs/TaskId" },
    "reason": { "type": "string", "minLength": 1, "maxLength": 256 }
  }
}
```

**Ответ (`data`):** `{task_id, cancel_requested: true, status: "queued"|"running"|"input_required"|"cancelled"}` (фактический переход в `cancelled` — через `get_task_status`/`tasks/get`/`notifications/tasks`; `status` в ответе — текущий статус на момент запроса, либо `cancelled`, если отмена применена немедленно).

**Ошибки:** `TASK_NOT_FOUND`, `TASK_NOT_CANCELLABLE` (задача уже в терминальном статусе `completed`/`failed`/`cancelled`; `retryable:false`, `details.status`), `PERMISSION_DENIED`, `INVALID_ARGUMENT` (`reason`), `RATE_LIMITED`.

**Ограничения и условия:**

- Отмена не является Undo: если задача успела закоммитить транзакцию до отмены, commit остаётся; `cancel_task` не откатывает закоммиченное.
- Если задача в состоянии `input_required` (ожидает подтверждения/ввода), отмена переводит её в `cancelled` и освобождает незакоммиченные ресурсы.
- Повторный вызов для уже отменённой задачи → `TASK_NOT_CANCELLABLE` (`details.status="cancelled"`); для совместимости с клиентами, ожидающими идемпотентность, допускается политика `idempotentCancel=true` (тогда возвращается успех с `status:"cancelled"` вместо ошибки). `[Р]`
- Для attached-режима отмена задачи, запущенной другим principal’ом (например, пользователем в UI), недоступна агенту (`PERMISSION_DENIED`/`TASK_NOT_FOUND`).

**Пример вызова:**

```json
{ "name": "cancel_task", "arguments": { "task_id": "task_01J9Z7T2", "reason": "User requested stop" } }
```

---

## 12. Сводные правила и трассируемость к ТЗ

### 12.1. Трассируемость каталога к ТЗ

| Требование ТЗ (раздел 10.2) | Реализация в каталоге |
|---|---|
| Document Tools (6) | §3.1–3.6: `create_document`, `open_document`, `close_document`, `save_document`, `get_document_info`, `get_document_structure` |
| Layer Tools (8) | §3.7–3.14: `create_layer`, `delete_layer`, `rename_layer`, `move_layer`, `set_layer_visibility`, `set_layer_opacity`, `set_layer_blend_mode`, `get_layers` |
| Drawing Tools (9) | §4: `draw_pixel`, `draw_line`, `draw_rectangle`, `draw_ellipse`, `fill_area`, `erase_area`, `draw_polygon`, `get_pixel`, `sample_color` |
| Selection Tools (5) | §5: `create_selection`, `clear_selection`, `invert_selection`, `move_selection`, `delete_selection_content` |
| Animation Tools (7) | §6: `create_frame`, `delete_frame`, `duplicate_frame`, `set_frame_duration`, `create_animation_tag`, `get_timeline`, `get_animation_info` |
| Palette Tools (6) | §7: `create_palette`, `add_palette_color`, `remove_palette_color`, `set_foreground_color`, `set_background_color`, `get_palette` |
| History Tools (5) | §8: `undo`, `redo`, `begin_transaction`, `commit_transaction`, `rollback_transaction` |
| Export Tools (5) | §9: `export_png`, `export_gif`, `export_spritesheet`, `export_json_metadata`, `export_ase` |
| Inspection Tools (5; `get_pixel` дублируется) | §10.1–10.4 + §4.8 (`get_pixel`): `get_canvas_info`, `get_layer_info`, `get_frame_info`, `get_pixel`, `get_document_preview` |
| Пагинация/ограничение результатов | §1.7, §3.6 (`get_document_structure`), §3.14 (`get_layers`), §6.6 (`get_timeline`), §7.6 (`get_palette`), §10.2 (`get_layer_info`), §10.4 (preview-лимиты), §11.2 (`get_history`) |
| Массовые операции/транзакции/прогресс/отмена/промежуточный результат | §8.3–8.5, §11.1, §10.4 (staged-preview), `13` §6 (Tasks), `13` §5.4/5.6 (progress/cancel) |
| Preview (документ/слой/кадр/лист/проверка после изменений) | §10.4 (`get_document_preview`: target `document|frame|layer|region|spritesheet`, `transaction_id`) |
| Синхронизация с UI | `13` §11, `16`, `17`; в инструментах — lease-ошибки `WRITE_LEASE_HELD`/`LEASE_REVOKED`, `origin` в истории/задачах |

### 12.2. Общие ограничения (сводка)

- **Параметры вне v1.0** (не входят в схемы, передача → `INVALID_ARGUMENT`/`UNSUPPORTED_PARAMETER`): `corner_radius`, `rotation` (фигуры), `feather`/`anti_alias` (выделение), `gradient`, `edit_linked`, `subtags`, `split_layers`, `split_tags`, `merge_duplicates`, `trim_by_grid`, `from_tilesets`, `filename_format`, `remap_pixels`/`map_to_palette` (P1), `layer_ids` в `duplicate_frame` (P1), выбор подмножества кадров в `export_ase` (P1), `color_mode`-конверсия существующего документа (P1), `sample_color.channel` кроме RGBA (P1), `draw_polyline` как MCP-инструмент (только API-примитив в `apply_operations`).
- **Несколько операций за один вызов** без явной транзакции: только `apply_operations`; остальные инструменты = одна операция.
- **Все 63 инструмента** доступны в `tools/list` (с учётом scopes principal’а); read-only principal получает только читающие/preview/экспорт (если разрешён экспорт) инструменты.
- **Лимиты по умолчанию** (политики, настраиваемые; не perf-обещания): preview 1024×1024 / 2 МиБ; onion skin ≤8 призраков; страницы 50–200; план ≤2000 операций; палитра ≤256; полигон ≤1024 точек; TTL транзакции 5 мин / max 30 мин; TTL задач — 1 ч (пример); лимиты файлов/холста/памяти/rate — конфигурация (`18_PERFORMANCE_ARCHITECTURE.md`, `16_MCP_SECURITY.md`).
- **Детерминизм:** при одинаковых аргументах, ревизии и конфигурации ответы (включая PNG-байты preview/export) детерминированы; `request_id`/временные метки — единственные варьирующиеся поля.

### 12.3. `draw_pixels`

**Группа:** Batch / Drawing (post-1.0) · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false`, `idempotentHint:false` · **Транзакция:** авто-транзакция или `transaction_id`; также допустим внутри `apply_operations`.

**Назначение:** пакетная заливка множества цветных пикселей (`pixels`) и/или горизонтальных полуинтервалов `[x0, x1)` (`runs`) за одну правку cel: один `PixelContentDelta`, без тысяч отдельных вызовов и без перерасхода staging-бюджета. Цвет задаётся `#RRGGBB`/`#RRGGBBAA` строкой или объектом `ColorValue`. `runs` обрезаются по холсту; `pixels` обязаны быть внутри холста; до 65536 записей в каждом массиве. Должен быть непуст `pixels` или `runs`.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "pixels": { "type": "array", "items": { "type": "object" } },
    "runs": { "type": "array", "items": { "type": "object" } },
    "opacity": { "type": "integer" },
    "ink": { "type": "string" },
    "clip_to_selection": { "type": "boolean", "default": true },
    "layer_id": { "$ref": "#/$defs/LayerId" },
    "frame_id": { "$ref": "#/$defs/FrameId" },
    "frame_index": { "type": "integer", "minimum": 0 },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, revision, undo_entry_id, changed {layer_id, frame_id, content_id, dirty_region, pixels_changed}, no_change, pixels_applied, warnings}`.

### 12.4. `import_image`

**Группа:** Document / File (post-1.0) · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false`, `idempotentHint:false` · **Транзакция:** авто-транзакция или `transaction_id`; также допустим внутри `apply_operations`.

**Назначение:** импорт PNG из workspace root в существующий слой/кадр документа: `mode="replace"` заменяет содержимое целевого cel (с размещением `x,y`), `mode="overlay"` накладывает непрозрачные пиксели на существующий cel. JPEG/WebP/GIF не декодируются — их нужно предварительно конвертировать в PNG. Цвета конвертируются в цветовой режим документа (RGBA/Grayscale/Indexed с ближайшим индексом активной палитры). Фон-слой не допускается целью.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id", "path"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "path": { "type": "string", "minLength": 1, "maxLength": 1024 },
    "root_id": { "type": "string", "minLength": 1, "maxLength": 64 },
    "layer_id": { "$ref": "#/$defs/LayerId" },
    "frame_id": { "$ref": "#/$defs/FrameId" },
    "frame_index": { "type": "integer", "minimum": 0 },
    "x": { "type": "integer", "default": 0 },
    "y": { "type": "integer", "default": 0 },
    "mode": { "type": "string", "enum": ["replace", "overlay"], "default": "replace" },
    "clip_to_selection": { "type": "boolean", "default": true },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, revision, undo_entry_id, layer_id, frame_id, path, format:"png", width, height, x, y, mode, changed {layer_id, frame_id, content_id, dirty_region, pixels_changed}, no_change, warnings}`.

### 12.5. `outline_region`

**Группа:** Drawing (post-1.0) · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false`, `idempotentHint:false` · **Транзакция:** авто-транзакция или `transaction_id`; также допустим внутри `apply_operations`.

**Назначение:** автоматически нарисовать точную внешнюю обводку вокруг всех непустых пикселей целевого cel (слой/кадр) за одну правку. Заполняются только ранее пустые пиксели на расстоянии `1..thickness` px; существующие пиксели никогда не перезаписываются. `connectivity=4` (по умолчанию) даёт тонкий пиксель-арт контур без диагональных утолщений, `connectivity=8` включает диагональные углы. Инструмент предназначен для workflow «сначала единый замкнутый силуэт (например, рукав + кисть на отдельном слое), затем автообводка 1 px» вместо ручного построения увеличенных casing-полигонов. `color` — объект `ColorValue` (hex/rgba/palette_index).

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id", "color"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "color": { "$ref": "#/$defs/ColorValue" },
    "thickness": { "type": "integer", "minimum": 1, "maximum": 8, "default": 1 },
    "connectivity": { "type": "integer", "enum": [4, 8], "default": 4 },
    "opacity": { "type": "integer", "minimum": 0, "maximum": 255, "default": 255 },
    "ink": { "$ref": "#/$defs/Ink" },
    "clip_to_selection": { "type": "boolean", "default": true },
    "layer_id": { "$ref": "#/$defs/LayerId" },
    "frame_id": { "$ref": "#/$defs/FrameId" },
    "frame_index": { "type": "integer", "minimum": 0 },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, revision, undo_entry_id, changed {layer_id, frame_id, content_id, dirty_region, pixels_changed}, no_change, color_used, warnings}`.

**Ошибки:** общие для мутирующих инструментов + `LAYER_NOT_FOUND`, `FRAME_NOT_FOUND`, `LAYER_LOCKED`, `CONFLICT`, `INVALID_COLOR`, `COLOR_MISMATCH`, `UNSUPPORTED_COLOR_MODE`, `INVALID_ARGUMENT` (`thickness` вне 1..8, `connectivity` не 4/8), `LIMIT_EXCEEDED` (размер/память/время).

**Ограничения и условия:** пустой cel → `no_change:true`; повторный вызов с теми же параметрами обычно `no_change:true`, так как обводка уже непустая; фон-слой не перезаписывается (его пиксели уже непустые); результат зависит от всех непустых пикселей cel, поэтому конечности/детали для отдельной обводки стоит держать на отдельном слое.

**Пример вызова:**

```json
{ "name": "outline_region", "arguments": { "document_id": "doc_01J9Z3K7", "layer_id": "lyr_arm", "frame_index": 2, "color": { "hex": "#16131CFF" }, "thickness": 1, "connectivity": 4 } }
```

### 12.6. `transform_region`

**Группа:** Transform (post-1.0) · **Аннотации:** `readOnlyHint:false`, `destructiveHint:false`, `idempotentHint:false` · **Транзакция:** авто-транзакция или `transaction_id`; также допустим внутри `apply_operations`.

**Назначение:** перенос, копирование, отражение и поворот на 90° прямоугольного участка пикселей внутри одного или между разными слоями/кадрами за одну правку. Снимок `rect` читается до изменений, затем поворачивается по часовой стрелке на `angle` вокруг центра области (90/270 меняют ширину и высоту), после чего применяются `flip_horizontal`/`flip_vertical`, смещение `dx`/`dy` и запись непрозрачных пикселей в приёмник (по умолчанию совпадает с источником). `erase_source=true` сначала очищает исходный прямоугольник (истинный перенос). Приёмник-фон-слой запрещён; запись и очистка обрезаются холстом и выделением. Инструмент позволяет переиспользовать готовую руку/кисть/деталь между кадрами без перерисовки координат.

**Input schema:**

```json
{
  "type": "object", "additionalProperties": false,
  "required": ["document_id", "rect"],
  "properties": {
    "document_id": { "$ref": "#/$defs/DocumentId" },
    "rect": { "$ref": "#/$defs/Rect" },
    "dx": { "type": "integer", "minimum": -1000000, "maximum": 1000000, "default": 0 },
    "dy": { "type": "integer", "minimum": -1000000, "maximum": 1000000, "default": 0 },
    "angle": { "type": "integer", "enum": [0, 90, 180, 270], "default": 0 },
    "flip_horizontal": { "type": "boolean", "default": false },
    "flip_vertical": { "type": "boolean", "default": false },
    "erase_source": { "type": "boolean", "default": false },
    "clip_to_selection": { "type": "boolean", "default": true },
    "layer_id": { "$ref": "#/$defs/LayerId" },
    "frame_id": { "$ref": "#/$defs/FrameId" },
    "frame_index": { "type": "integer", "minimum": 0 },
    "dest_layer_id": { "$ref": "#/$defs/LayerId" },
    "dest_frame_id": { "$ref": "#/$defs/FrameId" },
    "dest_frame_index": { "type": "integer", "minimum": 0 },
    "transaction_id": { "$ref": "#/$defs/TransactionId" },
    "expected_revision": { "type": "integer", "minimum": 1 },
    "idempotency_key": { "$ref": "#/$defs/IdempotencyKey" },
    "context_id": { "$ref": "#/$defs/ContextId" }
  }
}
```

**Ответ (`data`):** `{document_id, revision, undo_entry_id, changed {layer_id, frame_id, content_id, dirty_region, pixels_changed}, source_changed (объект changed или null), no_change, pixels_transformed, warnings}`. При совпадении источника и приёмника `changed` учитывает и очистку, и запись; `source_changed` равен `null`. При разных целях и `erase_source=true` `source_changed` описывает очистку исходного cel.

**Ошибки:** общие для мутирующих инструментов + `LAYER_NOT_FOUND`, `FRAME_NOT_FOUND`, `LAYER_LOCKED`, `CONFLICT` (группа/фон/скрытый слой), `INVALID_COORDINATES`, `INVALID_ARGUMENT` (`angle` не 0/90/180/270, `dest_frame_id` и `dest_frame_index` одновременно), `LIMIT_EXCEEDED`.

**Ограничения и условия:** пустой источник/область вне холста или всё вышло за холст/выделение → `no_change:true` (при `erase_source=true` исходный прямоугольник всё равно очищается в пределах выделения/холста); прозрачные пиксели источника не перезаписывают приёмник; порядок преобразований: поворот → отражения → смещение.

**Пример вызова:**

```json
{ "name": "transform_region", "arguments": { "document_id": "doc_01J9Z3K7", "layer_id": "lyr_arm", "frame_index": 0, "rect": { "x": 96, "y": 40, "width": 20, "height": 12 }, "dest_frame_index": 1, "dx": 2, "dy": -3, "flip_horizontal": true } }
```

---

## 13. Связанные документы и ADR

- Протокол, транспорты, ошибки, MRTR, Tasks, подписки — `13_MCP_ARCHITECTURE.md`.
- Ресурсы, URI-шаблоны, уведомления, промпты — `15_MCP_RESOURCES_PROMPTS.md`.
- Безопасность, scopes, подтверждения, лимиты, аудит — `16_MCP_SECURITY.md`.
- Семантика операций API — `12_APPLICATION_API.md`; инструменты/геометрия — `07_TOOL_ENGINE.md`; история/транзакции — `09_HISTORY_ENGINE.md`; рендер/preview — `05_RENDERING_ENGINE.md`.
- ADR-0010 (MCP), ADR-0011 (UI/MCP), ADR-0012 (Tool Engine), ADR-0015 (preview).

