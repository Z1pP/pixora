# 03. Модель документа (Document System)

**Диаграмма:** `diagrams/document_model.mmd`. **ADR:** 0004 (модель документа), 0005 (транзакции), 0006 (история), 0008 (формат).

---

## 1. Основные сущности

| Сущность | Назначение | Ключевые поля |
|---|---|---|
| **Document** | Агрегат верхнего уровня; единица открытого проекта | `id`, `revision`, `sprite`, `selection`, `settings`, `metadata`, `history` (runtime), `savedState` (runtime) |
| **Sprite** | Холст и всё, что относится к спрайту | `canvas`, `layerTree`, `frames`, `tags`, `paletteSet`, `assets` (slices/tilesets — задел), `grid`, `colorMode`, `colorSpace` |
| **CanvasSpec** | Геометрия холста | `width`, `height`, `pixelRatio {w,h}`, `backgroundPreference` (UI/экспорт) |
| **Layer** | Узел дерева слоёв | `id`, `parentId`, `kind` (`image|group|reference|tilemap`), `name`, `flags`, `opacity`, `blendMode`, `clipping`, `order`, `userData` |
| **LayerGroup / LayerImage / LayerReference / LayerTilemap** | Специализации слоя | Группа — дети; image/reference/tilemap — cel’ы |
| **Frame** | Кадр на временной оси | `id`, `durationMs`; порядок в `frames[]` |
| **Cel** | Размещение контента на пересечении «слой × кадр» | `layerId`, `frameId`, `contentId`, `x`, `y`, `opacity`, `zIndex` |
| **CelContent** | Неизменяемое пиксельное содержимое (в Pixel Engine) | `contentId`, `format`, `width`, `height`, `buffer` (`PixelBuffer`) |
| **FrameTag** | Именованный диапазон анимации | `id`, `name`, `startFrameId`, `endFrameId`, `direction`, `repeat`, `color`, `userData` |
| **PaletteSet / Palette** | Палитры документа | `paletteId`, `frameId` (с какого кадра действует), entries, names, `transparentIndex` |
| **Selection** | Выделение документа | `mask` (BitMask в координатах холста), `bounds`, `revision` |
| **DocumentSettings** | Документные настройки | grid, snap, onion-skin (документные/UI), background, color mode constraints |
| **DocumentMetadata** | Пользовательские/прикладные метаданные | `title`, `createdAt`, `modifiedAt`, `appVersion`, `extensions` (произвольный JSON-словарь с ограничениями), `tags` |
| **Revision** | Монотонная версия закоммиченного состояния | `uint64`, начиная с 1 |

> **Терминология.** `Document` — агрегат-владелец, `Sprite` — его графическая часть; это осознанное разделение (метаданные/настройки/выделение/история не смешиваются с графическими данными). `[Р]`

---

## 2. Связи и владение

```
Document 1 ── * Document? (нет; один) —— owner ── 1 Sprite
Document 1 ── 1 Selection
Document 1 ── 1 DocumentSettings
Document 1 ── 1 DocumentMetadata
Document 1 ── * (runtime) HistoryEntry (через HistoryEngine)

Sprite 1 ── 1 CanvasSpec
Sprite 1 ── 1 LayerTree (root: LayerGroup)
LayerTree 1 ── * Layer (дерево; parentId, order)
Layer (image/reference/tilemap) 1 ── * Cel (по (layerId, frameId))
Sprite 1 ── * Frame (упорядоченный список)
Sprite 1 ── * FrameTag
Sprite 1 ── 1 PaletteSet ── * Palette
Cel * ── 1 CelContent (ContentId; общий для linked cels; живёт в ContentStore)
Selection 1 ── 1 BitMask
```

**Правила владения:**
- `Document` владеет `Sprite`, `Selection`, настройками, метаданными; `HistoryEngine` владеет историей документа (runtime).
- `Sprite` владеет деревом слоёв, `Frame`-списком, тегами, `PaletteSet`, `CanvasSpec`.
- `Cel` — **значение** (placement) внутри слоя, ссылающееся на `ContentId`; `CelContent` живёт в `ContentStore` (ref-counted, неизменяемый). Удаление cel’а не удаляет контент, пока на него есть ссылки (linked cels, история, кэши).
- `Cel` без контента не хранится (разреженная матрица). Пустая ячейка = отсутствие записи `(layerId, frameId)`.
- `FrameTag` ссылается на `FrameId`, а не на числовые индексы; это сохраняет целостность при перестановке кадров. Позиции вычисляются по текущему `frames[]`.

---

## 3. Идентификация объектов

