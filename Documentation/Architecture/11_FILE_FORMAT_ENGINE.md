# 11. File Format Engine: `.pixora`, импорт, экспорт и миграции

**ADR:** 0008 (формат `.pixora`), 0009 (API/Host — границы ФС), 0004 (модель документа). **Связанные документы:** `03_DOCUMENT_MODEL.md`, `04_PIXEL_ENGINE.md`, `10_COLOR_MANAGEMENT.md`, `13_MCP_ARCHITECTURE.md`, `16_MCP_SECURITY.md`.

---

## 1. Назначение и границы

File Format Engine — набор подключаемых адаптеров чтения/записи и служебных сервисов:

- **`FormatRegistry`** — реестр форматов (`FormatDescriptor`, `FormatReader`, `FormatWriter`), определение формата по сигнатуре/расширению, версия каталога;
- **собственный формат `.pixora`** — канонический формат проекта (единственный, который сохраняет **всю** модель документа без потерь);
- **форматы обмена**: PNG (чтение/запись), Sprite Sheet + JSON (запись; чтение — P1), ASE/ASEPRITE (чтение и запись с документированными ограничениями), GIF (запись; чтение — P1), палитровые кодеки (см. `10` §7);
- **ImportPlan / ExportPlan** — декларативные планы, отделяющие разбор файла от создания/изменения документа;
- **`MigrationRegistry`** — цепочка миграций версий `.pixora`;
- **FileService** (на уровне AppHost/Application) — доступ к ФС только через `WorkspaceRoot` grants, атомарная запись, артефакты.

**Границы:**

- Ядро (`core/formats`) работает с `ByteSource`/`ByteSink` (потоки/срезы), а не с путями ОС; выбор файла, проверка прав и атомарная замена файла — обязанность `FileService`/Application-слоя.
- Ядро не открывает URL, не ходит в сеть, не запускает внешние программы.
- Адаптеры форматов не вызывают Application API и не мутируют `Document`; импорт возвращает `ImportPlan` (или готовый `DocumentDraft`), экспорт читает `DocumentSnapshot`.

---

## 2. Контракты адаптеров

### 2.1. `FormatDescriptor`

```
FormatDescriptor {
  id: "pixora" | "png" | "sprite_sheet_json" | "aseprite" | "gif" | "gpl" | "act" | ...   // для палитр — PaletteCodec (10 §7)
  title, extensions: [".pixora", ...]
  mediaType: "image/x-pixora" | "image/png" | "image/gif" | "application/json" | "application/x-aseprite" | ...
  canRead, canWrite: bool
  magicSignatures: [{ offset, bytes, mask? }]       // для probe
  capabilities: { multiFrame?: bool, layers?: bool, animation?: bool, palettes?: bool, alpha?: bool, ... }
  readOptionsSchema?: JSONSchema                   // 2020-12
  writeOptionsSchema?: JSONSchema
  limits: { maxFileBytes, maxCanvas..., ... }      // дефолтные лимиты, поверх — политика
}
```

### 2.2. `FormatReader`

```
probe(headerBytes, fileName?) -> { formatId, confidence, hints? }
read(source: ByteSource, options, ctx: { limits, cancellation, progressSink }) -> Result<ImportResult, FormatError>
```

- `read` **потоковый** (читает по мере возможности, не требует весь файл в памяти, кроме случаев, когда формат это предполагает — например, PNG IDAT можно декодировать потоково).
- `ImportResult`:
  ```
  ImportResult {
    formatId, formatVersion?
    draft: DocumentDraft            // canvas, colorMode, layers, frames, cels, tags, palettes, settings, metadata, assets
    sourceInfo: { fileName?, fileBytes?, app?, version?, ... }   // для метаданных/аудита
    warnings: Warning[]             // код, сообщение, путь/позиция, критичность
    lossReport?: { ... }            // что не сохранено/преобразовано
    unresolvedLinks?: [...]         // для внешних ссылок (tilesets/external files)
  }
  ```
- `DocumentDraft` — неизменяемая заготовка документа (те же сущности, что `Document`, но без runtime-истории/lease); `DocumentBuilder` валидирует инварианты и публикует документ с `revision = 1`.
- Ошибка чтения → `FormatError { code, message, position?, details? }`; частично прочитанные данные **не** публикуются как документ. Режим `allowPartialImport=true` (только явно, для повреждённых файлов) возвращает `PARTIAL_IMPORT` с предупреждениями; по умолчанию — ошибка.

### 2.3. `FormatWriter`

```
write(snapshot: DocumentSnapshot, target: ByteSink, options, ctx) -> Result<ExportResult, FormatError>
```

- `snapshot` — закоммиченная ревизия (или явно собранный `RenderSnapshot` с учётом выбранного кадра/тега/слоёв для листов/GIF); экспорт **никогда** не читает staging-транзакцию другого владельца.
- `ExportResult { formatId, bytesWritten, warnings: Warning[], output: {kind: "file" | "artifact" | "bundle", files?: [{name, mediaType, bytes?}], artifactId?}, stats? }`.
- `ctx` содержит `limits`, `cancellation`, `progressSink`; writer обязан периодически проверять отмену и сообщать прогресс (для больших листов/GIF).
- Writer не пишет файлы сам: он пишет в `ByteSink`, предоставленный FileService (который реализует атомарную запись temp+rename).

### 2.4. Реестр и версионирование

- Встроенные адаптеры регистрируются при старте (`pixora`, `png`, `sprite_sheet_json`, `aseprite`, `gif`, палитровые кодеки). Сторонние расширения (P2) добавляются через тот же реестр (`20_EXTENSIBILITY.md`).
- Версия каталога (`formatsVersion`) и версии адаптеров доступны через Query API/`server/discover` (в `serverInfo`/instructions — без раскрытия внутренних деталей).
- Формат определяется `probe` по сигнатуре (приоритет), затем по расширению; для `.pal` — по сигнатуре (`JASC-PAL`/`RIFF`), для `.col` — по размеру; неизвестный/неподдерживаемый → `FORMAT_UNSUPPORTED`.

---

## 3. Конвейеры импорта и экспорта

### 3.1. Импорт/открытие (`open_document`, `import_*`)

```
open_document(path, options):
  1. Policy/FileService: путь относительный, внутри разрешённого root; канонизация (без .., без симлинк-выхода); проверка размера ≤ lim
  2. Чтение первых байт → FormatRegistry.probe → адаптер (или FORMAT_UNSUPPORTED)
  3. (если файл большой) задача TaskManager с прогрессом/отменой
  4. reader.read(ByteSource, options) → ImportResult (DocumentDraft + warnings + lossReport)
  5. DocumentBuilder: валидация инвариантов, назначение новых ID (doc_, lyr_, frm_, cnt_, ...)
  6. Публикация документа в Workspace (revision=1, savedState = initial, файл-источник связывается с документом)
  7. Событие DocumentOpened; ответ {document_id, revision:1, warnings, source_format, loss_report?}
  Ошибка на шаге 4–5 → документ не создаётся; частичные данные освобождаются.
```

