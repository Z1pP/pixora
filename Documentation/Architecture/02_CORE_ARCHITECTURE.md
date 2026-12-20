# 02. Архитектура ядра Pixora Core

**Связанные документы:** `03`–`11` (подсистемы), `diagrams/core_architecture.mmd`, ADR-0004…0008, ADR-0012…0014.

---

## 1. Назначение и границы ядра

`Pixora Core` — headless-библиотека (набор модулей), не зависящая от UI, MCP, JSON-RPC, HTTP, ОС-окон и конкретной ФС. Она предоставляет доменные операции над документом, пикселями, рендером, историей, цветом и форматами. Ядро не знает о «пользователе», «агенте» или «сессии»: эти понятия живут в Application-слое, который вызывает Core с явным контекстом выполнения (`ExecutionContext`: транзакция/оверлей, principal/audit-метаданные только для передачи в события, лимиты, отмена).

**Ядро НЕ делает:**
- не открывает окна и не читает ввод с устройств;
- не парсит MCP/JSON-RPC и не управляет MCP-соединениями;
- не проверяет scopes/права (это Application/Policy), но обеспечивает инварианты и безопасные пределы;
- не работает с сетевыми ресурсами;
- не зависит от формата `.pixora`/ASE внутри доменных моделей (форматы — внешние адаптеры).

---

## 2. Состав ядра и правила зависимостей

### 2.1. Модули

| Модуль | Основные типы | Зависит от |
|---|---|---|
| `core/model` | `Document`, `Sprite`, `CanvasSpec`, `Layer`, `Frame`, `Cel`, `Tag`, `PaletteSet`, IDs | `core/geometry`, `core/color` (типы) |
| `core/pixel` | `PixelBuffer`, `Tile`, `TileRef`, `PixelDraft`, `PixelView`, `TileDeltaSet`, `Region`, `BitMask` | `core/geometry` |
| `core/color` | `ColorValue`, `ColorSpace`, `Palette`, `PaletteEntry`, `ColorMapper`, `Gradient` | — |
| `core/document` | `DocumentStore`, `DocumentMutator`, `DocumentSnapshot`, `Selection`, `Revision` | `core/model`, `core/pixel`, `core/history` (порт) |
| `core/history` | `Transaction`, `Change`, `HistoryEntry`, `HistoryTree`, `Checkpoint`, `MemoryPolicy` | `core/pixel`, абстракции `Command`/`Change` |
| `core/render` | `Compositor`, `RenderPlan`, `BlendKernel`, `SceneTileCache`, `OnionSkinRenderer`, `Surface` | `core/model` (read), `core/pixel`, `core/color` |
| `core/tools` | `ToolRegistry`, `ToolDescriptor`, `ToolSession`, `ToolContext`, `ToolRunner`, встроенные инструменты | `core/model` (read), `core/pixel`, `core/history` (ChangeSet), `core/color` |
| `core/anim` | `PlaybackPlanner`, `PlaybackSession`, `Clock`, `FrameNavigator`, `OnionSkinOptions` | `core/model` (read), `core/render` (через порт `FrameRenderer`) |
| `core/formats` | `FormatRegistry`, `FormatReader`, `FormatWriter`, `ImportResult`, `ExportResult`, `MigrationRegistry` | `core/model`, `core/pixel`, `core/color`, `core/history` (импорт как ChangeSet) |
| `core/util` | `Result`, `ErrorCode`, `ID generator`, `Clock`, `Compression` порты, `ByteSource/ByteSink` | — |

### 2.2. Правила зависимостей

```
            ┌───────────────────────────── core/tools ─────────────────────────────┐
            │                                                                    │
core/anim ──┼──► core/render ──► core/model ──► core/pixel ──► core/geometry     │
            │                      ▲   │                 ▲                        │
core/formats┼──► core/model         │   └──► core/color │                        │
            │                      │                     │                        │
core/history┼──► (Change interface, PixelBuffer refs) ───┘                        │
            └────────────────────────────────────────────────────────────────────┘
core/document ──► core/model, core/pixel, core/history (порт)
```

- Зависимости направлены **сверху вниз**: `tools/anim/formats/document` → `render/model/pixel/color/history` → `geometry/util`.
- `core/render`, `core/anim` только читают модель; они не мутируют документ.
- `core/history` не знает конкретных доменных команд: он работает с `Change` (интерфейс) и `PixelDelta`; конкретные `Change` реализуются в `core/document`/`core/tools`/`core/model` (инверсия зависимостей).
- `core/tools` не знает о UI и рендере экрана: предпросмотр инструмента — это `ToolPreview` (данные), который UI/Compositor накладывает отдельно.
- `core/formats` не вызывает Application API; он строит `ImportPlan`/`ChangeSet` для документа или читает `DocumentSnapshot`.
- Циклы запрещены; проверяются архитектурными тестами.