| Объект | Формат ID | Примечание |
|---|---|---|
| Document | `doc_` + UUIDv7/ULID | Уникален в Workspace; не зависит от пути/имени файла |
| Layer | `lyr_` + UUIDv7 | Стабилен при перемещении/переименовании |
| Frame | `frm_` + UUIDv7 | Стабилен при перестановке; при удалении кадра удаляется |
| Cel | ключ `(layerId, frameId)` | Отдельный ID не требуется; при необходимости `cel_...` для API-ответов |
| CelContent | `cnt_` + UUIDv7 | Неизменяем; hash/размер для дедупликации — опционально |
| Tag | `tag_` + UUIDv7 | — |
| Palette | `pal_` + UUIDv7 | — |
| Transaction | `tx_` + случайный/ULID | Живёт ограниченное время (TTL) |
| Task | `task_` + UUIDv7 | Задачи и журналы |
| Context | `ctx_` + UUIDv7 | EditingContext (FG/BG и т.п.) |
| Artifact | `art_` + UUIDv7 | Результаты экспорта/превью |
| History entry | `undo_` + монотонный номер | Уникален в истории документа |

**Правила:**
- ID — непрозрачные строки; клиенты (UI/MCP) не должны их парсить.
- Имена/индексы — только для отображения и навигации; все мутации адресуют сущности по ID.
- API принимает `frame_index` (0-based) для удобства и/или `frame_id`; при рассинхроне приоритет у `frame_id`, несовпадение индекса → `INVALID_ARGUMENT`/`CONFLICT`.
- ID не переиспользуются; после удаления слоя его ID недействителен (`LAYER_NOT_FOUND`).

---

## 4. Детализация сущностей

### 4.1. Document

```
Document {
  id: DocumentId
  revision: uint64                  // закоммиченная ревизия
  sprite: Sprite
  selection: Selection
  settings: DocumentSettings
  metadata: DocumentMetadata
  // runtime (не сериализуется в .pixora):
  history: HistoryHandle
  writeLease?: { owner: PrincipalRef, transactionId, expiresAt }
  savedState: { undoEntryId | "initial", lost: bool }
}
```

`Document` создаётся через `create_document` (начальная ревизия 1) или импорт. Все изменения выполняются через `TransactionScope` (см. `02`, `09`).

### 4.2. CanvasSpec и Sprite

- `canvas.width/height` — размеры холста в пикселях (положительные целые; лимит политики).
- `pixelRatio` — соотношение пикселей (по умолчанию 1:1); хранится как пара положительных целых. В v1.0 не влияет на физическое отображение, но сохраняется и экспортируется (совместимость с ASE).
- `colorMode`: `rgba` | `indexed` | `grayscale` — определяет допустимый формат `CelContent` (`RGBA8`, `INDEXED8`, `GRAY8A`). Смена цветового режима — специальная миграционная операция (см. `10_COLOR_MANAGEMENT.md`), не «тихое» изменение поля.
- `colorSpace`: тег `sRGB` (по умолчанию) | `linear-srgb` | `unspecified`; ICC-профиль в v1.0 не применяется, но метаданные сохраняются.
- `grid`: `{width,height,originX,originY}`; `snapToGrid` — UI/инструменты.
- `assets`: `slices`, `tilesets` — зарезервированы в модели и формате; в v1.0 не редактируются (см. `20_EXTENSIBILITY.md`).

### 4.3. Layer

```
Layer {
  id: LayerId
  parentId: LayerId | null          // null = корень
  kind: "image" | "group" | "reference" | "tilemap"
  name: string                      // 0..N символов, уникальность не требуется
  order: int                        // позиция среди siblings (0 = нижний)
  flags: {
    visible: bool                   // по умолчанию true
    locked: bool                    // запрет изменений пикселей/свойств
    background: bool                // только нижний слой корня; непрозрачный; нельзя двигать/удалять как обычный
    continuous: bool                // предпочитать linked cels при дублировании
    collapsed: bool                 // UI-состояние группы
  }
  opacity: int                      // 0..255
  blendMode: BlendMode              // 19 значений
  clipping: bool                    // clipping layer (см. 05, ADR-0014)
  userData?: object                 // JSON-совместимый словарь (метаданные)
}
```

