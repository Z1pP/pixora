# 09. History Engine: транзакции, Undo/Redo, checkpoints и AI-задачи

**Диаграмма:** `diagrams/undo_redo.mmd`. **ADR:** 0005 (транзакции и lease), 0006 (история, дельты, checkpoints), 0003 (CoW). **Связанные документы:** `02_CORE_ARCHITECTURE.md`, `03_DOCUMENT_MODEL.md`, `04_PIXEL_ENGINE.md`, `11_FILE_FORMAT_ENGINE.md`, `12_APPLICATION_API.md`, `14_MCP_TOOLS_SPECIFICATION.md`.

---

## 1. Назначение и границы

History Engine отвечает за **обратимость изменений документа**: журнал изменений (дельты и структурные команды), дерево записей, операции Undo/Redo, checkpoints, учёт и ограничение памяти истории, восстановление после сбоя и журнал AI-задач (`TaskJournal`).

Что входит:

- модель `Change` (пиксельные дельты и структурные команды) и `ChangeSet`;
- `TransactionScope` — staging-слой поверх базовой ревизии, в котором работают все мутации;
- `HistoryTree` — дерево записей, указатель текущего состояния, ветвление;
- `UndoRedoService` — применение обратных/прямых изменений;
- `CheckpointStore`, `HistoryMemoryPolicy` — снимки, бюджеты, компактизация;
- `TaskJournal` — журнал задач/операций (для AI Activity, восстановления и отчётности).

Что **не входит** в History Engine:

- выдача и отзыв write-lease, TTL транзакций, идемпотентность вызовов — это `TransactionManager` уровня Application (`12_APPLICATION_API.md`, ADR-0005); History Engine получает уже подготовленный `TransactionScope` и фиксирует `HistoryEntry`;
- сериализация документа в `.pixora` (`11_FILE_FORMAT_ENGINE.md`);
- аудит безопасности и политика доступа (`16_MCP_SECURITY.md`).

**Ключевой принцип:** любое изменение закоммиченного состояния документа происходит только через `commit` транзакции. Один `commit` с изменениями = ровно одна ревизия (`revision + 1`) = ровно одна запись истории (`HistoryEntry`), если только это не служебная операция `undo`/`redo` (она тоже увеличивает ревизию и публикует события, но перемещает указатель по существующим записям, а не создаёт новую запись). `[Р]`

---

## 2. Модель изменений

### 2.1. Иерархия `Change`

```
Change = PixelContentDelta | StructuralCommand

ChangeSet {
  changes: Change[]                 // в порядке применения
  dirty: DirtySummary               // регионы/сущности для инвалидации и событий
  summary: ChangeSummary            // что изменилось (для label/аудита/UI)
  affectsContent: bool              // пиксели или структура/свойства (не только selection)
  noOp: bool
}
```

| Семейство | Примеры | Что хранит | Стоимость отката |
|---|---|---|---|
| **PixelContentDelta** | результат `PixelDraft.finish()` | `contentId` (новый контент), `baseContentId`, `tileDeltaSet` (old/new `TileRef`) для учёта/сериализации, `dirtyRegion`, `format,width,height` | O(1): замена ссылки `contentId` в cel’ах (`SetCelContent` — часть той же записи) |
| **StructuralCommand** | `AddLayer`, `RemoveLayer`, `MoveLayer`, `RenameLayer`, `SetLayerProperty`, `AddFrame`, `RemoveFrame`, `ReorderFrames`, `SetFrameDuration`, `AddCel`, `RemoveCel`, `SetCelContent`, `SetCelPlacement`, `AddTag`, `UpdateTag`, `RemoveTag`, `SetPalette`, `UpdatePalette`, `SetSelection`, `SetCanvasSize*`, `SetColorMode*`, … | данные для `apply` и `revert`: старые и новые значения, ID, позиции, сохраняемые поддеревья | O(1)…O(k) по числу затронутых узлов, без копирования пикселей |

`*` `SetCanvasSize` и `SetColorMode` в v1.0 доступны только как часть импорта/создания документа; операции изменения размера/режима — P1 (`21_DEVELOPMENT_ROADMAP.md`). В истории они представлены обычными командами.

**Требования к `Change`:**

1. `apply(state)` переводит состояние из «до» в «после», `revert(state)` — обратно; обе операции детерминированы и не зависят от внешнего состояния.
2. `Change` хранит только данные; никаких ссылок на UI, транзакции, задачи или файловые ресурсы.
3. `Change` сериализуем (для журнала восстановления и будущего экспорта истории) и имеет `memorySize()` — оценку занимаемой памяти (payload + новые тайлы, если они ещё не учтены `TileArena`).
4. Для пиксельных изменений источник истины — **иммутабельные `ContentId`**: запись ссылается на старый и новый контент, а `tileDeltaSet` описывает разницу тайлов. Это позволяет откатывать и повторять изменение заменой ссылки, не пересчитывая пиксели. `[Р]` (ADR-0006)
5. Команды, меняющие коллекции, сохраняют прежние позиции/порядок, чтобы `revert` восстанавливал точный порядок.

### 2.2. Пример: `draw_line` на linked cel’ах