---

## 3. Ключевые контракты ядра

### 3.1. `DocumentSnapshot` / `DocumentReadView`

Неизменяемый снимок закоммиченной ревизии документа. Содержит `documentId`, `revision`, доступ к `SpriteSnapshot` (canvas, дерево слоёв, кадры, теги, палитры, cel’ы) и read-only представления `PixelBuffer`. Используется рендером, запросами, превью, экспортом и другими читателями. Снимок живёт, пока на него есть ссылки; старые версии разделяют тайлы через CoW. `[Р]`

### 3.2. `TransactionScope` (staging overlay)

- **`ReadView`** = `baseSnapshot` + overlay изменённых сущностей/пиксельных буферов + `ChangeSet` (журнал изменений).
- **`WriteView`** = методы изменения через команды (`ChangeBuilder`): изменение пикселей (через `PixelDraft`), структура/свойства (через `Command`), палитра, выделение.
- **Изоляция:** запись идёт только в overlay; mainline не меняется до commit. Чтение через `WriteView` видит overlay (read-your-writes). Другие читатели mainline не видят staging.
- **Commit:** `DocumentMutator.commit(tx)` проверяет базовую ревизию, применяет `ChangeSet` к mainline, создаёт `HistoryEntry`, увеличивает `revision` и возвращает `CommitResult`. `rollback` освобождает overlay и lease (lease — на уровне Application).
- **Ошибка:** любая команда/инструмент могут вернуть `CoreError`; транзакция помечается failed; commit запрещён; rollback обязателен.

### 3.3. `Change` (единица обратимого изменения)

`Change` — типизированная запись с методами/семантикой `apply(mainline)`, `revert(mainline)`, `memorySize()`, `affected()`. В v1.0 используются два семейства:

1. **PixelDelta** — для `ContentId`: набор `TileDelta`/`RegionDelta`, создающий новый `PixelBuffer` (или `ContentVersion`) из базового; `apply` заменяет `contentId` в целях, `revert` возвращает старый `contentId`. Так как буферы неизменяемы, откат — O(1) по ссылкам.
2. **Command** — структурные/свойственные изменения (`AddLayer`, `RemoveLayer`, `MoveLayer`, `SetLayerProperty`, `SetCel`, `RemoveCel`, `AddFrame`, `RemoveFrame`, `ReorderFrames`, `SetFrameDuration`, `AddTag`, `UpdateTag`, `RemoveTag`, `SetPalette`, `SetSelection`, `SetCanvasSize`, …). Каждая команда хранит только данные, нужные для обращения (старые/новые значения, ID, позиции, содержимое).

Команды **не мутируют mainline напрямую** во время staging; `apply` вызывается при commit, `revert` — при undo. Для preview/чтения внутри транзакции используется overlay, а не «полуприменённые» команды. `[Р]` (ADR-0005, ADR-0006)

### 3.4. `CoreError`

```
CoreError {
  code: ErrorCode,            // машинный код (общий для API/MCP)
  message: string,            // человекочитаемое объяснение
  details?: object,           // контекст (id, координаты, лимит, index операции)
  retryable: boolean
}
```

Доменные коды (примеры): `INVALID_ARGUMENT`, `OUT_OF_BOUNDS`, `NOT_FOUND`, `CONFLICT`, `REVISION_CONFLICT`, `IMMUTABLE`, `LIMIT_EXCEEDED`, `UNSUPPORTED_COLOR_MODE`, `INVALID_PALETTE`, `GRAPH_CYCLE`, `CORRUPT_STATE`, `CANCELLED`. Application-слой добавляет `PERMISSION_DENIED`, `WRITE_LEASE_HELD`, `TRANSACTION_EXPIRED`, `TRANSACTION_NOT_OWNER`, `LEASE_REVOKED`, `NEEDS_CONFIRMATION`, `FORMAT_UNSUPPORTED`, `FORMAT_CORRUPT`, `EXPORT_FAILED`. `[Р]`

---

## 4. Жизненный цикл операции

### 4.1. Одиночная операция (авто-транзакция)

```
Application.call(op, args)
  1. Validate schema (adapter/API)
  2. Authorize principal + scopes + workspace roots
  3. TransactionManager.beginAuto(docId, principal)  // lease + base revision
  4. Core service executes operation into staging WriteView
  5. TransactionManager.commit:
       - validate lease/base revision
       - DocumentMutator.apply(ChangeSet) → revision+1
       - HistoryEngine.append(...) → undoEntryId
       - invalidate render caches (dirty regions/versions)
       - EventBus.publish(DocumentCommitted...)
  6. Return OperationResult { document_id, revision, undo_entry_id?, changes, warnings }
```

При ошибке на шагах 4–5: rollback, lease освобождается, mainline не меняется, ошибка возвращается в едином формате.