- **Открытие `.pixora`** — основной путь; для него дополнительно: проверка контейнера/CRC/версий, миграции (§4.6), проверка целостности ссылок (`contentId`, `frameId`, `layerId`).
- **Повторное открытие того же файла:** если файл уже открыт в Workspace (по каноническому пути и `documentId` из `.pixora`), возвращается существующий `document_id` (и `alreadyOpen: true`) после проверки, что файл на диске не изменялся (mtime/размер/hash — политика). Иначе создаётся новый документ (или `FILE_CHANGED_ON_DISK`).
- **Импорт как операция над существующим документом** (например, PNG в текущий документ) — P1; в v1.0 импорт создаёт новый документ.
- **`documentId` в `.pixora`:** сохраняется в `META` как `documentId` (исходный ID); при открытии в другом workspace/хосте документ получает **новый runtime `documentId`**, а исходный сохраняется в метаданных (`sourceDocumentId`) — ID уникальны в пределах Workspace, а не глобально во времени. `[Р]`

### 3.2. Сохранение (`save_document`, `save_document_as`)

1. Проверка lease/прав; для `.pixora` берётся `DocumentSnapshot` текущей ревизии.
2. Writer сериализует снимок в `ByteSink` (temp-файл в **том же каталоге**, что и целевой, с уникальным суффиксом).
3. По завершении: flush/fsync (политика), проверка записанного (повторное чтение заголовка/TOC/CRC — быстрая валидация), атомарная замена (`rename`/`MoveFileEx` с заменой; на Windows — через `ReplaceFile`/rename после закрытия temp). При ошибке temp удаляется, целевой файл не изменяется.
4. `savedState` обновляется **после** успешной замены: `entryId = currentEntryId ?? "initial"`, `stateHash` снимка. `modifiedAt` документа обновляется (не является изменением содержимого; не создаёт запись истории).
5. Событие `DocumentSaved {documentId, path?, revision, savedRevision, artifact?}`.
6. **Автосохранение/recovery** — отдельный механизм (`03` §7.2, `09` §8): temp-файл `.pixora.autosave`/служебный каталог, не перезаписывает оригинал.

> **Почему temp+rename:** исключает повреждение существующего файла при сбое/отмене/переполнении диска; читатели никогда не видят частично записанный `.pixora`. `[Р]`

### 3.3. Экспорт (`export_*`)

- Экспорт **не меняет документ и историю**; он читает закоммиченный `DocumentSnapshot` (или рендерит через `Compositor` по snapshot) и пишет результат либо в разрешённый `WorkspaceRoot` (атомарно), либо в `Artifact Store` (возвращается `artifact_id` + `pixora://artifacts/...`). Для MCP по умолчанию рекомендуется artifact или путь относительно root, указанный в аргументах (см. `14`, `16`).
- **Источник кадров** для экспорта:
  - `frame` / `frame_index` — один кадр;
  - `tag_id`/`tag` — кадры тега в направлении тега (для GIF/листа);
  - по умолчанию — все кадры в текущем порядке `frames[]`.
- **Направление тега при экспорте:** `forward`/`reverse`/`ping_pong`/`ping_pong_reverse` разворачиваются в детерминированную последовательность кадров с учётом `repeat` только если `use_tag_repeat=true`; `repeat=0` в playback означает «бесконечно», но **экспорт не может быть бесконечным**: для `repeat=0` при `use_tag_repeat=true` используется `loop=1` (один цикл) и предупреждение `TAG_REPEAT_ZERO_AS_ONE`; явный параметр `loop` (для GIF: `0` = бесконечно) задаёт цикличность независимо от тега. `[Р]`
- **Прогресс/отмена/лимиты:** экспорт больших листов/GIF/ASE выполняется как задача (`TaskManager`), поддерживает отмену и лимиты (макс. размер листа, число кадров, байты, время). Превышение → `LIMIT_EXCEEDED` до записи целевого файла (temp удаляется).
- **Overwrite:** по умолчанию `overwrite=false`; существующий целевой файл → `FILE_EXISTS` (для UI — диалог; для MCP — подтверждение/явный флаг, см. `16`). `overwrite=true` требует scope/подтверждения по политике.

---

## 4. Формат `.pixora` (v1.0)

### 4.1. Цели проектирования

1. **Полнота:** сохраняет всю закоммиченную модель (`DocumentSnapshot`: canvas, слои/группы, кадры, cel’ы, linked cels через дедупликацию `ContentId`, теги, палитры, настройки, метаданные, зарезервированные assets).
2. **Надёжность:** контроль целостности (CRC32C), явные границы, устойчивость к усечению/повреждению, атомарная запись, быстрый отказ при несовместимой версии.
3. **Расширяемость:** chunked-контейнер, независимые версии контейнера и документа, неизвестные опциональные чанки сохраняются/пропускаются, цепочка миграций.
4. **Эффективность:** разреженные тайлы (пустые не пишутся), zlib-сжатие пикселей, дедупликация контента, потоковая запись/чтение.
5. **Независимость:** формат не является копией ASE/PSD; структура и кодеки — собственное решение Pixora (ADR-0008).

### 4.2. Общая структура файла

```
┌──────────────────────────────────────────────────────────────┐
│ Header (32 байта)                                            │
├──────────────────────────────────────────────────────────────┤
│ Chunk record 0  (META)                                       │
│ Chunk record 1  (DOCM)                                       │
│ Chunk record 2  (PLTE #0)                                    │
│ ...                                                          │
│ Chunk record k  (PIXL #n)                                    │
│ Chunk record …  (THMB, PREV, EXTN — опционально)             │
├──────────────────────────────────────────────────────────────┤
│ TOC (таблица чанков)                                         │
├──────────────────────────────────────────────────────────────┤
│ Footer (40 байт)                                             │
└──────────────────────────────────────────────────────────────┘
```

Все многобайтовые целые — **little-endian**; строки в JSON — UTF-8 (без BOM); смещения/длины — `uint64`; `fourcc` — 4 ASCII байта.

#### Header (32 байта)

| Смещение | Размер | Поле | Значение |
|---:|---:|---|---|
| 0 | 8 | `magic` | `50 49 58 4F 52 41 0D 0A` (`"PIXORA\r\n"`) |
| 8 | 2 | `container_major` | `1` |
| 10 | 2 | `container_minor` | `0` |
| 12 | 4 | `flags` | зарезервировано, `0` в 1.0 (неизвестные биты → `FORMAT_UNSUPPORTED` при критичности; в 1.0 — игнорировать с предупреждением, если `container_minor` выше) |
| 16 | 4 | `header_size` | `32` |
| 20 | 4 | `header_crc32c` | CRC32C байтов `[0..19]` (первые 20 байт) |
| 24 | 8 | `reserved` | `0` |

#### Chunk record

Каждый чанк записывается как непрерывная запись:

| Размер | Поле | Примечание |
|---:|---|---|
| 4 | `fourcc` | `META`, `DOCM`, `PLTE`, `PIXL`, `THMB`, `PREV`, `EXTN` |
| 4 | `index` | индекс чанка данного типа (0-based; для META/DOCM/THMB/PREV — 0) |
| 4 | `flags` | биты 0..1 — кодек: `0` = raw (stored), `1` = zlib (RFC 1950); биты 2..31 зарезервированы (`0`); бит 8 — `optional`: неизвестный чанк с этим битом можно пропустить (для неизвестных типов writer всегда ставит бит 8 = 1; критические чанки с неизвестным fourcc без бита optional → `FORMAT_UNSUPPORTED`) |
| 8 | `stored_length` | длина payload в файле (после сжатия), байт |
| 4 | `crc32c` | CRC32C **хранимого** payload (после сжатия) |
| … | `payload` | `stored_length` байт |

#### TOC