1. Cel A `(lyr_1, frm_1)` и Cel B `(lyr_1, frm_2)` имеют общий `contentId = cnt_old`.
2. `draw_line` нацелен только на Cel A. `PixelDraft(base=cnt_old)` строит `cnt_new` (CoW: копируются только затронутые тайлы).
3. `ChangeSet` = `[PixelContentDelta(cnt_old → cnt_new, tiles, dirty), SetCelContent(lyr_1, frm_1, cnt_old → cnt_new)]`.
4. Cel B продолжает ссылаться на `cnt_old` — связь не «ломается» для него.
5. Undo: `revert(SetCelContent)` возвращает Cel A на `cnt_old`; `revert(PixelContentDelta)` освобождает ссылку записи на `cnt_new`. Cel B не затронут.

### 2.3. Сводка `DirtySummary`

```
DirtySummary {
  layerIds: LayerId[]
  frameIds: FrameId[]
  region?: Rect                 // объединённый регион в координатах холста
  fullFrames?: FrameId[]        // структурные/палитровые изменения
  structureChanged: bool
  paletteChanged: bool
  selectionChanged: bool
}
```

Используется для инвалидации кэша композитора (`05` §6.3), инкрементального обновления UI и событий `DocumentCommitted`.

---

## 3. Транзакция и staging overlay

### 3.1. Жизненный цикл

```
            begin (lease получен)
  ┌──────┐ ───────────────────────► ┌─────────┐  операция(и)   ┌─────────┐
  │ Idle │                          │  Open   │ ─────────────► │ Staging │
  └──────┘ ◄─────────────────────── └─────────┘ ◄───────────── └─────────┘
       ▲      rollback / expire /        │         (read-your-writes)
       │      lease revoked              │ commit (валидный ChangeSet)
       │                                 ▼
       │                            ┌─────────┐
       └─────────────────────────── │Committed│  revision+1, HistoryEntry, события
                                    └─────────┘
  Состояния ошибки: Failed (операция вернула ошибку → commit запрещён → rollback)
```

| Состояние | Описание |
|---|---|
| `Open` | Транзакция создана, lease активен, изменений ещё нет |
| `Staging` | В overlay есть незакоммиченные изменения; чтение через `WriteView` видит их, mainline — нет |
| `Failed` | Операция завершилась ошибкой; дальнейшие записи запрещены; commit невозможен; требуется rollback |
| `Committed` | Изменения атомарно применены к mainline; lease освобождён (или передан, если это часть задачи) |
| `RolledBack` | Overlay отброшен; lease освобождён; mainline не изменён |
| `Expired` / `Revoked` | TTL истёк или lease отозван (takeover); overlay отброшен; попытки использования дают `TRANSACTION_EXPIRED`/`LEASE_REVOKED` |

Терминальные состояния (`Committed`, `RolledBack`, `Expired`, `Revoked`) неизменяемы; объект транзакции после завершения хранится ограниченное время для идемпотентных ответов (см. §3.5).

### 3.2. `TransactionScope`

```
TransactionScope {
  transactionId, documentId
  baseRevision                     // ревизия mainline на момент begin
  baseSnapshot: DocumentSnapshot   // неизменяемый снимок mainline
  overlay: OverlayState            // изменённые сущности, новые ContentId, новая Selection и т.д.
  changeLog: Change[]              // накопленные Change в порядке применения
  readView(): ReadView             // baseSnapshot + overlay
  writeView(): WriteView           // команды + PixelDraft, пишущие только в overlay
  markFailed(error)
  commit(): CommitResult           // вызывается TransactionManager/DocumentMutator
  rollback()
}
```

**Правила изоляции:**

- Все чтения внутри транзакции идут через `readView()` = `baseSnapshot` + overlay (read-your-writes). Внешние читатели (Query API, preview по закоммиченной ревизии, другие транзакции) видят только mainline.
- `WriteView` принимает только `Change`/`PixelDraft`-операции; он не выдаёт mutable-объекты документа.
- Overlay хранит **дельты относительно `baseSnapshot`**: для каждого изменённого `ContentId` — актуальный `contentId` в staging; для каждого изменённого cel’а/слоя/кадра/тега/палитры/selection — текущее staged-значение. Повторные изменения одного и того же объекта в одной транзакции **схлопываются** в overlay (промежуточные `contentId` могут освобождаться, если на них нет ссылок), но в историю попадает только итоговая разница относительно `baseSnapshot`. Это делает запись Undo компактной независимо от числа вызовов агента. `[Р]`
- Overlay ограничен бюджетом (`maxStagingBytes`, `maxOperations`, `maxDurationMs` — политики). Превышение → `LIMIT_EXCEEDED`, транзакция помечается `Failed`, overlay освобождается при rollback.
- Транзакция не публикует события mainline; для UI доступны эфемерные `TransactionStaged` (прогресс/баннер) и staged preview по `transaction_id` (только владельцу lease).

**Схлопывание изменений (пример):** агент в одной транзакции вызывает `draw_pixel` 200 раз в один cel. Каждый вызов создаёт новый `contentId` от предыдущего staged-состояния; overlay заменяет staged-`contentId`. В `changeLog` попадает одна итоговая `PixelContentDelta(base = исходный contentId, new = финальный contentId)` и `SetCelContent(base → new)`. Промежуточные буферы освобождаются, если не удерживаются preview-кэшем (preview-кэш эфемерный и очищается по TTL).

### 3.3. Commit

`commit` выполняет `DocumentMutator` под эксклюзивной секцией документа (Application-слой гарантирует, что lease всё ещё у владельца и `document.revision == baseRevision`):