### 4.2. Явная транзакция (UI-жест, MCP `begin_transaction`, batch)

- `begin_transaction(document_id, label?, ttl_ms?, expected_revision?)` → `transaction_id`, `base_revision`, `expires_at`.
- Операции с `transaction_id` выполняются в том же overlay; `expected_revision` проверяется при первом использовании/каждом вызове (опционально).
- `commit_transaction` → атомарный commit + одна запись Undo; `rollback_transaction` → отмена.
- Один документ — один активный писатель; lease истёк → `TRANSACTION_EXPIRED`; lease отозван → `LEASE_REVOKED`.
- Время жизни и лимиты (число команд, объём памяти staging) контролируются TransactionManager и MemoryPolicy.

### 4.3. Долгая задача (`Task`)

`TaskManager` управляет асинхронными операциями: `execute_plan` (массовые операции), импорт больших файлов, экспорт, восстановление. Задача может:

- создать одну staging-транзакцию и коммитить её в конце (атомарный план);
- выполнять несколько независимых транзакций (пакетный экспорт, серия документов);
- сообщать прогресс (`TaskProgress`), поддерживать отмену, хранить `TaskJournal`.

MCP Tasks extension и `notifications/progress` — адаптеры к этому же TaskManager.

---

## 5. Контекст выполнения и детерминизм

- Все генераторы ID/времени передаются через порты (`IdGenerator`, `Clock`) — тесты используют детерминированные реализации.
- `ToolEngine`, `PlaybackPlanner`, `Compositor` — детерминированные функции от входа (без скрытого глобального состояния).
- Порядок обхода слоёв, blend-формулы и округления зафиксированы в `05`/`10` и проверяются golden-тестами.
- Параллельные вычисления (например, сборка тайлов) не влияют на результат: каждый тайл вычисляется независимо, порядок событий/коммитов сериализуется Application-слоем.

---

## 6. Память и владение в ядре

| Данные | Владелец | Разделение |
|---|---|---|
| `PixelBuffer`/`Tile` | `ContentStore` (ref-counted) | Неизменяемые тайлы разделяются версиями/историей/кэшами |
| `DocumentSnapshot` | `DocumentStore` + читатели | CoW-корни; старые снимки живут, пока нужны |
| `Change`/`HistoryEntry` | `HistoryEngine` | Ссылки на старые/новые `ContentId`; память учитывается |
| `SceneTileCache` | `CompositorCache` | LRU + версии; не влияет на корректность |
| `ToolPreview` | `ToolSession`/Application | Эфемерный, не попадает в документ |
| `ImportPlan` | `FileFormatEngine` | Временный; после commit создаёт документ/изменения |

Политики бюджета памяти описаны в `04_PIXEL_ENGINE.md`, `09_HISTORY_ENGINE.md`, `18_PERFORMANCE_ARCHITECTURE.md`.

---

## 7. Ошибки, лимиты и инварианты

**Инварианты документа (проверяются DocumentCore/DocumentMutator):**
1. `width,height > 0`; `1 <= duration_ms <= 65535`; `frame_count >= 1`.
2. Каждый `Cel` ссылается на существующие `layerId` (тип image/tilemap, не group), `frameId` и `contentId`; `ContentId` имеет формат, совместимый с цветовым режимом документа.
3. Дерево слоёв — ациклическое; `parentId` группы существует; порядок детей — уникальные целые; фон (если есть) — только нижний слой корня, не movable, не group.
4. Тег: `startFrameId/endFrameId` — существующие кадры, позиция start <= end; имя непустое; направление/повтор валидны.
5. Палитра: для Indexed — 1..256 записей, `transparent_index` валиден; палитра не мутируется на месте (новый объект через Change).
6. `revision` увеличивается ровно на 1 за коммит с изменениями; номера коммитов идут строго возрастающе.
7. Selection mask всегда в координатах холста; пересечение с холстом клиппится.

**Лимиты (политики, настраиваемые):** размеры холста, число слоёв/кадров, размер staging-транзакции, число операций плана, размер импортируемого файла, размеры preview, память кэшей/истории. При превышении — `LIMIT_EXCEEDED` до выполнения разрушительной части.

---

## 8. Версионирование внутренних контрактов

- DTO Application API и MCP-схемы версионируются (см. `12`, `13`); внутренние типы Core могут меняться без обязательств перед адаптерами.
- Сериализованные данные (`.pixora`, метаданные) имеют явную версию формата и механизм миграций (`11`).
- События содержат `schemaVersion`; подписчики игнорируют неизвестные поля (forward-compatible).

---

## 9. Связанные ADR

ADR-0001…0008 (пиксели, тайлы, CoW, документ, транзакции, Undo, рендер-кэш, формат), ADR-0012 (инструменты), ADR-0013 (цвет), ADR-0014 (clipping/группы).