```
TOC {
  uint32 entry_count
  TOCEntry[entry_count]
}
TOCEntry (48 байт):
  fourcc[4], index u32, flags u32, reserved u32,
  record_offset u64,            // абсолютное смещение начала chunk record
  stored_length u64,
  uncompressed_length u64,      // 0, если unknown/raw? для raw = stored_length
  crc32c_payload u32,           // CRC32C хранимого payload
  uncompressed_crc32c u32       // CRC32C распакованного payload (для проверки после inflate)
```

- TOC не сжимается; её смещение и длина — в footer. Записи TOC отсортированы в каноническом порядке: `META`, `DOCM`, `PLTE` (по index), `PIXL` (по index), `THMB`, `PREV`, `EXTN`.
- `TOCEntry.index` совпадает с `index` в chunk record; дубликаты (`fourcc`,`index`) запрещены.

#### Footer (40 байт, последние 40 байт файла)

| Размер | Поле |
|---:|---|
| 8 | `toc_offset` |
| 8 | `toc_length` |
| 4 | `entry_count` |
| 4 | `flags` (0) |
| 4 | `toc_crc32c` (CRC32C байтов TOC) |
| 4 | `reserved` (0) |
| 8 | `magic` = `"PIXEND\r\n"` (`50 49 58 45 4E 44 0D 0A`) |

- Валидация: `file_size >= 32 + 40`; `toc_offset + toc_length == file_size - 40`; `toc_crc32c` совпадает; все `record_offset + 24 + stored_length <= toc_offset` (24 байта — заголовок chunk record: 4+4+4+8+4); каждый чанк в TOC имеет соответствующую запись с совпадающими полями.
- **CRC32C** (Castagnoli, полином `0x1EDC6F41`, отражённый `0x82F63B78`) используется для header, payload чанков (хранимого и распакованного), TOC. Реализация — табличная/аппаратная (CRC32C instruction) с одинаковым результатом.

### 4.3. Чанки

| FourCC | Обязательность | Содержимое | Кодек |
|---|---|---|---|
| `META` | Обязателен, ровно 1 | JSON-манифест контейнера | zlib или raw |
| `DOCM` | Обязателен, ровно 1 | JSON-модель документа | zlib или raw |
| `PLTE` | Обязателен, если есть палитры (≥1 на палитру) | Бинарные данные палитры | raw/zlib |
| `PIXL` | Для каждого `ContentId` (≥0) | Тайловые пиксели контента | raw/zlib |
| `THMB` | Опционален, ≤1 | PNG-миниатюра (например, первый кадр, ≤256 px по большей стороне) | raw (PNG уже сжат) |
| `PREV` | Опционален, ≤1 | PNG-превью первого кадра (1:1, RGBA8 или Indexed) | raw |
| `EXTN` | Опционален, ≤1 | JSON-расширения/чужеродные метаданные | zlib/raw |

#### `META` (JSON)

```json
{
  "pixora": { "container": "1.0", "documentFormat": 1 },
  "app": { "name": "Pixora", "version": "1.0.0" },
  "documentId": "doc_019...",
  "title": "Hero",
  "createdAt": "2026-12-19T10:00:00Z",
  "modifiedAt": "2026-12-19T10:05:00Z",
  "canvas": { "width": 64, "height": 64, "pixelRatio": { "w": 1, "h": 1 } },
  "colorMode": "rgba",
  "counts": { "layers": 3, "frames": 4, "cels": 9, "contents": 7, "tags": 1, "palettes": 1 },
  "contents": [
    { "contentId": "cnt_019...", "chunkIndex": 0, "format": "rgba8", "width": 64, "height": 64,
      "tileSize": 64, "tilesX": 1, "tilesY": 1, "presentTiles": 1, "pixelHash": "crc32c:..." }
  ],
  "palettes": [ { "paletteId": "pal_019...", "chunkIndex": 0, "entryCount": 16 } ],
  "chunks": [ { "fourcc": "META", "index": 0 }, { "fourcc": "DOCM", "index": 0 }, ... ],
  "features": { "required": ["pixora.core"], "optional": ["ui.thumbnails"] },
  "extensions": ["EXTN"]
}
```

> Иллюстрация сокращена: `...` в значениях/массиве `chunks` обозначает пропущенные элементы; реальный `META` всегда содержит полные списки `contents`, `palettes` и `chunks` без многоточий и валиден как строгий JSON.

- `documentFormat` — версия **модели документа** (независима от версии контейнера). Читатель: если `documentFormat > supportedDocumentFormat` → `FORMAT_UNSUPPORTED` (с деталями); если `documentFormat < supported` → применить цепочку миграций (`4.6`).
- `contents[]` связывает `contentId` с `PIXL`-чанком (`chunkIndex`) и параметрами; дубликаты `contentId` запрещены; каждый `PIXL`-чанк должен быть упомянут ровно один раз.
- `pixelHash` — CRC32C распакованного канонического представления пикселей контента (проверка целостности после декодирования; не заменяет CRC чанка).

#### `DOCM` (JSON)

```
DocumentModel {
  canvas: { width, height, pixelRatio: {w,h} }
  colorMode: "rgba" | "indexed" | "grayscale"
  colorSpace: "sRGB" | "linear-srgb" | "unspecified"
  layers: [ { id, parentId, kind, name, order, flags{visible,locked,background,continuous,collapsed},
              opacity, blendMode, clipping, userData? } ]            // плоский список, дерево по parentId
  frames: [ { id, durationMs } ]                                    // порядок = порядок воспроизведения
  cels:   [ { layerId, frameId, contentId, x, y, opacity, zIndex } ] // отсортированы по (layerId, frameId)
  tags:   [ { id, name, startFrameId, endFrameId, direction, repeat, color, userData? } ]
  palettes: [ { id, frameId, name?, source?, transparentIndex?, entryCount, chunkIndex } ]   // entries — в PLTE
  settings: { grid, snapToGrid, backgroundColorPreference, userData? }
  metadata: { title?, createdAt?, modifiedAt?, appVersion?, custom? }
}
```

- `blendMode` — строковое имя из 19 режимов (`05` §4.2); `direction` — `forward|reverse|ping_pong|ping_pong_reverse`.
- `cels` не содержат пикселей; `contentId` → `META.contents[]` → `PIXL`. Linked cels — несколько cel’ов с одним `contentId`.
- `x,y` cel’а — знаковые целые (`int32`), допускающие выход за холст (Move cel; см. `03` §4.5, `07` §7.11); при чтении значения не нормализуются (сохраняется позиция), рендер/экспорт клиппируют по холсту.
- JSON **канонический**: writer сериализует детерминированно (ключи объектов в лексикографическом порядке, без лишних пробелов, числа — целые где возможно, UTF-8 без BOM, переводы строк не используются вне строк); reader принимает любой валидный JSON (не полагается на порядок ключей/форматирование). Неизвестные поля в `DOCM`/`META` → ошибка `FORMAT_UNSUPPORTED` (для критических) или предупреждение `UNKNOWN_FIELD_IGNORED` (политика: в v1.0 неизвестные поля в DOCM считаются несовместимостью версии → `FORMAT_UNSUPPORTED`, т.к. `documentFormat` должен был измениться; неизвестные поля в `extensions`/`userData` сохраняются).

#### `PLTE` (бинарь)