1. **Валидация:** транзакция не `Failed`; `changeLog` не пуст (иначе `NO_CHANGES`/no-op); инварианты документа (`02` §7) выполняются для итогового состояния; лимиты соблюдены.
2. **Применение:** изменения применяются к mainline в порядке, в котором они были записаны (с учётом схлопывания) — фактически mainline переводится в состояние overlay; создаётся новый `DocumentSnapshot` (персистентные корни: дерево слоёв, список кадров, cel’ы, палитры, selection).
3. **Ревизия:** `revision = baseRevision + 1` (строго монотонно, без пропусков для commit’ов с изменениями).
4. **История:** формируется `HistoryEntry` (см. §4) с `changes`, `dirty`, `origin`, `label`; запись добавляется в `HistoryTree` как дочерняя к текущему узлу; указатель `currentEntryId` переводится на неё. Память записи учитывается в бюджете истории.
5. **Кэши и события:** инвалидация `SceneTileCache` по `dirty`; публикация `DocumentCommitted {documentId, revision, entryId, origin, dirty, summary, transactionId?, taskId?}`; обновление `modifiedAt`, `savedState` (становится «изменён»).
6. **Фиксация журнала:** запись в журнал восстановления (если включён) — после успешного commit, до возврата ответа; ошибка записи журнала не отменяет commit, но логируется/отражается в диагностике.
7. **Освобождение lease** (если транзакция не вложена в задачу с продолжением) и очистка overlay.

**Ошибка на любом шаге 1–2** → mainline не изменяется, транзакция `Failed`/`RolledBack`, lease освобождается, возвращается `CoreError`/`ApiError`. Ошибка после шага 3 (например, сбой записи журнала) не должна оставлять половинчатое состояние: применяется политика «commit уже состоялся» (ответ успешен, предупреждение в `warnings`).

### 3.4. Rollback, TTL, takeover

- **Rollback:** overlay освобождается, все новые `ContentId`/тайлы, не попавшие в mainline/историю, возвращаются в пул; lease освобождается; публикуется `TransactionRolledBack`. Mainline и история не меняются.
- **TTL:** TransactionManager задаёт `expires_at` (по умолчанию — политика, например 5 минут для MCP; продлевается при активности до `max_lifetime`). Истёкшая транзакция автоматически откатывается; последующие вызовы с её `transaction_id` получают `TRANSACTION_EXPIRED`.
- **Takeover:** пользователь (UI) или привилегированный администратор может отозвать lease (`revoke_write_lease`). Транзакция переходит в `Revoked`, overlay отбрасывается, владелец получает `LEASE_REVOKED` (с `retryable=false`; нужно перечитать документ и начать заново). Детали — `12_APPLICATION_API.md`, `16_MCP_SECURITY.md`.
- **Разрыв соединения:** для `stdio` закрытие stdin / отмена запроса и для Streamable HTTP разрыв SSE инициируют отмену выполняющегося запроса; незавершённая явная транзакция не коммитится автоматически и откатывается по TTL (или немедленно, если адаптер знает, что владелец исчез — политика).

### 3.5. Идемпотентность

- Каждая мутирующая операция API может принимать `idempotency_key` (строка, уникальная в рамках principal+документа в окне хранения). Повторный вызов с тем же ключом и теми же параметрами возвращает сохранённый результат (включая `revision`, `undo_entry_id`, `transaction_id`), не выполняя операцию повторно. Тот же ключ с другими параметрами → `IDEMPOTENCY_CONFLICT`.
- `commit_transaction` с одним и тем же `transaction_id` после успешного commit возвращает тот же `CommitResult` (если запись о транзакции ещё хранится), а не `TRANSACTION_NOT_FOUND`.
- Хранилище идемпотентности ограничено по числу записей/TTL (политика) и очищается при закрытии документа.

---

## 4. Дерево истории

### 4.1. `HistoryEntry`

```
HistoryEntry {
  id: string                    // "undo_<n>", n монотонен в пределах документа
  parentId: string | null      // null = начальное состояние (initial)
  documentId
  revisionAfter: uint64        // ревизия, полученная этим commit'ом
  createdAt: timestamp
  label: string                // "Brush", "AI: draw character idle", "Import: hero.png", ...
  origin: {
    kind: "ui" | "mcp" | "import" | "system" | "recovery"
    principalId?: string
    agent?: { name, version, clientName? }   // для MCP/AI
    taskId?: string
    transactionId?: string
    correlationId?: string
  }
  changes: Change[]
  dirty: DirtySummary
  affectsContent: bool         // false для selection-only записей
  containsPixelChanges: bool
  memoryBytes: uint64          // учтённая память записи (payload + эксклюзивные данные)
  flags: {
    coalescible: bool          // можно ли объединять с следующей при coalescing
    checkpointBefore?: CheckpointId   // быстрый доступ к снимку перед записью
    pinned?: "saved" | "checkpoint" | "head"
  }
  summary: { toolIds?: string[], pixelCount?: int, bounds?: Rect, layers?: string[], frames?: string[] }
}
```

