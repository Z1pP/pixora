# IADR-0002. Решения этапа P1: модель, Pixel Engine, цвет и `ModelIr`

- **Статус:** Accepted (19.12.2026)
- **Область:** `pixora-core::model`, `pixora-core::pixel`, `pixora-core::color`, `ModelIr`
- **Связанные документы:** [`P1_PLAN.md`](../P1_PLAN.md), [`P1_CORE_REPORT.md`](../P1_CORE_REPORT.md), `Documentation/Architecture/03_DOCUMENT_MODEL.md`, `04_PIXEL_ENGINE.md`, `10_COLOR_MANAGEMENT.md`, `11_FILE_FORMAT_ENGINE.md` §4.3, ADR-0001…0003, ADR-0004, ADR-0013, ADR-0014
- **Связанные IADR:** IADR-0001 (стек/нулевые зависимости)

---

## 1. Контекст

Архитектурные документы и план P1 в нескольких местах описывают одно и то же свойство в разных сущностях или допускают разные формы представления:

- `backgroundPreference` указан и в `CanvasSpec` (`03` таблица §1, ADR-0004 §4.1, P1-01), и в `DocumentSettings` (`03` §4.8, `DOCM.settings.backgroundColorPreference` в `11` §4.3);
- `grid` указан и в `Sprite` (ADR-0004 §4.1, P1-01), и в `DocumentSettings` (`03` §4.8), при этом в `DOCM` он сериализуется в `settings.grid`;
- `DOCM.palettes[]` в `11` §4.3 ссылается на `PLTE`-чанки и `chunkIndex`, а P1-07 явно требует включить записи палитр в `ModelIr` (hex + name) без контейнера;
- в P1 нет `.pixora`-контейнера и `META`, но нужны дескрипторы контентов и версия модели;
- архитектура описывает `TileRef = u32` или `Arc<Tile>`, refcount тайлов и контентов, а также CoW-черновик без изменения базового буфера.

Ниже зафиксированы решения, принятые при реализации P1, чтобы последующие этапы (P2 — история/рендер, P6 — форматы) имели однозначный контракт.

---

## 2. Принятые решения

### 2.1. Владение `backgroundPreference` и `grid`

- **`CanvasSpec` = `{ width, height, pixel_ratio }`.** `background_preference` хранится только в `DocumentSettings.background_preference` (`BackgroundPreference::{Transparent, Checker, Color(Rgba8)}`). Это соответствует `DOCM.settings.backgroundColorPreference` и устраняет дублирование состояния.
- **`GridSpec` хранится только в `Sprite.grid`.** `DocumentSettings` содержит `snap_to_grid`, `background_preference`, `user_data`. При сериализации `ModelIr` `grid` записывается в `settings.grid` (как в `DOCM`), рядом с `snapToGrid`, `backgroundColorPreference`, `userData`.
- **Отклонение:** от формулировки P1-01 `CanvasSpec { ..., background_preference }` и от `DocumentSettings { grid, ... }`; функциональность сохранена, дублирование устранено, wire-имена `DOCM` соблюдены.

### 2.2. `ModelIr` (P1)

- Версия схемы — `documentFormat: 1` (`DOCUMENT_FORMAT_VERSION`).
- `ModelIr` — каноническое промежуточное представление без пикселей и без контейнера:
  - `canvas`, `colorMode`, `colorSpace`, `layers`, `frames`, `cels`, `tags`, `palettes`, опциональный `activePaletteId`, `contents`, `settings`, `metadata`.
  - **Слои** сериализуются в каноническом DFS-порядке (корень, затем потомки; siblings по `order`, tie — `id`). **Кадры** сохраняют порядок воспроизведения. **Cel’ы** сортируются по `(индекс кадра, ранг слоя в каноническом дереве, layerId, frameId)`. **Палитры** — по позиции кадра; **контенты** — по `contentId`. Теги сохраняют порядок документа.
  - **Записи палитр** встраиваются в `palettes[].entries` как `{ "color": "#RRGGBB" | "#RRGGBBAA", "name"?: string }`. `transparentIndex` присутствует только для indexed-палитр. Это отклонение от `DOCM`/`PLTE` (P1-07), снимается в P6 при реализации контейнера; при изменении формы записей следует увеличить `documentFormat`.
  - **`activePaletteId`** — необязательное поле верхнего уровня (сохраняет `PaletteSet.active_palette_id`; в `DOCM` не входило).
  - **`contents[]`** — дескрипторы `{ contentId, format, width, height }`, отсортированные по `contentId`, только для контентов, на которые ссылаются cel’ы. Сами пиксели в IR не входят (`PIXL` — P6). При восстановлении `into_document` дескрипторы сверяются с `ContentStore`; лишние контенты в store допустимы.
  - **`metadata.extensions`** — необязательный JSON-объект (наряду с `title`, `createdAt`, `modifiedAt`, `appVersion`, `custom`).