```
PLTE {
  uint16 entry_count            // 1..256 (для indexed; до лимита политики для справочных)
  uint16 format                 // 0 = RGBA8
  uint8  transparent_index      // 0..255 или 0xFF = нет? — используем отдельное поле has_transparent
  uint8  has_transparent        // 0/1; при 1 transparent_index валиден
  uint8  reserved[2]            // 0
  Entry entries[entry_count]    // по 4 байта: R,G,B,A
}
```

- Имена записей и `name/source` палитры хранятся в `DOCM.palettes[]` (поле `entryNames?: string[]` — для совместимости; writer включает, если есть хотя бы одно имя).
- Порядок записей PLTE = индексы палитры. Уплотнённая упаковка (zlib) — по флагу кодека.

#### `PIXL` (бинарь)

Внутренний (распакованный) layout:

```
PIXL {
  uint8  pixel_format           // 1 = RGBA8, 2 = INDEXED8, 3 = GRAY8A
  uint8  empty_value            // «пустое» значение для дополнения краевых тайлов: Indexed8 = transparent_index контента; иначе 0
  uint16 tile_size              // 64
  uint16 tiles_x                // ceil(width / tile_size)
  uint16 tiles_y                // ceil(height / tile_size)
  uint32 width, height          // размеры контента
  uint32 present_count          // число присутствующих (непустых) тайлов
  // заголовок: 1+1+2+2+2+4+4+4 = 20 байт
  // present_count записей, отсортированных по (ty, tx):
  TileRecord {
    uint16 tx, ty
    // далее для каждого тайла: tile_size*tile_size*bpp байт,
    //   строки сверху вниз, слева направо; краевые тайлы дополнены «пустым» значением:
    //   RGBA8 (0,0,0,0), Indexed8 = empty_value, Gray8A (0,0)
  }
}
```

- Тайл хранится целиком 64×64 (даже краевой) — простая и детерминированная раскладка; пустые тайлы не пишутся (`present_count`). Payload `PIXL` сжимается как единый поток (кодек `zlib` в заголовке chunk record; writer использует детерминированный DEFLATE LZ77 + fixed/dynamic Huffman с stored-fallback, Stage 9).
- `pixel_format` определяет `bpp`: 4/1/2. Отсутствующие в карте тайлы читаются как пустые по палитре/`empty_value`; `empty_value` нужен только для детерминированного дополнения краевых тайлов (для Indexed8 — `transparent_index` контента; для RGBA8/Gray8A — 0).
- Валидация при чтении: `tile_size == 64` (или поддерживаемое значение; иное → `FORMAT_UNSUPPORTED`); `tiles_x*tiles_y` и `present_count` согласованы и не превышают лимиты (защита от «zip-бомб»/переполнений: лимит распакованного размера на контент и на документ); координаты тайлов в диапазоне, без дубликатов, отсортированы; после распаковки проверяется `uncompressed_length` и `uncompressed_crc32c`.

#### `THMB`, `PREV`, `EXTN`

- `THMB`/`PREV` — полноценные PNG-файлы (сигнатура PNG, IHDR…IEND), кодек `raw` (0); читатель может их игнорировать (это ускорители предпросмотра/проводника); при несовпадении с содержимым они не считаются источником истины (валидируются только как PNG; расхождение → предупреждение `THUMBNAIL_STALE`, не ошибка).
- `EXTN` — JSON `{ "extensions": { "<namespace>": <JSON> } }`: пользовательские расширения, сохранённые чужие метаданные (например, ASE User Data, не отображённые в модель), сведения о неизвестных опциональных чанках. Пространство имён обязательно (например, `ase.userData`, `org.example.plugin`); размер ограничен политикой. При чтении неизвестные расширения сохраняются в `Document.metadata.extensions` и записываются обратно без изменений.

### 4.4. Порядок записи и каноничность

- Writer пишет: `Header` → `META` → `DOCM` → `PLTE` (по порядку палитр в `DOCM.palettes`) → `PIXL` (по `chunkIndex` из `META.contents`, т.е. в порядке первого появления/сортировки по contentId — фиксируется: сортировка по `contentId` в лексикографическом порядке для детерминизма) → `THMB` → `PREV` → `EXTN` → `TOC` → `Footer`.
- При одинаковом `DocumentSnapshot` и версии writer’а байты файла **идентичны** (детерминированная сериализация, единая политика DEFLATE, канонический JSON, сортировка TOC/контентов). Это используется в golden-тестах и для сравнения состояний. `[Р]`
- `THMB`/`PREV`/`EXTN` опциональны и могут отсутствовать (например, при `fastSave=true` или в headless-сценариях); их наличие не влияет на модель.

### 4.5. Чтение, целостность и частичное восстановление

```
readPixora(bytes):
  1. Проверить header: размер, magic, container_major/minor, header_crc32c.
     major > поддерживаемой → FORMAT_UNSUPPORTED (details: supported/actual)
     minor > поддерживаемой → читать с предупреждением UNSUPPORTED_MINOR_VERSION (если major тот же)
  2. Проверить footer: magic, toc_offset/toc_length, entry_count, toc_crc32c, границы.
  3. Прочитать TOC; проверить каждую запись: границы, совпадение с chunk record header, уникальность (fourcc,index).
  4. Для каждого чанка: проверить stored_length, crc32c хранимого payload; распаковать (inflate с лимитом), проверить uncompressed_length и uncompressed_crc32c.
  5. META → проверить documentFormat; применить миграции к DOCM/PLTE/PIXL-описанию (4.6).
  6. DOCM + PLTE → модель; PIXL → ContentStore (по META.contents).
  7. Валидация инвариантов модели (ссылки, ID, порядок, палитры, cel'ы).
  Ошибка на шаге 1–6 → FORMAT_CORRUPT/FORMAT_UNSUPPORTED (с указанием, что именно повреждено).
```

**Режим частичного восстановления (`recoverPartial=true`):** если TOC/footer повреждены, но файл не усечён в начале, читатель сканирует chunk records последовательно от конца header (по `stored_length`), проверяет CRC каждого чанка, собирает валидные `META`/`DOCM`/`PIXL`/`PLTE` и пытается построить документ; отсутствующие/повреждённые контенты заменяются пустыми (с предупреждением `CONTENT_MISSING`/`CHUNK_CRC_MISMATCH`), результат помечается `recovered: true`; если `DOCM` или `META` не восстановимы — `FORMAT_CORRUPT`. Восстановленный документ открывается как recovered (только чтение? — нет, полноценный, но `savedState.lost = true`; сохранение только явным `save_document` в новый или тот же файл с подтверждением). `[Р]`

### 4.6. Версии и миграции

- **Две независимые версии:** `container` (структура header/TOC/chunk records/footer) и `documentFormat` (схема `DOCM`/`META`/`PLTE`/`PIXL`). Изменение раскладки контейнера увеличивает `container_major`; изменение схемы модели — `documentFormat`.
- **`MigrationRegistry`:** для `documentFormat` хранится цепочка миграций `N → N+1`; каждая миграция — чистая функция над промежуточным представлением (`DocumentModelIR`: JSON-структура + дескрипторы контентов), без обращения к ФС/сети. Миграции применяются последовательно от версии файла до текущей; на каждом шаге фиксируются предупреждения о потерях.
- **Правила совместимости:** reader поддерживает все прошлые версии `documentFormat` (в пределах политики `minSupportedDocumentFormat`); writer всегда пишет текущую. Файлы будущих версий не открываются (`FORMAT_UNSUPPORTED` с `actualDocumentFormat`/`supportedDocumentFormat` в деталях) — никаких «попыток угадать».
- **Неизвестные чанки:** TOC-чанки с неизвестным `fourcc`: если в `flags` установлен бит `optional` — пропускаются с предупреждением и (при пересохранении) сохраняются как есть в `EXTN`/неизвестные чанки (writer может переносить их байт-в-байт — политика; в v1.0 — пропуск с предупреждением и сохранение в `EXTN` как base64/bytes не практикуется; для собственных будущих расширений используется `EXTN`). Если бит `optional` не установлен → `FORMAT_UNSUPPORTED`. `[Р]`
- **Контент (`PIXL`) версионируется через `pixel_format`:** новые форматы пикселей добавляются с новыми значениями; неизвестный `pixel_format` → `FORMAT_UNSUPPORTED`.
- **Совместимость с палитрами/цветом:** при миграциях, меняющих цветовую модель, применяются детерминированные правила `10` §8.