- **Label** формируется Application-слоем: для UI — имя инструмента/операции (локализуется в UI по `toolId`/`opKind`, хранится ключ + отображаемая строка); для MCP — `label` из `begin_transaction` или авто-описание (`AI: <agent.name>: <operation>`). Метка не влияет на семантику отката.
- **Origin** неизменяем и используется для аудита, фильтрации AI Activity и отображения в истории («AI · task …»).
- **`undo_<n>`** уникален в документе; после закрытия/повторного открытия документа из файла история не восстанавливается (в `.pixora` не сохраняется, см. `03` §7.1).

### 4.2. Структура дерева

```
HistoryTree {
  entries: Map<EntryId, HistoryEntry>
  currentEntryId: EntryId | null        // null = initial state (до первой записи)
  preferredChild: Map<EntryId, EntryId> // какую ветку выбрать при Redo
  rootIds: EntryId[]                    // записи без родителя (после компактизации/ветвления)
  checkpoints: Map<EntryId, CheckpointRef>
}
```

- Каждая новая запись добавляется как ребёнок **текущего узла** (`currentEntryId`). Если текущий узел — не последний в линии (после Undo), новая запись создаёт **новую ветку**; прежняя ветка redo сохраняется до вытеснения по памяти. `preferredChild[parent]` = только что созданный ребёнок.
- **Undo** (если `currentEntryId != null`): перемещает указатель на `parentId` текущей записи; состояние документа приводится к состоянию этого узла (см. §5). Если `parentId == null` — переход к начальному состоянию (пустая история до первой записи).
- **Redo** (если у `currentEntryId` есть хотя бы один ребёнок): выбирает `preferredChild` (при отсутствии — самого позднего по времени создания ребёнка), перемещает указатель на него; состояние приводится к этому узлу.
- **Ветвление:** после Undo и новой операции старый «хвост» остаётся доступен как альтернативная ветка. Переключение между ветками (выбор другой ветки при Redo/через API с `branch`/`entry_id`) — P1 для UI; в v1.0 API поддерживает Redo по предпочтительной ветке и явный `redo(entry_id?)` для перехода к конкретному ребёнку, если он существует. Память неактивных веток вытесняется первой (см. §7).
- **Инварианты:** граф — дерево (у записи один родитель); `parent.revisionAfter < entry.revisionAfter` не обязательно (ревизии монотонны по времени создания, а не по глубине ветки); все изменения записи применимы к состоянию её родителя.

### 4.3. Связь ревизий и истории

| Событие | `revision` | `HistoryEntry` | `currentEntryId` |
|---|---|---|---|
| Создание/импорт документа | `1` | нет (initial state) | `null` |
| Commit с изменениями | `+1` | новая запись (ребёнок current) | → новая запись |
| Commit без изменений (no-op) | не меняется | не создаётся | не меняется |
| Undo | `+1` | не создаётся | → parent(current) |
| Redo | `+1` | не создаётся | → выбранный ребёнок |
| Coalesced commit (UI) | `+1` | расширяет текущую запись (новой нет) | не меняется |
| Служебный commit (`noHistory`, только system) | `+1` | не создаётся (только для внутренних миграций/восстановления; недоступно MCP/UI) | не меняется |

**Почему Undo/Redo увеличивают revision:** монотонная ревизия — основа инвалидации кэшей, оптимистического чтения (`base_revision`) и стабильных снимков для читателей. Если бы Undo возвращал старый номер, клиенты не могли бы отличить «то же состояние» от «другого состояния с тем же номером». `[Р]` (ADR-0006)

Событие `UndoRedoApplied {documentId, revision, direction: "undo"|"redo", entryId, origin}` публикуется вместо `DocumentCommitted` (или вместе с ним с тем же `revision`); `DirtySummary` — объединение `dirty` затронутых записей (для Undo — изменения записи, для Redo — те же изменения).

---

## 5. Применение Undo/Redo

### 5.1. Алгоритм

```
undo(document):
  preconditions: lease у вызывающего (или auto-tx), currentEntryId != null
  entry = entries[currentEntryId]
  targetState = state described by entry.parentId
  // применяем обратные операции к mainline:
  for change in reverse(entry.changes): change.revert(mainline)
  // если entry — coalesced, changes уже содержат итоговую разницу base→final
  commitAsSystemOperation(kind="undo", entry, revision+1, dirty=entry.dirty)
  currentEntryId = entry.parentId
  publish UndoRedoApplied

redo(document):
  preconditions: lease у вызывающего, exists child = preferredChild(currentEntryId) ?? latestChild(currentEntryId)
  entry = child
  for change in entry.changes: change.apply(mainline)
  commitAsSystemOperation(kind="redo", entry, revision+1, dirty=entry.dirty)
  currentEntryId = entry.id
  publish UndoRedoApplied
```

- Внутренне Undo/Redo выполняются как служебная транзакция (с собственным overlay/атомарностью и без создания новой записи истории). При ошибке применения (например, `HISTORY_STATE_MISMATCH`, что означает рассинхронизацию — не должно случаться) mainline не меняется, возвращается `CORRUPT_STATE`/`HISTORY_STATE_MISMATCH`, указатель не сдвигается.
- Undo/Redo **не создают** новые записи истории и не меняют `undo_<n>` идентификаторы; Redo после Undo возвращает тот же `entry.id`.
- Undo/Redo требуют write-lease: они не могут выполняться параллельно с активной чужой транзакцией (`WRITE_LEASE_HELD`). Если у агента открыта явная транзакция, `undo`/`redo` в ней запрещены (`CONFLICT: TRANSACTION_ACTIVE` — нужно завершить/откатить транзакцию); UI-жесты и Undo следуют той же логике.
- `undo` при `currentEntryId == null` → `NOTHING_TO_UNDO`; `redo` без ветки → `NOTHING_TO_REDO`.