**Правила:**
- `kind="group"` не имеет cel’ов; `kind="image"|"reference"|"tilemap"` могут иметь cel’ы. `reference` — слой-изображение с флагом reference; в API это `kind:"reference"` (в файле — флаг).
- `background`-слой: только один, только нижний в корне, `locked=true`, нельзя `clipping`, `blendMode` обычно `normal` (но допускается, если документ не Indexed? проще: у background `opacity=255`, `blendMode=normal`; изменение этих свойств отклоняется). `indexed`-документ может иметь background, тогда пиксели непрозрачны.
- `clipping=true` запрещён для группы и самого нижнего слоя (нет базового слоя); подробности композиции — `05_RENDERING_ENGINE.md`.
- Перемещение слоя между группами и переупорядочивание выполняет `move_layer` с проверкой циклов и сохранением порядка.

### 4.4. Frame и FrameTag

```
Frame { id: FrameId, durationMs: int (1..65535) }
frames: Frame[]         // порядок = порядок воспроизведения; минимум 1 кадр

FrameTag {
  id: TagId
  name: string
  startFrameId: FrameId
  endFrameId: FrameId   // включительно; позиция start <= end
  direction: "forward" | "reverse" | "ping_pong" | "ping_pong_reverse"
  repeat: int           // 0 = бесконечно в playback (см. 08), 1..N = число циклов
  color: string         // "#RRGGBB" для UI/метаданных
  userData?: object
}
```

- **Кадры — сущности с ID, а не просто индексы.** Перестановка кадров меняет только порядок `frames[]`; cel’ы и теги остаются валидными. Вставка создаёт новый `FrameId`; дублирование создаёт новый `FrameId` + cel’ы (копии/ссылки на контент). Удаление кадра удаляет его cel’ы; теги, содержавшие удалённый кадр, корректируются по явному правилу (см. ниже).
- **Теги и удаление/вставка:** при удалении кадра:
  - если кадр был внутренним для тега — диапазон просто сужается;
  - если удалён `startFrameId`/`endFrameId` — граница сдвигается на ближайший существующий кадр внутри диапазона; если кадров не осталось — тег удаляется (с предупреждением в результате операции).
  - Вставка кадра не расширяет теги автоматически; если вставка производится внутрь диапазона явным `duplicate_frame` с `include_in_tags`, диапазон расширяется (по умолчанию — нет). Правила документируются и тестируются.
- **Repeat:** в Pixora `repeat=0` означает «бесконечно при воспроизведении»; для экспорта GIF/листа цикл задаётся явным параметром (`loop`), а `repeat` учитывается только если `use_tag_repeat=true`. Это устраняет неоднозначность `0` из ASE (см. `08_ANIMATION_ENGINE.md`, `11_FILE_FORMAT_ENGINE.md`).

### 4.5. Cel и CelContent

```
Cel {
  layerId: LayerId
  frameId: FrameId
  contentId: ContentId | null    // null не хранится; отсутствие Cel = пусто
  x: int, y: int                 // позиция левого верхнего угла контента в координатах холста
  opacity: int                   // 0..255
  zIndex: int                    // смещение порядка отрисовки (0 по умолчанию)
}
CelContent {
  id: ContentId
  format: "rgba8" | "indexed8" | "gray8a"   // соответствует colorMode документа
  width: int, height: int                    // размеры буфера контента
  buffer: PixelBuffer                        // тайловое хранение
}
```

- **Placement отделён от Content.** `x,y,opacity,zIndex` принадлежат cel’у; пиксели — `CelContent`. Два cel’а с одинаковым `contentId` — linked cels: изменение пикселей выполняется через CoW (создаётся новый `contentId` для изменяемого cel’а или для группы, в зависимости от операции). «Разорвать связь» = заменить `contentId` на новый (или копию) без изменения второго cel’а.
- **Границы контента и placement.** `CelContent` может быть меньше холста; `x,y` задают размещение левого верхнего угла контента. `x,y` — знаковые целые: placement **может выходить за холст** (в т.ч. отрицательные значения) — это семантика Move cel (`move_layer_content`, изменение только `x,y`, O(1)), при которой буфер контента сохраняется целиком. Рендер, экспорт и превью клиппируют контент по холсту; пиксели за холстом не отображаются/не экспортируются, но остаются в буфере (чтобы cel можно было вернуть). Инструменты рисования работают только в пределах холста (и выделения): при записи за пределами текущего контента (но в пределах холста) буфер расширяется (новый `PixelBuffer`, охватывающий старые пиксели + новые) и при необходимости сдвигает `x,y` так, чтобы старые пиксели остались на месте; пиксели вне холста инструментами не создаются. `trim` (обрезка пустых краёв) — отдельная операция, меняющая `contentId` и `x,y`.
- **Пустой контент:** после полного стирания/очистки cel может быть удалён (если пуст) — это оптимизация; семантика пустого cel’а и отсутствующего cel’а одинакова (нет вклада в композицию).
- **zIndex** влияет на порядок отрисовки в кадре (см. `05`), не меняет порядок слоёв.