---

## 5. Обменные форматы

### 5.1. PNG (чтение и запись)

**Чтение (импорт):**

- Поддерживаются PNG: bit depth 1/2/4/8 (расширение до 8 для indexed/grayscale) и **16 бит** (конвертация сэмплов в 8 бит с округлением; `tRNS` сравнивается по исходной 16-битной глубине), color types: 0 (gray), 2 (RGB), 3 (indexed + PLTE, tRNS), 4 (gray+alpha), 6 (RGBA). Interlace: **non-interlaced (0) и Adam7 (1)** для всех color types и глубин; иное значение interlace → `FORMAT_CORRUPT`. Writer по-прежнему пишет 8-бит без interlace (Stage 13).
- Обязательна проверка CRC чанков PNG, границ, лимитов (размеры, распакованный объём IDAT — защита от «zip-бомб»); ошибки → `FORMAT_CORRUPT`.
- Один PNG = один кадр, один слой (`Layer 1` / фон, если непрозрачный — политика: `background: "auto" | "transparent" | "color"`): 
  - color type 6/4 или tRNS → RGBA8 (или Gray8A для gray+alpha);
  - RGB без alpha → RGBA8 с A=255; опция `background` для прозрачных RGB (обычно белый) — `background: "white" | "black" | "transparent" | "#RRGGBB"` (по умолчанию white для color type 2/0);
  - indexed с PLTE/tRNS → **Indexed8** c палитрой из PLTE (tRNS → alpha записей; при наличии tRNS-индекса — `transparentIndex` = индекс с alpha 0, если он один; иначе alpha хранится в записях палитры); опция `preserve_indexed=true` (по умолчанию true; `false` — конвертировать в RGBA8 с предупреждением).
- Метаданные PNG (tEXt/iTXt/zTXt, pHYs, gAMA/sRGB/iCCP) — сохраняются в `metadata.extensions["png.*"]` (по возможности) или игнорируются с предупреждением; gAMA/iCCP не меняют цветовые формулы v1.0.

**Запись (экспорт):**

- Вход: `DocumentSnapshot` + target (`frame` по умолчанию первый; или `region`/весь кадр), composite через CPU-эталон (фон `transparent` по умолчанию; опция `background` — цвет или прозрачный).
- Режим вывода (`color_mode`):
  - `rgba` (по умолчанию): RGBA8 (color type 6), 8 бит; если composite полностью непрозрачен и `omit_alpha_if_opaque=true` → RGB8 (color type 2);
  - `indexed`: только если composite точен в индексах (все слои `normal`, opacity 255, без полупрозрачных записей, без смешения цветов) и `colorMode` документа `indexed`; пишет color type 3 + PLTE (+ tRNS для `transparentIndex`/alpha записей). Если композит требует смешения → `UNSUPPORTED_COLOR_MODE`/предупреждение и выбор RGBA (политика: ошибка при явном `color_mode="indexed"`, иначе авто-RGBA с предупреждением `INDEXED_EXPORT_FALLBACK`);
  - `grayscale` → Gray8A (type 4) при наличии альфы, иначе Gray (type 0); если в документе есть цветные пиксели (rgba-режим) — конвертация с `HUE_LOST` или ошибка (политика: явный `grayscale` разрешён с предупреждением).
- Параметры: `compression_level` (0..9, политика; по умолчанию средний), `scale` (целое ≥1, nearest-neighbor; по умолчанию 1), `frame`/`frame_index`, `region?`, `trim?` (P1), `overwrite` (на уровне FileService). Interlace не используется. Цветовой профиль: sRGB chunk не обязателен; при `colorSpace=sRGB` — опционально `sRGB` chunk (политика: не пишем по умолчанию).
- Потоковая запись: строки изображения генерируются из scene-тайлов/композитора и подаются в PNG-энкодер без хранения полного RGBA-холста (для больших холстов).

### 5.2. Sprite Sheet + JSON (запись; чтение — P1)

**Назначение:** экспорт кадров (или выбранного тега/слоя) в один PNG-лист + JSON-описание (собственная схема Pixora, совместимая по структуре с распространёнными форматами `hash`/`array`; в тестах проверяется нашим парсером; совместимость с внешними инструментами — по возможности, но не является контрактом).

**Параметры (`ExportSpriteSheetOptions`):**

| Параметр | Тип | По умолчанию | Описание |
|---|---|---|---|
| `type` | `horizontal` \| `vertical` \| `rows` \| `columns` \| `packed` | `horizontal` | Упаковка: горизонтально/вертикально/сетка rows×columns/columns×rows/упаковка «полками» (shelf) |
| `columns`, `rows` | int ≥1 | — | Для `rows`/`columns` (если заданы оба — ошибка `INVALID_ARGUMENT`; для `columns` число строк вычисляется) |
| `border_padding` | int ≥0 | 0 | Отступ от краёв листа |
| `shape_padding` | int ≥0 | 0 | Отступ между кадрами |
| `inner_padding` | int ≥0 | 0 | Доп. отступ внутри ячейки вокруг кадра (симметрично) |
| `trim` | bool | false | Обрезка прозрачных краёв каждого кадра (с `spriteSourceSize`/`sourceSize`) |
| `trim_by_grid` | bool | false | Обрезка по сетке (P1) |
| `extrude` | int ≥0 | 0 | Дублирование краевых пикселей кадра наружу (защита от bleed) |
| `ignore_empty` | bool | false | Пропускать полностью пустые кадры |
| `scale` | int ≥1 | 1 | Целочисленный nearest-масштаб |
| `power_of_two` | bool | false | Дополнить лист до степени двойки (прозрачным) |
| `frames` | выбор | все кадры | `frame_ids[]` / `frame_indices[]` / `tag_id` (с учётом направления и `use_tag_repeat`) |
| `layer` | LayerId? | — | Экспорт только указанного слоя (или `split_layers` — P1) |
| `data_format` | `hash` \| `array` | `hash` | Формат JSON |
| `image_filename` | string | `<basename>.png` | Имя PNG в JSON (`meta.image`) |
| `split_tags` / `split_layers` | bool | false | Несколько листов/секций (P1; в v1.0 отклоняется `UNSUPPORTED_PARAMETER` при true) |
| `merge_duplicates` | bool | false | Дедупликация одинаковых кадров по содержимому (P1) |
| `filename_format` | string? | — | Шаблон имён кадров в JSON (по умолчанию `<title> <index>.png` или `frame_<index>` — фиксируется) |