### 5.2. Что отменяется и что нет

| Действие | В истории документа | Комментарий |
|---|---|---|
| Рисование, фигуры, заливка, стирание, Move, изменение пикселей | Да | Одна запись на вызов/жест/транзакцию |
| Структурные операции со слоями/кадрами/тегами/палитрой | Да | Команды |
| Изменение свойств слоя (visible, opacity, blend, name, …) | Да | `SetLayerProperty`/`RenameLayer` |
| Изменение выделения (Selection) | Да | `SetSelection`; `affectsContent=false` |
| Создание документа, импорт, открытие | Нет | Начальное состояние; создание фиксируется в Workspace/TaskJournal |
| Сохранение файла | Нет | Меняет `savedState`, не документ |
| Экспорт (PNG/GIF/лист) | Нет | Побочный результат; фиксируется в TaskJournal/AI Activity |
| Изменение ViewState (zoom, pan, текущий кадр, playback, onion skin вкл/выкл) | Нет | Не является состоянием документа |
| Обновление FG/BG в EditingContext | Нет | Контекст клиента/UI, не документ (см. `10`, `17`) |
| Undo/Redo | Перемещение указателя | Не создаёт новых записей |
| Внутренние миграции/восстановление | Нет (`noHistory`) | Только system; недоступно MCP |

### 5.3. `savedState` (состояние сохранения)

```
savedState: {
  entryId: EntryId | "initial" | null   // узел истории, соответствующий последнему успешному сохранению
  stateHash: string                     // хэш персистентного состояния (для проверки после компактизации)
  lost: bool                            // true, если узел сохранения вытеснен и точное сравнение по дереву невозможно
}
```

- После успешного `save_document` `savedState` фиксирует текущий узел (`currentEntryId` или `initial`) и `stateHash` сохранённого состояния; сохранение делает узел `pinned: "saved"` в пределах бюджета истории.
- Документ считается «несохранённым» (`isModified`), если `currentEntryId != savedState.entryId` **и** различается `stateHash` (это учитывает «отменил все изменения после сохранения» → снова сохранённое состояние). Записи с `affectsContent=false` (selection-only) не меняют `isModified`.
- Если узел сохранения вытесняется компактизацией (см. §7.4), сохраняется checkpoint/`stateHash`; `lost=true` означает, что для проверки используется только хэш текущего состояния, а «вернуться к сохранённому» через историю уже нельзя (только переоткрыть файл). UI показывает это как обычное «изменено/сохранено» без ложных срабатываний.
- Undo до сохранённого узла (если он ещё в истории) делает документ «сохранённым» по `stateHash`/`entryId`.
- `recovery` — восстановленный после сбоя документ получает `savedState.lost = true`/`entryId` по последнему checkpoint; для записи в исходный файл требуется явное сохранение.

---

## 6. Coalescing (объединение записей)

Некоторые UI-действия порождают серию мелких коммитов (перетаскивание слайдера opacity, повторные нажатия «сдвинуть на 1 px», ввод длительности). Чтобы Undo отменял действие целиком, но при этом каждая операция оставалась атомарной и видимой подписчикам, используется **coalescing на уровне истории**:

```
HistoryEntry.flags.coalescible = true
commit(changeSet, { coalesceKey: "layer_opacity:lyr_123", coalesceWindowMs: 800 })
```

Запись с `coalesceKey` объединяется с **текущей записью** (`currentEntryId`), если одновременно:

1. текущая запись имеет тот же `coalesceKey`, тот же `origin.kind`/`principalId`, не помечена `pinned`, не является checkpoint-границей и не затронута сохранением (`savedState.entryId != currentEntryId`);
2. с момента последнего изменения записи прошло не более `coalesceWindowMs` и суммарная длительность серии не превышает `maxCoalesceDurationMs` (политика);
3. объединение не нарушает семантику: изменение идемпотентно расширяет итоговую разницу (для `SetLayerProperty` — old от первой записи, new от последней; для пиксельных изменений допускается только явно помеченный `coalescible` тип, например «одна серия move-выделения» — по умолчанию пиксельные коммиты не объединяются автоматически).

При объединении:

- `revision` всё равно увеличивается на 1 (каждый commit — новая ревизия, подписчики получают `DocumentCommitted`), но **новая запись истории не создаётся**: `currentEntry.changes` расширяются/схлопываются (base первой записи → final последней), `revisionAfter` и `createdAt`/`updatedAt` обновляются, `memoryBytes` пересчитывается (промежуточные `contentId` освобождаются из записи);
- Undo отменяет всю серию; Redo повторяет её целиком.

**Ограничения:** MCP-транзакции и `apply_operations` не используют coalescing (одна явная транзакция уже группирует изменения); coalescing никогда не объединяет записи разных principal’ов или разные документы; `savedState`/checkpoint разрывают серию.

---

## 7. Память истории, checkpoints и компактизация

### 7.1. Что занимает память