### 4.6. Selection

```
Selection { mask: BitMask, bounds: Rect, revision: uint64 }
```

Маска — битовая, в координатах холста; пустая маска = нет выделения. Все инструменты рисования по умолчанию ограничены маской (если она не пуста) — правило фиксируется в `ToolContext.clipToSelection` (по умолчанию true). Выделение — часть документа (сериализуется в `.pixora`? нет: выделение — эфемерное состояние редактирования и не сохраняется в файл; в историю Undo изменения маски могут входить как отдельные записи, не влияющие на `savedState`). `[Р]` (см. `09_HISTORY_ENGINE.md`)

### 4.7. PaletteSet и Palette

```
PaletteSet {
  palettes: Palette[]          // минимум 1; сортировка по позиции frameId
  activePaletteId?: PaletteId
}
Palette {
  id: PaletteId
  frameId: FrameId             // с какого кадра действует (по умолчанию первый кадр)
  entries: PaletteEntry[]      // 1..256 для indexed; для rgba/grayscale — справочная палитра (до 256+)
  name?: string
  source?: string
  transparentIndex?: int       // для indexed: 0..255 (по умолчанию 0); для rgba/gray не используется
}
PaletteEntry { color: RGBA8, name?: string }
```

Палитра, действующая на кадре `f`, — последняя палитра, чей `frameId` не позже `f` в порядке кадров. Для `indexed` обязательна ровно одна активная палитра на каждый момент (минимум одна в наборе); `transparentIndex` определяет «пустые» пиксели и фон. Подробности — `10_COLOR_MANAGEMENT.md`.

### 4.8. DocumentSettings, Metadata

- `DocumentSettings` (документные, сохраняются): `grid`, `snapToGrid`, `backgroundColorPreference`, `onionSkinDefaults?`, `exportDefaults?`, `userData`.
- `DocumentMetadata`: `title`, `createdAt`, `modifiedAt`, `appVersion`, `custom` (JSON-словарь с ограничением глубины/размера; ключи — строки). Служебные поля (`id`, `revision`, `savedState`) не являются пользовательскими метаданными.

---

## 5. Правила изменения документа

1. **Только через транзакции Application API.** Прямые мутации `Document` из UI/MCP/плагинов запрещены; Core-модули получают `WriteView` только внутри `TransactionScope`.
2. **Иммутабельность опубликованных данных.** `DocumentSnapshot`, `SpriteSnapshot`, `CelContent`, `PixelBuffer`, `Palette` неизменяемы после публикации. Изменение = создание новых версий и замена ссылок в overlay/новой ревизии.
3. **Один писатель.** TransactionManager выдаёт lease; конфликтующие записи отклоняются (`WRITE_LEASE_HELD`). См. ADR-0005/0011.
4. **Атомарность.** Commit применяет весь `ChangeSet` или ничего; частично применённых изменений mainline не существует.
5. **Инварианты.** Проверяются до commit (и в конструкторах типов); нарушение → `INVALID_ARGUMENT`/`CONFLICT`/`CORRUPT_STATE`, транзакция не коммитится.
6. **Каждое изменение имеет источник** (`origin`: `ui`, `mcp`, `import`, `system`) и опциональные `taskId`/`transactionId` для аудита и UI.
7. **Undo-семантика.** Каждый commit с изменениями создаёт ровно одну запись истории (если не `noHistory` — только для внутренних миграций/восстановления, не доступно MCP). Изменения выделения, не меняющие пиксели/структуру, могут не учитываться в `savedState`, но фиксируются в истории (см. `09`).

---

## 6. Жизненный цикл документа

```
[Создание/Импорт] → Draft/Staging → Committed (revision >= 1) → Изменения (revisions++)
        │                                   │
        │                                   ├─ Сохранение (savedState = текущая запись/ревизия)
        │                                   ├─ Autosave/Журнал (checkpoint + committed tx)
        │                                   ├─ Закрытие (проверка несохранённых изменений)
        │                                   └─ Восстановление после сбоя
        └─ Ошибка импорта/создания → отчёт, документ не публикуется
```

**Состояния:**
- `Creating` — документ строится в памяти (например, при импорте/`create_document`), не видим другим читателям.
- `Open` — опубликован в Workspace; имеет `revision`; доступен для чтения/редактирования по правилам lease.
- `Closing` — запрещены новые транзакции; дожидаемся завершения текущих/отменяем; проверяется `savedState`.
- `Closed` — удалён из Workspace; runtime-история освобождается (после сохранения/отказа); при наличии несохранённых изменений закрытие требует `save` или `discard` (подтверждение).
- `Recovered` — результат восстановления (checkpoint + журнал) помечается как восстановленный; пользователь видит предупреждение; запись в файл — только явным сохранением.