- **Упаковка:** для `horizontal`/`vertical`/`rows`/`columns` раскладка детерминирована; для `packed` используется детерминированный shelf-алгоритм: кадры сортируются по невозрастанию высоты, затем по невозрастанию ширины, затем по исходному индексу; полка (shelf) заполняется слева направо до ширины, равной `max(ширина самого широкого кадра, ceil(sqrt(суммарной площади * 1.2)))` (политика; итоговая ширина/высота минимизируются перебором нескольких ширин полок с детерминированным выбором по (площадь, высота, ширина)). Точный алгоритм фиксируется в `18_PERFORMANCE_ARCHITECTURE.md`/тестах; главное — детерминизм и отсутствие пересечений. `[Р]`
- **Рендер кадров:** композит каждого кадра (для `layer` — только этот слой с учётом его свойств; reference-слои исключаются по умолчанию), фон — прозрачный (или `background` опция); onion/preview не входят; масштаб nearest; extruded-пиксели дублируют крайние пиксели ячейки.
- **JSON (hash):**
  ```json
  {
    "frames": {
      "hero 0.png": {
        "frame": { "x": 0, "y": 0, "w": 64, "h": 64 },
        "rotated": false, "trimmed": false,
        "spriteSourceSize": { "x": 0, "y": 0, "w": 64, "h": 64 },
        "sourceSize": { "w": 64, "h": 64 },
        "duration": 120
      }
    },
    "meta": {
      "app": "Pixora", "version": "1.0.0", "image": "hero.png",
      "format": "RGBA8888", "size": { "w": 256, "h": 64 }, "scale": 1,
      "frameTags": [ { "name": "idle", "from": 0, "to": 3, "direction": "forward", "color": "#a7f070" } ],
      "layers": [ { "name": "Layer 1", "opacity": 255, "blendMode": "normal" } ]
    }
  }
  ```
  - `meta.app` = `"Pixora"`, `version` = версия Pixora; `format` — `RGBA8888`, `RGB888`, `INDEXED8` (по режиму PNG). Направления тегов в JSON: `forward`, `reverse`, `pingpong`, `pingpongreverse` (или собственные имена — фиксируется: используем `forward|reverse|ping_pong|ping_pong_reverse` в Pixora-JSON; для совместимости с инструментами, ожидающими `pingpong`, предусмотрена опция `legacy_direction_names=false` по умолчанию… — **решение:** в Pixora-JSON v1 используем собственные имена (`ping_pong`, `ping_pong_reverse`); маппинг в сторонние форматы — задача будущих адаптеров). `[Р]`
- **Результат:** два файла (PNG и JSON) в одном каталоге (или artifact-bundle `{png: artifactId, json: artifactId}`); оба пишутся атомарно (temp+rename); при ошибке записи второго файла первый не оставляется «полуобновлённым» (сначала оба temp, затем переименование; при сбое — удаление temp и, если возможно, откат первого переименования; иначе предупреждение/ошибка `EXPORT_FAILED` с деталями). Для artifact-режима оба файла живут в Artifact Store.

### 5.3. ASE/ASEPRITE (чтение и запись)

**Импорт** (формат ASE/ASEPRITE — по открытой спецификации формата):

- Проверка header (magic `0xA5E0`, размер файла, число кадров, размеры холста, color depth, transparent index, pixel ratio, blend mode legacy), frame headers (magic `0xF1FA`, число чанков, длительность), границ всех чанков; неизвестные чанки пропускаются по `size` с предупреждением (журнал).
- **Цветовые режимы:** RGBA (32 bpp), Grayscale (16 bpp → Gray8A + при экспорте обратно 16 bpp), Indexed (8 bpp с палитрой; поддержка палитр >256 записей — big palette — через chunk `0x2019`, индексы 8-битные; дополнительные записи справочной палитры за пределами 256 сохраняются в `Palette.entries` с лимитом политики или в `metadata.extensions`).
- **Слои:** image/group/tilemap; дерево по `child level`; флаги (visible, editable→locked, background, continuous, reference, collapsed); opacity; blend mode (маппинг на 19 режимов Pixora; неизвестный/неподдерживаемый — `normal` + предупреждение `BLEND_MODE_APPROXIMATED`, исходное значение сохраняется в `userData.ase.blendMode`); clipping (флаг слоя — переносится в `clipping`; при несовместимых комбинациях zIndex/clipping — нормализация с предупреждением, см. `06` §7); UUID слоя (если есть — сохраняется в `userData.ase.uuid`).
- **Cel’ы:** все 4 типа: raw (0), linked (1), compressed image zlib (2), compressed tilemap (3). Двухпроходное чтение: сначала все cel’ы, затем разрешение linked-ссылок (`frame_pos` — абсолютный 0-based индекс кадра; ссылка может указывать вперёд). Маппинг linked cel’ов ASE → Pixora: **важно:** в ASE linked cel разделяет CelData (включая позицию/opacity), в Pixora linked cels разделяют только `contentId`, а placement копируется в каждый cel. Поэтому при импорте linked cel’а ASE позиция/opacity берутся из разрешённого CelData и фиксируются в целевом cel’е; при экспорте linked cel (type 1) пишется только если placement (x,y,opacity,zIndex) совпадает с целевым более ранним cel’ом того же слоя и контент общий; иначе — type 2 (compressed image). Это сохраняет визуальную идентичность и не создаёт ложных связей. `[Р]`
- zIndex cel’а переносится (`zIndex`); позиции cel’а — знаковые (int16 в ASE; отрицательные допустимы, см. Move cel).
- **Кадры:** длительность из frame header (0 → speed из header, если speed > 0; иначе политика/ошибка `FORMAT_CORRUPT`); порядок кадров сохраняется.
- **Палитры:** chunk `0x2019` (RGBA, имена, диапазоны изменений); старые `0x0004`/`0x0011` — fallback; per-frame палитры → `PaletteSet` с привязкой к `frameId`; `transparentIndex` из header (для indexed). Палитра без изменений в последующих кадрах не дублируется.
- **Теги:** `0x2018` (имя, from/to, direction, repeat, цвет legacy RGB) + User Data тега (актуальный цвет RGBA, если есть). В Pixora `repeat=0` означает «бесконечно в playback»; маппинг: ASE repeat 0 → Pixora 0, N>0 → N. Направления: ASE `forward=0, reverse=1, pingpong=2, pingpong_reverse=3` → имена Pixora. Теги с границами за пределами кадров → `FORMAT_CORRUPT`/корректировка с предупреждением (политика: ошибка).
- **User Data (`0x2020`)** для спрайта/слоёв/cel’ов/тегов/слайсов/тайлсетов/тайлов: сохраняется в `userData.ase`/`metadata.extensions["ase.userData"]`; properties-словарь — как JSON (с преобразованием типов; специальные типы, не представимые в JSON, — с потерей/предупреждением).
- **Slices (`0x2022`), Tilesets (`0x2023`), External Files (`0x2008`):** сохраняются в `Sprite.assets` (slices/tilesets) и `metadata.extensions["ase.*"]` как непрозрачные структуры для round-trip; tilemap-слои/тайлы импортируются как `kind="tilemap"` с сохранением ссылок на tileset; редактирование tilemap в v1.0 не поддерживается, рендер tilemap-слоя — через декодирование тайлов (если tileset встроенный/доступный; иначе слой пропускается с предупреждением `TILEMAP_UNRESOLVED`). Внешние ссылки (external files) не загружаются из ФС без разрешения/вообще в v1.0; ссылки сохраняются, неразрешённые — предупреждение.
- **Color Profile (`0x2007`):** sRGB/fixed gamma → `colorSpace` (`sRGB`/`unspecified` + сохранение параметров в `extensions`); ICC-профиль — непрозрачные байты в `extensions["ase.colorProfile"]` (не применяется к рендеру v1.0).
- **Mask chunk (`0x2016`)** игнорируется с предупреждением; deprecated `0x2021` — `FORMAT_UNSUPPORTED`/предупреждение.
- **Лимиты:** размер файла, число кадров/слоёв/cel’ов, распакованный объём, размеры холста, глубина вложенности групп; защита от переполнений при чтении zlib (потоковый inflate с лимитом). Превышение → `LIMIT_EXCEEDED`/`FORMAT_CORRUPT`.
- **Опции импорта:** `keep_groups` (по умолчанию true; false — «ungroup all» с пересчётом opacity? — без пересчёта, дети переносятся в корень в порядке обхода, свойства группы теряются с предупреждением `GROUP_PROPERTIES_DROPPED`), `import_tilemaps` (по умолчанию true), `preserve_indexed` (по умолчанию true; false → конвертация в RGBA с предупреждением), `allow_partial` (по умолчанию false).