| Компонент | Учёт |
|---|---|
| Новые тайлы пиксельных дельт | Учитываются один раз в `TileArena` (ref-counted); запись истории «удерживает» ссылки на новые `ContentId`/тайлы, пока жива |
| Старые версии контента | Удерживаются записями, чьи изменения ссылаются на них как на `baseContentId`/old; разделяются с более старыми версиями |
| Payload структурных команд | Оценка размера сериализованных данных (дерево, палитры и т.п.) |
| Checkpoint’ы | Персистентные снимки разделяют тайлы/структуры через CoW; стоимость — только новые/удерживаемые узлы, но снимок удерживает старые тайлы от освобождения |

`memoryBytes` записи — это **дополнительная** память, которую удерживает запись (эксклюзивные новые тайлы + payload + удержание старых версий, которые иначе были бы освобождены). Точная оценка зависит от ref-count; для бюджета используется консервативная оценка (сумма payload + новые тайлы), чтобы не превышать лимит.

### 7.2. Политика памяти (`HistoryMemoryPolicy`)

| Параметр (политика) | Смысл | Поведение при превышении |
|---|---|---|
| `maxEntries` | Максимум записей на документ | Вытеснение самых старых/неактивных веток |
| `softBytes` / `hardBytes` | Мягкий/жёсткий бюджет памяти истории на документ и на приложение | Soft: очистка кэшей/preview, вытеснение неактивных веток и старых записей; Hard: принудительная компактизация; если и это не помогает — `LIMIT_EXCEEDED` для новых тяжёлых коммитов (текущая транзакция может завершиться, если её результат помещается после компактизации) |
| `checkpointEvery` | Каждые N записей или X байт создаётся checkpoint | Создание checkpoint — фоновая/ленивая операция (CoW-снимок) |
| `retainSavedPath` | Удерживать путь от current до saved | Сохранённый узел защищён от вытеснения, пока позволяют лимиты |
| `maxBranchEntries` | Ограничение записей в неактивных ветках | Неактивные ветки вытесняются первыми |

Пороговые значения — конфигурация, а не обещания производительности; реальные значения определяются бенчмарками и профилем памяти (`18_PERFORMANCE_ARCHITECTURE.md`).

### 7.3. Checkpoints

```
Checkpoint {
  id: CheckpointId              // "chk_<n>"
  entryId: EntryId | null       // состояние ПОСЛЕ этой записи (null = initial)
  snapshot: DocumentSnapshot    // персистентные корни (CoW-ссылки)
  stateHash: string
  createdAt
  reason: "periodic" | "manual" | "beforeCompaction" | "recovery" | "save"
}
```

- **Checkpoint — неглубокая копия:** сохраняются корневые структуры (дерево слоёв, кадры, cel’ы, палитры, selection), а пиксельные буферы разделяются по CoW. Создание checkpoint дешевле полной сериализации; стоимость — удержание старых тайлов, которые иначе были бы освобождены.
- **Назначение:** (1) быстрый переход при Undo/Redo на большую глубину и восстановление после сбоя; (2) границы компактизации истории; (3) материал для recovery-журнала; (4) будущие функции (история в UI, сравнение состояний).
- Checkpoint создаётся: периодически (`checkpointEvery`), перед компактизацией (для нового основания), при сохранении (опционально, для `savedState`), при записи recovery-снимка. Хранится в памяти (runtime) и/или в служебном каталоге recovery (по политике).
- **Undo/Redo и checkpoints:** обычный путь — применить `revert`/`apply` записей; если запись или её изменения недоступны (например, после вытеснения промежуточных данных, но при наличии checkpoint), состояние может быть восстановлено из checkpoint (apply snapshot) с пересборкой указателя. На практике компактизация делает checkpoint новым основанием, и откат идёт по цепочке записей от current до основания; переход ниже основания невозможен (`NOTHING_TO_UNDO`).

### 7.4. Компактизация и вытеснение

```
compact(history, budget):
  1. Если есть неактивные ветки (не содержащие currentEntryId и не защищённые saved) и не хватает памяти:
       вытеснить самые старые записи неактивных веток (от листьев к корню), освобождая их изменения/ссылки.
  2. Если всё ещё превышен бюджет:
       выбрать точку отсечения (cut) среди самых старых записей основной линии (current → root),
       не пересекая saved-узел (если retainSavedPath и это возможно);
       создать checkpoint для состояния ПОСЛЕ cut-записи (если его ещё нет);
       удалить записи от root до cut включительно; изменения удалённых записей освободить (ссылки на тайлы);
       дети cut-записи (или сама cut-запись, если она становится новым основанием) получают parentId = null и становятся root-записями;
       текущий указатель не меняется; Undo теперь может дойти только до нового основания (состояние после cut) — далее NOTHING_TO_UNDO.
  3. Если saved-узел попал в удаляемую часть: сохранить его stateHash/checkpoint (savedState.lost = true), чтобы корректно определять isModified.
  4. Пересчитать memoryBytes/бюджеты; освободившиеся тайлы возвращаются в пул при refcount=0.
```

- **Что видит пользователь/агент:** старые записи исчезают из `get_history`; `oldest_entry_id`/`history_truncated` показывают, что глубина ограничена. Undo до отсечённой точки возвращает `NOTHING_TO_UNDO`; это нормальное поведение, а не ошибка.
- **История после reopen:** не сохраняется в `.pixora`; после открытия файла дерево пустое (`currentEntryId = null`, revision = 1 нового runtime-документа, при этом `documentId` может быть новым; см. `12`).
- **Восстановление после сбоя:** checkpoint + журнал закоммиченных транзакций (см. §8).