**Создание (`create_document`):** принимает `CanvasSpec`, `colorMode`, опционально `background`, `initialPalette`, `name`; создаёт `Sprite` с одним слоем `Layer 1` (или фоном, если `background != transparent`), одним кадром с длительностью по умолчанию (политика; например, 100 мс), палитрой по умолчанию для Indexed (256 записей или явная палитра), пустой Selection. Возвращает `document_id`, `revision=1`.

**Открытие/импорт (`open_document`):** FileFormatEngine → `ImportPlan` → `DocumentBuilder` → новый `Document` с ревизией 1; ошибки не оставляют частично открытый документ (см. `11`).

**Сохранение (`save_document`):** сериализация `DocumentSnapshot` в `.pixora`; после успешной атомарной записи `savedState` обновляется; `savedState` в истории привязан к `undoEntryId`/ревизии. Ошибка сохранения не меняет `savedState`.

**Закрытие:** если `document` изменён относительно `savedState` и `save=true`, сначала выполняется сохранение; при `save=false`/ошибке — `UNSAVED_CHANGES` (для MCP) или диалог (UI). Закрытие с активной транзакцией → `WRITE_LEASE_HELD`/rollback по политике.

---

## 7. Сериализация и восстановление состояния

### 7.1. Сериализация `.pixora`

- Сериализуется **только закоммиченное состояние** (`DocumentSnapshot`): `DocumentMetadata` (без runtime), `Sprite` (canvas, слои, кадры, теги, палитры, cel’ы), `DocumentSettings`; выделение, lease, история, кэши, view-state **не сохраняются**.
- `CelContent` сериализуется по `ContentId` один раз (дедупликация linked cels); манифест ссылается на content chunks.
- Формат и миграции — `11_FILE_FORMAT_ENGINE.md`, ADR-0008.

### 7.2. Восстановление после сбоя (runtime)

- **Checkpoint + журнал:** периодически (по числу коммитов/времени/байтам — политика) AppHost сохраняет checkpoint (снимок документа в служебный каталог recovery) и дописывает в журнал закоммиченные транзакции после checkpoint. При падении восстановление = checkpoint + применение валидных записей журнала; проверка CRC/последовательности ревизий.
- **Autosave пользовательских файлов** (опционально): атомарная запись во временный `.pixora.autosave` рядом с рабочим каталогом/в app data; не перезаписывает оригинал.
- Восстановленный документ не перезаписывает исходный файл без явного `save_document`; в метаданных/UI помечается как recovered.
- В v1.0 recovery журнал локален для AppHost; для headless MCP-хоста работает аналогично в его workspace.

---

## 8. UML-диаграмма

См. `diagrams/document_model.mmd` (Mermaid `classDiagram`: `Document`, `Sprite`, `Layer`, `Frame`, `Cel`, `CelContent`, `PixelBuffer`, `FrameTag`, `PaletteSet`, `Palette`, `Selection`, `HistoryEntry`, `Transaction` и связи). В документе `03` намеренно не дублируется большой UML-текст; ключевые связи описаны в §2.

---

## 9. Инварианты и крайние случаи

- **Минимум один кадр и один слой** (создание не допускает пустой спрайт без слоёв; удаление последнего слоя запрещено — `LAST_LAYER`/`CONFLICT`; удаление последнего кадра запрещено — `LAST_FRAME`).
- **Удаление слоя** удаляет его cel’ы и (для группы) всех потомков; восстановление — через Undo. Фоновый слой нельзя удалить, не преобразовав документ (в v1.0 — `CONFLICT: BACKGROUND_LAYER_PROTECTED`; отдельная операция конвертации — P1).
- **Смена colorMode** (RGBA↔Indexed↔Grayscale) — отдельная операция с явной политикой преобразования пикселей/палитр и предупреждениями о потерях; не входит в MVP, кроме импорта.
- **Большие документы:** API не возвращает весь документ одним ответом (пагинация/секции); preview — ограниченного размера.
- **Совместное использование контента:** linked cels и история/кэши удерживают старые `PixelBuffer`; память освобождается, когда на `ContentId`/тайлы не остаётся ссылок (см. `04`, `09`, `18`).

---

## 10. Связанные ADR

ADR-0004 (модель документа и стабильные ID), ADR-0005 (транзакции), ADR-0006 (история/дельты), ADR-0008 (формат `.pixora`), ADR-0014 (clipping/группы).