**Экспорт `.aseprite`:**

- Поддерживается экспорт документов `rgba`, `indexed`, `grayscale`; canvas, pixelRatio, слои/группы (порядок снизу вверх, `child level`), имена, видимость, locked→editable=0, continuous, background, reference, opacity, blendMode (обратный маппинг; `normal` для несовместимых — все 19 режимов Pixora соответствуют режимам ASE; для отсутствующих в ASE — `normal` + предупреждение), clipping, cel’ы с позициями (в пределах int16; выход за диапазон → `LIMIT_EXCEEDED`/clamp с предупреждением — **ошибка** `VALUE_OUT_OF_RANGE` лучше, чем тихая потеря), opacity, zIndex; cel type 2 (zlib) или type 1 (linked), если контент и placement совпадают с более ранним cel’ом того же слоя.
- Палитра: chunk `0x2019` (RGBA + имена) для всех палитр; `transparent_index` в header для indexed; при >256 записях (справочная палитра) — big palette flag + `0x2019`, индексы ограничены 0..255 (контент indexed всегда 0..255); палитры по кадрам — chunk в соответствующем кадре.
- Теги: `0x2018` + User Data (цвет RGBA); direction/repeat по модели; `repeat=0` пишется как 0.
- User Data, slices, tilesets, extensions ASE (если были импортированы) — записываются обратно; собственные расширения Pixora — в User Data/`EXTN`? В ASE — в User Data спрайта (пространство имён `pixora`) или теряются с предупреждением; в v1.0: `metadata.custom`/`userData` записываются как ASE properties/user data, где представимо; иначе — предупреждение `METADATA_NOT_EXPORTED`.
- Цветовой профиль: sRGB — chunk Color Profile; ICC из extensions — если есть, пишется обратно.
- Порядок чанков — как в кодировщике ASE (для совместимости): в первом кадре: External Files (если нужны), Color Profile, Palette, User Data спрайта, Tilesets, Tags (+User Data), Layers, Slices, затем cel’ы; в последующих кадрах — Palette (при смене), cel’ы. `file_size` и размеры чанков/кадров патчатся по завершении; проверка `tell()==end`.
- **Ограничения экспорта (v1.0):** reference-слои с precise bounds — пишутся как image-слои с флагом reference (Cel Extra при наличии precise bounds — P1); группы с clipping-детьми, несовместимые с правилами ASE, нормализуются с предупреждением; tilemap-слои без исходного tileset не экспортируются (`UNSUPPORTED_LAYER`/предупреждение и пропуск? — **ошибка** `UNSUPPORTED_LAYER` при явном экспорте документа с несериализуемым tilemap-слоем, чтобы не терять данные молча; политика может разрешить `skip_unsupported_layers=true`). `[Р]`
- **Проверка:** round-trip Pixora → ASE → Pixora (модель/рендер) и импорт валидных `.aseprite`-файлов (включая `sample.aseprite` из тестовых фикстур); экспорт проверяется round-trip и соответствием открытой спецификации формата.

### 5.4. GIF (запись; чтение — P1)

**Экспорт анимированного GIF89a:**

- **Источник кадров:** выбор `frames`/`tag_id`/все кадры; направление тега разворачивается в последовательность (см. §3.3); `loop` (0 = бесконечно, N = число повторов; по умолчанию 0 — бесконечный цикл; NETSCAPE2.0 application extension); `use_tag_repeat` (по умолчанию false).
- **Размер:** canvas (или `scale` nearest ≥1); по умолчанию кадры полные, disposal method: `2` (restore to background) при наличии прозрачности/смещения, иначе `1` (do not dispose). Опционально `optimize_frames=true` (Stage 13): если в последовательности нет переходов «непрозрачный → прозрачный», кадры после первого кодируются изменённым прямоугольником (disposal 1, неизменённые пиксели — прозрачный индекс; идентичный кадр — 1×1 skip-кадр), палитра резервирует прозрачный индекс; при наличии стираний — автоматический fallback на полные кадры. Прозрачный цвет: один индекс, зарезервированный под прозрачность.
- **Задержка:** GIF хранит delay в 1/100 с (целое, 0..65535). `delay_cs = clamp(round(durationMs / 10), 1, 65535)`; если `durationMs % 10 != 0` — предупреждение `GIF_DELAY_ROUNDED` (с фактическим значением); `durationMs < 10` → delay=1 (10 мс) с предупреждением; `durationMs > 655350` → ограничение/ошибка (в Pixora durationMs ≤ 65535 → максимум 6553.5 с = 6554 cs — в пределах). 
- **Палитра и квантование:** 
  - если все кадры используют ≤ 255 цветов (плюс 1 прозрачный) — точная глобальная палитра (без потерь);
  - иначе — на каждый кадр локальная палитра ≤ 255 цветов + прозрачный, квантование median cut (`10` §8.2); дизеринг: `dither: "none"` (default), `"floyd_steinberg"` (диффузия ошибки) или `"bayer"` (упорядоченный 4×4); предупреждение `COLORS_REDUCED` со статистикой;
  - опция `palette: "global" | "per_frame" | "auto"` (по умолчанию `auto`: global, если возможно, иначе per-frame).
- **Параметры:** `loop` (int ≥0, default 0), `frames`/`tag_id`, `scale` (≥1, default 1), `background` (transparent по умолчанию; цвет — тогда без прозрачного индекса, если не требуется), `dither` (`none|floyd_steinberg|bayer`), `optimize_frames` (bool, default false), `max_colors` (2..256, default 256), `overwrite`, `fps?` — нет: длительности берутся из кадров (никаких «fps»-переопределений в v1.0).
- **Ограничения:** макс. число кадров, размеры (ширина/высота GIF ≤ 65535, но политика ниже), суммарный объём, время; отмена и прогресс. Пустой/нулевой размер → `INVALID_ARGUMENT`.
- **Импорт GIF** (первый кадр/анимация) — P1; в v1.0 `open_document` для `.gif` возвращает `FORMAT_UNSUPPORTED` (или `import_static_frame` — P1).

---

## 6. Ошибки, лимиты и предупреждения

### 6.1. Коды ошибок