- **Строгость парсинга:** неизвестное поле в любом объекте IR → `FORMAT_UNSUPPORTED` (`details.path`, `details.field`); отсутствующее обязательное поле, неверный тип или неверное строковое значение → `INVALID_ARGUMENT` (`details.path`); число вне диапазона → `VALUE_OUT_OF_RANGE`; `documentFormat > 1` → `FORMAT_UNSUPPORTED` с `actualDocumentFormat`/`supportedDocumentFormat`; `documentFormat = 0` → `INVALID_ARGUMENT`. После разбора и канонизации выполняются валидаторы модели.
- **Канонизация:** `ModelIr::to_json` и `from_json` канонизируют порядок коллекций; `to_json_string()` детерминирован (ключи по алфавиту, без пробелов). `from_json_with_policy`, `into_document_with_policy` позволяют передать тестовую политику; варианты без `_with_policy` используют `Policy::production_defaults()`.

### 2.3. Контент и тайлы

- **`CelContent`** инкапсулирует `id`, `format`, `width`, `height`, `buffer`: поля доступны через методы (`id()`, `format()`, `width()`, `height()`, `buffer()`, `view()`), `CelContent::new(id, buffer)` выводит дескриптор из буфера. `ContentStore` хранит `Arc<CelContent>`; клонирование `Arc` — retain, drop — release; `logical_bytes()` и `unique_bytes()` учитывают байты тайлов (второй — с дедупликацией по `(arena, TileRef)`).
- **`TileRef`** — структура `{ index: u32, generation: u32 }` вместо простого `u32`: переиспользование слота увеличивает поколение, старые ссылки отклоняются (`get`/`retain`/`release`).
- **`PixelBuffer`** владеет одной ссылкой на каждый тайл в `BTreeMap<TileKey, TileRef>`; `Clone` явно вызывает `retain`, `Drop` — `release`. Пустые тайлы не хранятся; краевые тайлы имеют фактические размеры (`1..=64`); `PartialEq` сравнивает формат/размеры/`empty_value` и сырые пиксели (не TileRef). `TileArena` использует пул буферов по длине (до 256 буферов / 8 MiB), а не отдельный пул на формат: буфер — просто `Vec<u8>`, повторное использование по размеру безопасно и проще.
- **`PixelDraft<'a>`** заимствует `&PixelBuffer` и хранит приватные копии только тронутых тайлов; `cow_copies` считает копирования существующих тайлов (новые тайлы на пустых клетках не считаются). `finish(track_exact_dirty)` возвращает `DraftResult { buffer, delta, dirty, no_op }`:
  - тайлы, совпавшие с базой побайтово, не попадают в дельту и разделяются с базой; полностью пустые тайлы удаляются (`new_ref = None`);
  - `track_exact_dirty = true` — `dirty` содержит только реально изменённые пиксели (построчный скан изменённых тайлов, нормализация `Region`); `false` — полные прямоугольники изменённых тайлов;
  - `TileDeltaSet` поддерживает `apply`/`revert` для буферов того же размера (для expand/trim используются `PixelBuffer::expanded`/`trimmed` с возвратом `(dx, dy)`); несовпадение ref’ов → `CONFLICT`, формата/размеров → `INVALID_ARGUMENT`;
  - `blit`/`blit_masked` клиппируют источник по его границам и назначение по буферу; маска `BitMask` выровнена по локальным координатам буфера-назначения и должна совпадать с его размерами. `copy_region` использует `IntRect`; для API-прямоугольников добавлены `copy_region_rect(Rect)`.

### 2.4. Цвет, смешение и квантизация