### 7.5. Учёт и диагностика

- `HistoryStats { entries, branches, currentDepth, memoryBytes, checkpoints, oldestRevision, truncated }` — доступно через Query API (для UI/диагностики), не является частью MCP v1.0 (P1).
- Тесты проверяют, что после компактизации/вытеснения состояние документа и корректность Undo/Redo сохраняются, а память действительно освобождается (refcount).

---

## 8. Журнал восстановления (Recovery Journal)

- **Назначение:** восстановить несохранённые закоммиченные изменения после аварийного завершения AppHost.
- **Состав:** служебный каталог recovery в workspace/app data: `checkpoint_<docId>_<n>.bin` (снимок в формате `.pixora`-совместимого контейнера без пользовательского пути) и `journal_<docId>.log` — последовательность записей `{seq, revision, entryId, changes, checksum}` для каждого commit после checkpoint. Запись журнала — атомарная (append + length/CRC-кадр); частично записанный хвост отбрасывается при восстановлении.
- **Восстановление:** загрузить последний валидный checkpoint (по CRC/stateHash), применить по порядку валидные записи журнала с `revision > checkpoint.revision` и непрерывной последовательностью; при разрыве/повреждении — остановиться на последней валидной записи и вернуть предупреждение `RECOVERY_PARTIAL`.
- **Ограничения:** журнал не является заменой `.pixora`; восстановленный документ не перезаписывает исходный файл без явного `save_document`; после успешного сохранения/закрытия журнал и старые checkpoint’ы очищаются. В headless-хосте журнал ведётся в его workspace.
- **Связь с историей:** восстановленные записи журнала могут быть восстановлены и как записи истории (в пределах checkpoint/журнала), но после восстановления глубина истории ограничена; `savedState.lost = true`.

---

## 9. AI-задачи, `TaskJournal` и группировка для Undo

### 9.1. Одна задача — одна запись