| Код | Когда | `retryable` |
|---|---|---|
| `FORMAT_UNSUPPORTED` | Неизвестный/неподдерживаемый формат, версия контейнера/документа выше поддерживаемой, неподдерживаемая функция (interlace, 16-бит PNG, GIF-импорт, tilemap без tileset) | false |
| `FORMAT_CORRUPT` | Неверная сигнатура/структура, CRC не совпал, усечение, невалидный JSON, переполнение границ, zlib-ошибка | false |
| `INVALID_IMPORT_RESULT` | Модель после импорта нарушает инварианты (ошибка адаптера/файла) | false |
| `PARTIAL_IMPORT` | Только при `allowPartialImport=true` и наличии потерь (возвращается как успешный результат с `warnings`/`recovered` или как ошибка — **решение:** успешный `ImportResult` с `warnings` и `flags.partial=true`; код используется в `warnings[].code`) | — |
| `FILE_NOT_FOUND` / `FILE_EXISTS` / `FILE_CHANGED_ON_DISK` / `PERMISSION_DENIED` (ФС-уровень) | Ошибки FileService | `FILE_CHANGED_ON_DISK` — true (перечитать); `FILE_EXISTS` — false (нужен overwrite/новое имя) |
| `PATH_NOT_ALLOWED` | Путь вне разрешённых workspace roots, абсолютный путь от MCP, выход через `..`/симлинк | false |
| `LIMIT_EXCEEDED` | Файл/холст/кадры/распакованный объём/лист/память превышают лимиты политики | false |
| `EXPORT_FAILED` | Сбой записи/кодирования/атомарной замены (диск, I/O) | true (если причина временная) |
| `UNSUPPORTED_LAYER` | Слой нельзя представить в целевом формате (tilemap без tileset и т.п.) | false |
| `CANCELLED` | Экспорт/импорт отменён | false |
| `UNSUPPORTED_PARAMETER` | Параметр зарезервирован (P1) и не поддерживается в v1.0 | false |

### 6.2. Предупреждения (`warnings[]`)

`Warning { code, message, path?/chunk?, severity: "info"|"warning"|"loss", details? }`. Основные коды: `UNKNOWN_CHUNK_SKIPPED`, `UNSUPPORTED_MINOR_VERSION`, `BLEND_MODE_APPROXIMATED`, `GROUP_PROPERTIES_DROPPED`, `TILEMAP_UNRESOLVED`, `EXTERNAL_FILE_UNRESOLVED`, `ALPHA_DROPPED`, `HUE_LOST`, `COLORS_REDUCED`, `GIF_DELAY_ROUNDED`, `TAG_REPEAT_ZERO_AS_ONE`, `TAG_REMOVED`, `INDEXED_EXPORT_FALLBACK`, `THUMBNAIL_STALE`, `CHUNK_CRC_MISMATCH`, `CONTENT_MISSING`, `RECOVERY_PARTIAL`, `METADATA_NOT_EXPORTED`, `CLIPPING_ZINDEX_NORMALIZED`, `LINKED_CEL_DETACHED` (при экспорте linked с несовпадающим placement — не предупреждение, а нормальная запись type 2; код не нужен).

### 6.3. Лимиты (политики, не perf-обещания)

`maxFileBytes` (импорт), `maxCanvasPixels`/`maxCanvasSide`, `maxFrames`, `maxLayers`, `maxCels`, `maxContents`, `maxUncompressedBytes` (на файл/контент), `maxSpriteSheetPixels`, `maxGifFrames`, `maxGifPixels`, `maxPaletteEntries` (для справочных), `exportTimeoutMs`, `maxWarnings`. Все — конфигурация; при превышении операция отклоняется до выделения чрезмерной памяти (`LIMIT_EXCEEDED`).

---

## 7. Безопасность файловых операций

(Подробно — `16_MCP_SECURITY.md`; здесь — обязанности FileService.)

- **Workspace roots:** каждый principal (MCP-сессия/агент) имеет список разрешённых корней; пути от агента — только относительные (POSIX- или ОС-разделители нормализуются), без абсолютных путей, без `..`-выхода, без NUL/устройств; канонизация (`realpath`) и проверка, что итоговый путь (включая символические ссылки) остаётся внутри root.
- **Чтение/запись:** только файлы, явно разрешённые политикой (расширения/форматы); никаких исполняемых файлов/автозапуска; временные файлы — в пределах того же каталога/разрешённой зоны; права на запись проверяются до экспорта.
- **Overwrite/удаление:** по умолчанию запрещены; требуют явного флага + scope/подтверждения; для MCP destructive-операции — через механизм подтверждений (`16`).
- **Лимиты и таймауты:** см. §6.3; защита от decompression bomb (лимит распаковки до выделения памяти, потоковый inflate); защита от переполнений целочислений при разборе (`width*height*bpp`).
- **Артефакты:** Artifact Store имеет TTL/лимит объёма; `artifact_id` непрозрачен; доступ к артефактам — по principal/политике; имена файлов артефактов генерируются хостом (не из пользовательского ввода без санитизации).
- **Аудит:** открытие, сохранение, экспорт, перезапись, отказ по правам — события аудита с `principalId`, относительным путём, `documentId`, `taskId`, результатом.

---

## 8. Тестирование (кратко)

- **`.pixora`:** golden-байты для фиксированного документа; round-trip snapshot → save → open → snapshot (равенство модели + рендера); CRC-повреждение в header/TOC/payload каждого типа; усечение файла на разных позициях; неизвестный опциональный чанк; неизвестный критический чанк; будущая версия container/document; цепочка миграций (фикстуры старых версий); recovery-режим; пустые тайлы/разреженность/linked cels/отрицательные x,y; zip-bomb лимиты; детерминизм (два запуска — одинаковые байты).
- **PNG:** чтение всех color types (8 бит), tRNS, indexed, некорректные CRC/усечение; экспорт RGBA/RGB/Indexed/Gray; сравнение с эталонным декодером; потоковость/отмена.
- **Sprite Sheet:** раскладки horizontal/vertical/rows/columns/packed; padding/extrude/trim/scale/power_of_two; JSON hash/array; равенство пикселей листа композиту кадров; детерминизм упаковки.
- **ASE:** импорт `sample.aseprite` и синтетических фикстур (все color modes, группы, linked cel’ы вперёд/назад, zIndex, палитры по кадрам, теги, user data, tilesets/slices); повреждённые/усечённые файлы; round-trip Pixora → ASE → Pixora (модель/рендер; документированные потери — в warnings); экспорт linked cel только при совпадении placement.
- **GIF:** число кадров/задержки/loop/disposal; палитра ≤255 цветов — без потерь; >255 — квантование + предупреждения; прозрачность; отмена/лимиты; проверка сторонним декодером в тестовом окружении (если доступен) — как дополнительный, не единственный критерий.
- **Палитровые кодеки:** см. `10` §11.
- **Безопасность:** path traversal/симлинки/абсолютные пути; overwrite по умолчанию; лимиты; аудит-события.
- **Fuzz/property:** случайные байты/усечения для каждого reader’а — только структурированные ошибки, без падений и OOM.

См. `19_TESTING_ARCHITECTURE.md`.

---

## 9. Связанные ADR

ADR-0008 (`.pixora`: chunked-контейнер, JSON-манифест, zlib, CRC32C, версии/миграции, атомарная запись), ADR-0004 (модель документа и маппинг форматов), ADR-0009 (границы FileService/Application API), ADR-0010/0016 (расширяемость адаптеров).