- **Формулы blend** реализуют канонические целочисленные формулы `10_COLOR_MANAGEMENT.md` §4.2–4.3 (включая указанные в документе варианты `color_dodge`/`color_burn`; они отличаются от классических W3C и являются эталоном Pixora). `normal`, `multiply`, `overlay`, `hard_light`, `exclusion`, `addition`, `subtract`, `divide`, `difference`, `darken`, `lighten`, `color_dodge`, `color_burn`, `soft_light` — целочисленные; `hsl`-режимы используют веса люмы 77/150/29 и целочисленные `SetLum`/`SetSat`/`ClipColor` (округление half-away-from-zero для знаковых делений). `soft_light` использует полином для `cb <= 63`, иначе `D(cb) = round(sqrt(cb*255))` через целочисленный `isqrt`; `sqrt`-ветка и граница `63/64` зафиксированы golden-векторами.
- **`BlendMode::parse`/`FromStr`** возвращают `CoreError` (`INVALID_ARGUMENT` с `field`/`value`), без отдельного типа ошибки. `BlendMode` живёт в `core::color` и реэкспортируется из `core::model`/корня.
- **`ColorValue`** в JSON использует `hex`, `rgba`, `palette_index` (snake_case, как в API/MCP); `from_json` принимает только эти поля, требует хотя бы одно, проверяет согласованность `hex` и `rgba` (`COLOR_MISMATCH`), `palette_index` 0..=255 (`INVALID_PALETTE_INDEX`).
- **Квантизация:** `median_cut` кластеризует по RGB (гистограмма по RGB, alpha — средневзвешенная с округлением half-up); коробки делятся по каналу с максимальным размахом (tie R→G→B), выбирается коробка с максимальным размахом (tie — больше пикселей, затем меньший индекс), медиана взвешенная по count, итог сортируется по `(r,g,b,a)`. `quantize_pixels` при `preserve_transparency` и наличии `alpha == 0` резервирует индекс 0 под `#00000000`; бюджет `1..=256`, иначе `INVALID_ARGUMENT`. `QuantizeReport` — псевдоним `QuantizeResult`.

### 2.5. Коды ошибок валидаторов модели

- Лимиты политики → `LIMIT_EXCEEDED` (`details.limit`, `details.actual`, `details.path`).
- Нарушение структуры/инвариантов → `INVALID_ARGUMENT` с `details.path`; числовые диапазоны (`durationMs = 0`, нулевые `pixelRatio`/`grid`, `width/height` дескриптора = 0) → `VALUE_OUT_OF_RANGE`.
- Ссылки: неизвестный слой/родитель → `LAYER_NOT_FOUND`; неизвестный кадр → `FRAME_NOT_FOUND`; отсутствующий контент → `NOT_FOUND`; цикл дерева → `GRAPH_CYCLE`; неверный диапазон тега → `TAG_RANGE_INVALID`; формат контента не соответствует `colorMode` → `UNSUPPORTED_COLOR_MODE`; палитры — коды `color::palette` (`INVALID_PALETTE`, `INVALID_PALETTE_INDEX`, `UNSUPPORTED_COLOR_MODE`).

---

## 3. Последствия

- **Положительные:** единый источник истины для `background_preference`/`grid`; канонический JSON и строгие ошибки с путями; CoW/refcount с явным управлением и отсутствием утечек (проверено property-тестами); предсказуемые golden-векторы.
- **Отрицательные/изменения при развитии:**
  - В P6 при появлении `.pixora` потребуется решить, остаются ли записи палитр inline в `DOCM` или выносятся в `PLTE`; изменение формы — через `documentFormat`/миграцию.
  - `TileDeltaSet::apply/revert` в P1 не поддерживает изменение размеров буфера; расширение/trim в P2+ выполняется заменой контента (новая версия `PixelBuffer`), а не дельтой тайлов.
  - Пул `TileArena` по длине буфера, а не по формату; при необходимости учёта по форматам — расширить статистику без изменения API.
  - `ModelIr` не включает `assets` (зарезервированы в модели, но не сериализуются до P6); пустые `Assets` сохраняются при round-trip.
  - Формулы `color_dodge`/`color_burn` следуют `10` §4.2; при пересмотре архитектуры потребуется синхронное изменение golden-векторов.

---

## 4. Возможность пересмотра

- Изменение владения `background_preference`/`grid` — через новый IADR и обновление `DOCM`-миграции.
- Форма `ModelIr.contents`/`palettes` — при проектировании контейнера `.pixora` в P6 (ожидаемое место пересмотра).
- Ограничение `TileDeltaSet` same-size — снимается в P2 при проектировании истории/`ChangeSet`, если понадобятся дельты с изменением размеров.