- **Правило:** одна логическая задача агента в одном документе выполняется в **одной явной транзакции** (`begin_transaction` → операции → `commit_transaction`) и создаёт **одну запись Undo** с `origin.kind="mcp"`/`"ai"` и `taskId`. UI показывает её как одну строку «AI: <label> · <agent>`; пользователь может отменить всю задачу целиком.
- Если агент выполняет несколько независимых коротких действий без явной транзакции, каждое действие с `transaction_id`-независимым вызовом = отдельная авто-транзакция = отдельная запись (это ожидаемо и документируется в промптах/инструкциях: «для многошаговой задачи используй транзакцию»).
- `apply_operations` (атомарный план) выполняется в одной транзакции и даёт одну запись Undo; при ошибке любой операции — полный rollback, запись не создаётся, ответ содержит `operation_index` и ошибку.
- Задача, меняющая несколько документов, группируется в `TaskJournal` как одна задача с несколькими `transactionId`/записями (по одной на документ). Отмена задачи (если она ещё выполняется) откатывает незакоммиченные транзакции; уже закоммиченные записи отменяются пользователем через Undo (по одной на документ) или через `undo_task` (P1: отменяет все записи задачи в обратном порядке, если они образуют непрерывную вершину истории каждого документа).
- **Создание документа агентом** (`create_document`), **импорт**, **экспорт** не входят в документный Undo; они фиксируются в `TaskJournal`/AI Activity (кто, когда, какой файл/artifact, результат). Если документ создан агентом и ещё не сохранён, «отмена» создания — это закрытие/удаление несохранённого документа через workspace, а не документный Undo (UI предлагает закрыть без сохранения; MCP — `close_document(discard=true)`).

### 9.2. `TaskJournal`

```
TaskRecord {
  taskId: "task_<...>"
  principalId, agent?: {name, version, clientName?}
  kind: "apply_operations" | "transaction" | "import" | "export" | "save" | "recovery" | "composite"
  label, status: "queued" | "running" | "input_required" | "completed" | "failed" | "cancelled"
  createdAt, startedAt?, finishedAt?
  documentIds: DocumentId[]
  transactionIds: TransactionId[]
  historyEntryIds: EntryId[]          // записи, созданные задачей (после commit)
  artifacts: ArtifactRef[]            // файлы/артефакты экспорта (пути относительно root, id)
  operations?: { total, completed, failed? }
  error?: { code, message, details? }
  progress?: { current, total, message? }
  cancellation?: { requested, requestedAt? }
}
```

- `TaskJournal` хранит записи в памяти + (опционально) в служебном журнале; TTL/лимит числа записей — политика. Для MCP `get_task_status`/`cancel_task` и MCP Tasks extension — это источник истины о состоянии задачи (`13_MCP_ARCHITECTURE.md`).
- **AI Activity** (UI/агент): выборка `TaskJournal` + записей истории с `origin.kind` ∈ {mcp, ai} — Unit of Work: «задача → транзакции → записи Undo → артефакты».
- **Аудит:** независимо от `TaskJournal` (который может очищаться по TTL), события безопасности (открытие/сохранение/экспорт, отзыв lease, подтверждения) пишутся в audit log (`16_MCP_SECURITY.md`).

### 9.3. Взаимодействие с MCP-инструментами

| MCP-инструмент/механизм | Связь с History Engine |
|---|---|
| `undo` / `redo` | Перемещение по дереву; требуют lease/авто-транзакции; возвращают `revision`, `entry_id`, `direction`, `undo_entry_id?` |
| `get_history` | Пагинированная выборка записей (id, label, origin, timestamp, revision, current, can_undo/can_redo, memory?) — `14_MCP_TOOLS_SPECIFICATION.md` |
| `get_undo_redo_state` | Текущий указатель, доступность Undo/Redo, глубина, saved/modified |
| `begin_transaction` / `commit_transaction` / `rollback_transaction` | Создание/фиксация/отмена staging-транзакции; `label` становится меткой записи |
| `apply_operations` | Атомарный план → одна транзакция/запись; `operation_index` при ошибке |
| MCP Tasks (`task_id`) | `TaskJournal`; долгие планы/экспорт; `tasks/get`, `tasks/cancel` / `get_task_status`, `cancel_task` |
| `notifications/progress` | Прогресс транзакции/задачи (эфемерный; не меняет историю) |

---

## 10. Ошибки History Engine

| Код | Когда | `retryable` |
|---|---|---|
| `NOTHING_TO_UNDO` / `NOTHING_TO_REDO` | Нет доступной записи/ветки | false |
| `HISTORY_STATE_MISMATCH` | Предусловие `Change` не выполнено при Undo/Redo (внутренняя ошибка/рассинхрон) | false |
| `WRITE_LEASE_HELD` | Попытка Undo/Redo/commit при чужой активной транзакции | true (после освобождения/повтора) |
| `TRANSACTION_ACTIVE` | Undo/Redo внутри открытой явной транзакции | false (сначала commit/rollback) |
| `TRANSACTION_EXPIRED` / `LEASE_REVOKED` / `TRANSACTION_NOT_OWNER` | Транзакция больше не принадлежит вызывающему | false |
| `REVISION_CONFLICT` | `baseRevision` не совпадает при commit (optimistic check) | true (перечитать и повторить) |
| `LIMIT_EXCEEDED` | Бюджет staging/истории превышен | false (до уменьшения объёма/настройки политики) |
| `CONFLICT` / `INVALID_ARGUMENT` | Нарушение инвариантов (например, удаление последнего кадра/слоя, некорректный диапазон) | false |

---

## 11. Инварианты

1. Каждый commit с изменениями создаёт ровно одну запись истории или (для coalesced-коммита) расширяет текущую; Undo/Redo не создают записей.
2. `revision` увеличивается ровно на 1 при каждом commit с изменениями, Undo и Redo; no-op commit ревизию не меняет.
3. Для каждой записи `apply`/`revert` переводят состояние её родителя в состояние записи и обратно без потери пикселей/структур (проверяется property-тестами).
4. `currentEntryId` всегда указывает на запись, состояние которой совпадает с текущим `DocumentSnapshot` (или `null` = initial).
5. Граф истории — дерево; после компактизации лес с checkpoint-основаниями; `get_history` и Undo/Redo согласованы с фактическим содержимым.
6. Бюджет истории соблюдается: при превышении выполняются вытеснение/компактизация; данные, на которые ещё есть ссылки (current snapshot, saved checkpoint, активная транзакция, кэши), не освобождаются.
7. `savedState` корректен: `isModified` истинно тогда и только тогда, когда персистентное состояние отличается от последнего сохранённого; selection-only записи не делают документ изменённым.
8. AI-задача в одном документе представлена одной записью Undo (если выполнялась в одной транзакции); создание/экспорт не отменяются документным Undo.

---

## 12. Тесты (кратко)

- **Change-модель:** для каждой команды — `apply → revert → apply` даёт идентичное состояние; сериализация/десериализация `Change` сохраняет семантику.
- **Транзакции:** commit/rollback/ошибка посередине; read-your-writes внутри, изоляция снаружи; схлопывание повторных изменений; `baseRevision` conflict; идемпотентность commit.
- **История:** линейный Undo/Redo до initial; ветвление (undo → new edit → redo выбирает новую ветку; явный redo к старой ветке); Undo/Redo привязаны к lease.
- **Coalescing:** серия UI-коммитов → одна запись; разрыв по времени/сохранению/смене principal; Undo отменяет всю серию.
- **Память:** компактизация/вытеснение веток; освобождение тайлов (refcount); Undo после компактизации; `savedState`/`isModified` после вытеснения сохранённого узла.
- **Linked cels:** редактирование одного cel’а + Undo не меняет связанные cel’ы; общий контент разделяется.
- **AI-сценарии:** 50 MCP-операций в одной транзакции → одна запись Undo; `apply_operations` с ошибкой на 3-й операции → mainline не изменён; отмена задачи; TaskJournal.
- **Recovery:** checkpoint + журнал → восстановление; обрыв журнала; несовпадение CRC; восстановленный документ не перезаписывает файл.
- **Property-based:** случайные последовательности операций → случайные Undo/Redo → состояние совпадает с эталонной моделью; после reopen из `.pixora` состояние равно последнему сохранённому.

См. `19_TESTING_ARCHITECTURE.md`.

---

## 13. Связанные ADR

ADR-0003 (CoW и разделение тайлов), ADR-0005 (staging-транзакции, lease, TTL), ADR-0006 (дерево истории, дельты, checkpoints, компактизация), ADR-0011 (синхронизация UI/MCP), ADR-0012 (Tool Engine и ChangeSet).
