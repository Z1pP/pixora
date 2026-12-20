# План этапа P1 — Core Data Model · Pixel Engine · Color

- **Дата:** 19.12.2026
- **Статус:** выполнен (см. [`P1_CORE_REPORT.md`](P1_CORE_REPORT.md))
- **Основание:** [`../Architecture/21_DEVELOPMENT_ROADMAP.md`](../Architecture/21_DEVELOPMENT_ROADMAP.md) (§P1), архитектурные документы `03`, `04`, `10`, ADR-0001…0004, ADR-0013
- **Предусловие:** P0 завершён (см. [`P0_FOUNDATION_REPORT.md`](P0_FOUNDATION_REPORT.md))

---

## 1. Цель и границы этапа

**Цель:** реализовать каноническую модель документа, тайловый CoW `PixelBuffer` и цветовую систему с детерминированными формулами — основу для всех последующих подсистем (история, рендер, инструменты, форматы).

**Входит в P1:**

- модель `Document`/`Sprite`/`Layer`/`Frame`/`Cel`/`CelContent`/`FrameTag`/`PaletteSet`/`Selection`/`DocumentSettings`/`DocumentMetadata` и инварианты;
- `PixelBuffer` (тайлы 64×64, разреженная карта), `TileArena`/`ContentStore` (refcount, пул), `PixelView`, `PixelDraft` (CoW), `TileDeltaSet`, `Region` (dirty);
- `ColorValue` (hex/rgba/palette_index), парсер/канонизация, преобразования RGBA8/Indexed8/Gray8A, `ColorMapper` (точное/ближайшее совпадение), палитровые утилиты (`transparentIndex`, alpha записей);
- формулы `mul8`/`lerp8`/luma, **19 blend-функций** и source-over, onion tint `red_blue_tint` — как чистые функции с golden-векторами;
- детерминированный **median cut** (golden-палитры);
- промежуточное представление модели `ModelIr` (JSON-совместимое, для будущих `.pixora`/истории) — **без** формата контейнера;
- тесты (unit/golden/property), стартовые микробенчмарки `BenchHarness` для тайлов/цвета (baseline — после первых прогонов).

**Не входит в P1 (P2+):**

- `Change`/`ChangeSet`, транзакции, дерево истории, `DocumentMutator`/commit (P2);
- `DocumentStore`/`DocumentSnapshot`/версии-штампы, композитор/кэш рендера (P2);
- инструменты, выделение-операции, звук/анимационные операции вне модели (P3/P5);
- форматы файлов, `.pixora`, PNG/ASE/GIF (P6);
- Application API, MCP, UI (P3+).

---

## 2. Правила и допущения

1. **Ноль новых внешних зависимостей** (по IADR-0001), кроме отдельного IADR при необходимости (например, zlib/CRC32C — вероятно, P2/P6, не P1).
2. **`pixora-core` не зависит от testkit/observability**; тесты core используют только собственные локальные хелперы (как в P0) или `std`.
3. **`#![forbid(unsafe_code)]`**, `clippy -D warnings`, `rustfmt` — обязательны.
4. **Детерминизм:** одинаковый вход → одинаковые пиксели/палитры/JSON; никаких `HashMap` в сериализуемых/итерируемых структурах, где порядок важен (использовать `BTreeMap`/`Vec`); время/ID — только через порты.
5. **Пиксели вне холста:** инструменты P1 не пишут вне холста; `Cel.x,y` знаковые (`i32`), допускают выход за холст (Move cel); `PixelBuffer` хранит контент целиком.
6. **Форматы пикселей и формулы — строго по `04`/`10`/ADR-0001:** RGBA8 straight, Indexed8 (`transparentIndex`), Gray8A; `mul8(a,b)=(a*b+127)/255`; Q8-формулы source-over/blend; luma `(77R+150G+29B+128)>>8`; метрика `2ΔR²+4ΔG²+3ΔB²+4ΔA²`.
7. **Числовые лимиты** берутся из `Policy` (`pixora-core::policy`), не хардкодятся в алгоритмах.
8. **Документация:** обновлять doc-комментарии модулей; при отклонениях от архитектуры — фиксировать в отчёте P1/новом IADR.

---

## 3. Задачи

### P1-01. Модель документа и инварианты

- **Результат:** модуль `core::model` (или набор `model/*.rs`) с типами:
  - `Document { id: DocumentId, revision: u64, sprite: Sprite, selection: Selection, settings: DocumentSettings, metadata: DocumentMetadata }` (плюс runtime-поля — задел, без истории/lease);
  - `Sprite { canvas: CanvasSpec, color_mode: ColorMode, color_space: ColorSpace, layers: Vec<Layer> или дерево, frames: Vec<Frame>, cels: … , tags: Vec<FrameTag>, palette_set: PaletteSet, assets: Assets, grid: GridSpec }`;
  - `CanvasSpec { width: u32, height: u32, pixel_ratio: PixelRatio, background_preference: BackgroundPreference }`;
  - `Layer { id, parent_id: Option<LayerId>, kind: LayerKind (Image|Group|Reference|Tilemap), name, order, flags: LayerFlags {visible, locked, background, continuous, collapsed}, opacity: u8, blend_mode: BlendMode (19), clipping: bool, user_data: Option<JsonValue> }`;
  - `Frame { id: FrameId, duration_ms: u16 }` (1..=65535);
  - `Cel { layer_id, frame_id, content_id, x: i32, y: i32, opacity: u8, z_index: i32 }`, `CelContent { id: ContentId, format: PixelFormat, width, height, buffer: PixelBuffer }`;
  - `FrameTag { id: TagId, name, start_frame_id, end_frame_id, direction: TagDirection, repeat: u16, color: RgbColor ("#RRGGBB"), user_data }`;
  - `PaletteSet { palettes: Vec<Palette>, active_palette_id: Option<PaletteId> }`, `Palette { id, frame_id, entries: Vec<PaletteEntry>, name, source, transparent_index: Option<u8> }`, `PaletteEntry { color: Rgba8, name: Option<String> }`;
  - `Selection { mask: BitMask, bounds: Option<Rect>, mask_revision: u64 }` (плоская битовая маска холста; пустая маска = нет выделения);
  - `DocumentSettings`, `DocumentMetadata`, `GridSpec`, `LayerFlags`, `ColorMode`, `ColorSpace` (`sRGB | linear-srgb | unspecified`), `PixelFormat`, `BlendMode` (19 имён + `as_str`/`parse`).
- **Валидаторы инвариантов (чистые функции, возвращают `CoreResult<()>` с `ErrorCode`/`details`):**
  - `width,height > 0`, limits из `Policy` (проверка выполняется сервисами/валидатором с переданной `Policy`);
  - `frames.len() >= 1`, `layers` не пуст (или root-группа виртуальная), дерево без циклов, `parent_id` — группа, `order` siblings 0..n-1 без дублей;
  - `background` — только нижний `Image`-слой корня, `locked`, `opacity=255`, `blend_mode=Normal`, `clipping=false`;
  - `clipping` — не группа/не фон/не нижний sibling; базовый non-clipping sibling существует; `z_index` cel’ов clipping-слоя = 0 (валидатор документа; при необходимости — отдельный helper);
  - cel’ы ссылаются на существующие `LayerId` (не группа)/`FrameId`/`ContentId`; формат контента соответствует `color_mode`; уникальность `(layer_id, frame_id)`;
  - теги: `FrameId` существуют, `start_index <= end_index`, имя 1..=64, `repeat` 0..=65535, цвет `#RRGGBB`;
  - палитры: для Indexed — ≥1, покрывает первый кадр, 1..=256 записей, `transparent_index` в диапазоне, не более одной палитры на `frame_id`; для RGBA/Gray — `transparent_index` запрещён; справочные палитры — до лимита `Policy`;
  - `duration_ms` 1..=65535; `revision >= 1`.
- **Тесты:** конструкторы/валидаторы для валидных и невалидных случаев (все коды ошибок), round-trip JSON-сериализации (P1-07), проверка, что `ColorMode ↔ PixelFormat` согласованы.
- **Зависимости:** P0; P1-04/05 для `Rgba8`/`BlendMode` (можно начать с типа-заглушки и подключить после P1-04).
- **Критерий приёмки:** все инварианты из `02` §7/`03` проверяются функциями; ни один невалидный документ не проходит валидатор; тесты покрывают каждый инвариант и границы (`Policy::for_tests()`).

### P1-02. Тайловый `PixelBuffer`, `TileArena`, `ContentStore`

- **Результат:** модуль `core::pixel`:
  - `TILE_SIZE = 64`, `TileGeometry` (helpers: `tile_key(x,y)`, `tiles_x/tiles_y`, границы краевого тайла, размеры буфера);
  - `PixelBuffer { format: PixelFormat, width: u32, height: u32, tiles: SparseTileMap }` — разреженная карта `TileKey → TileRef` (`BTreeMap<(u32,u32), TileRef>` для детерминизма), `transparent_index/empty_value` для Indexed8;
  - `Tile` (неизменяемый, `width/height ≤ 64`, `bytes: Box<[u8]>` или `Arc<[u8]>`), `TileRef = u32` (поколение/индекс в арене или `Arc<Tile>` — решение зафиксировать в коде; refcount должен быть явным и тестируемым);
  - `TileArena`: `alloc(tile) -> TileRef`, `retain(ref)`, `release(ref) -> bool` (освобождён), `unique_bytes()`, `logical?`, пул тайлов по формату (переиспользование после освобождения), счётчики alloc/free/leaked (тестовый хук);
  - `ContentStore`: `ContentId → Arc<CelContent>` или `insert(CelContent)`, `get(id)`, `retain/release`, `len/unique_bytes`; иммутабельность;
  - `PixelView<'a>`/read API: `get_pixel`, `read_span`, `copy_region(Rect) -> Vec<u8>`/`PixelBuffer`, `size`, `format`; отсутствующий тайл читается как пустое значение (`(0,0,0,0)`, `(0,0)`, `transparentIndex`);
  - `create_empty_buffer`, `create_buffer_from_raw(format, w, h, bytes, empty_value?)` (с проверкой длины, `LIMIT`) → `PixelBuffer`;
  - `PixelBuffer::clone_with_tiles` (CoW-копия карты без копирования тайлов — для `copy`-дублирования/истории) и `Debug`/`PartialEq` (по содержимому? — `PartialEq` по пикселям или по form+size+tiles+bytes; явно определить).
- **Тесты:** тайлы/границы (1×1, 63/64/65, 100×37, 256×256), разреженность (пустой буфер = 0 байт), чтение пустых тайлов, `from_raw` ошибки, неизменяемость (`Arc`/clone), refcount: retain/release/пул/освобождение, общие тайлы между клонами буфера, многопоточный доступ к `TileArena` (если `Sync`), property-тесты чтения/записи через `PixelDraft` (P1-03).
- **Зависимости:** P0, P1-05 (`PixelFormat`, `mul8` не обязателен).
- **Критерий приёмки:** буфер с полностью пустым содержимым не хранит тайлов; чтение/запись/освобождение предсказуемы; тесты refcount подтверждают отсутствие утечек на успешных путях.

### P1-03. `PixelDraft` (CoW), `TileDeltaSet`, dirty `Region`, расширение/trim

- **Результат:**
  - `PixelDraft` поверх `PixelBuffer` (или `Arc`-обёртки): `read_pixel`, `read_span`, `writable_tile(tx,ty)` (CoW: первый доступ копирует тайл; если тайл уже уникален в draft — изменение на месте), `set_pixel`, `write_span`, `fill_rect`, `blit`, `blit_masked`, `copy_region` (внутренние примитивы для будущих инструментов/заливки);
  - `finish(track_exact_dirty: bool) -> DraftResult { buffer: PixelBuffer, delta: TileDeltaSet, dirty: Region, no_op: bool }`;
  - `TileDeltaSet` (`Vec<TileDelta { tile_key, old_ref: Option<TileRef>, new_ref: Option<TileRef> }>` + формат/размеры base/new); `old_ref = None` для новых тайлов, `new_ref = None` если тайл стал полностью пустым (решение: хранить пустой тайл или удалять из карты — удалять пустые тайлы, чтобы разреженность сохранялась; проверить производительность);
  - `dirty: Region` — в координатах `PixelBuffer` (локальных) + helper перевода в координаты холста через `(cel.x, cel.y)`/`Cel`; `track_exact_dirty` (точный регион изменённых пикселей vs объединение тайлов);
  - `no_op` при побайтовом равенстве (или отсутствии фактических изменений);
  - `expand_content(buffer, new_rect, …)` / `trim(buffer)` — детерминированные функции, возвращающие новый `PixelBuffer` + сдвиг `(dx,dy)` (для расширения контента в пределах холста и `trim`; `x,y` cel’а корректируется вызывающим/сервисом);
  - `cel_content` helpers: создание контента с bounds по области/расширение до существующего контента (без `DocumentMutator`, только функции).
- **Тесты:**
  - golden: маленькие сценарии `set_pixel`/`write_span`/`fill_rect`/`blit`/`blit_masked` (RGBA8/Indexed8/Gray8A, края тайлов);
  - CoW: изменение draft не мутирует base (сравнение байт base до/после); общий `Arc`/refcount; cloned buffer с общими тайлами;
  - `TileDeltaSet`: apply/revert (P2 будет использовать) имитируется в тесте заменой карты — восстанавливает base;
  - `no_op`; `dirty` точный/тайловый; `track_exact_dirty = false`;
  - расширение/trim: пиксели на холсте остаются на месте (проверка по координатам), размеры/тайлы корректны; отрицательные координаты `x,y` (если применимо к расширению — в P1 инструменты не пишут вне холста, расширение только в пределах);
  - property: случайные операции над draft → `finish` → чтение буфера совпадает с эталонной моделью (простая сетка пикселей); `mutate → revert` через TileDeltaSet даёт исходные байты; многократная запись одного тайла копирует его один раз (счётчик CoW-копий).
- **Зависимости:** P1-02; P1-01 (`CelContent`) — частично.
- **Критерий приёмки:** draft — единственный способ изменения буфера; base никогда не мутирует; property-тесты на 100+ случайных сценариях; нет утечек refcount после finish/ошибок.

### P1-04. `ColorValue`, цветовые форматы и преобразования

- **Результат:** модуль `core::color`:
  - `Rgba8 { r,g,b,a }` (или `[u8;4]` с методами), `ColorValue { hex?, rgba?, palette_index? }` + парсер/канонизация hex (`#RRGGBB`/`#RRGGBBAA`, `#RGB` запрещён), ошибки `INVALID_COLOR`, `COLOR_MISMATCH`, `INVALID_PALETTE_INDEX`, `UNSUPPORTED_COLOR_MODE`; сериализация в `JsonValue` (для DTO/IR);
  - `ColorMode` (`Rgba`, `Indexed`, `Grayscale`) ↔ `PixelFormat` (`Rgba8`, `Indexed8`, `Gray8a`);
  - `palette` типы (`Palette`, `PaletteEntry`, `PaletteSet` из P1-01) + `PaletteView`/действующая палитра для кадра (функция `active_palette(palettes, frame_index) -> Option<&Palette>`); валидация `transparent_index`;
  - `rgba_to_gray`, `gray_to_rgba`; `indexed_to_rgba` (учёт `transparent_index` + alpha записи); `rgba_to_index` (по правилам `10` §3.3: alpha=0 → transparentIndex; точное совпадение (R,G,B,A) → первый индекс; иначе ближайший; tie → меньший индекс);
  - `nearest_color_index(palette, rgba)` с метрикой `2ΔR²+4ΔG²+3ΔB²+4ΔA²` (u64/u128 без переполнения);
  - `ColorMapper` с LRU-кэшем `(paletteVersion/rgba) → index` (простой ограниченный кэш, напр. `VecDeque`/`BTreeMap` + лимит; тесты попаданий/вытеснения);
  - функции преобразования буфера/одного пикселя: `convert_pixel`, `pack_pixel(format, PixelValue)`/`unpack_pixel`; `PixelValue = Rgba8 | Index(u8) | GrayA(u8,u8)` (enum);
  - `PickedColor`/`ColorOut` DTO-подобные хелперы (hex+rgba+palette_index) — по `10` §2.2.
- **Тесты:** парсер/канонизация hex (валид/невалид/регистр/alpha); `rgba_to_gray` на векторах; `rgba_to_index` exact/nearest/tie/alpha=0/alpha записи; `nearest_color_index` взвешенная метрика; `indexed_to_rgba` с `transparent_index` и полупрозрачными записями; `ColorMapper` LRU; round-trip `Indexed→RGBA→Indexed` при уникальных записях; property: `rgba_to_index` возвращает индекс, чей цвет ближе всех (перебор), при равенстве — меньший; `ColorValue` JSON round-trip.
- **Зависимости:** P0 (`JsonValue`, `CoreError`), P1-01 типы палитр (можно определить палитровые типы здесь и импортировать в model — согласовать без циклов: `core::color` без зависимости от `core::model`, модель использует цветовые типы).
- **Критерий приёмки:** все формулы соответствуют `10`; golden-векторы зафиксированы в тестах; неоднозначности (hex+index, alpha=0) дают ожидаемые коды/результаты.

### P1-05. Формулы смешения: `BlendMath` (19 режимов), source-over, luma, onion tint

- **Результат:** модуль `core::color::blend` (или `core::color::math`):
  - `mul8(a,b)`, `lerp8(a,b,t)`, `clamp8`, `luma601(r,g,b)`;
  - `BlendMode` (19 значений, `as_str`/`from_str`, wire-имена `normal`, `multiply`, … `divide`) — тип может жить в `core::color` и реэкспортироваться моделью;
  - `blend_channel(mode, cb, cs) -> u8` для сепарабельных режимов: normal, multiply, screen, overlay, darken, lighten, color_dodge, color_burn, hard_light, soft_light, difference, exclusion, addition, subtract, divide;
  - несепарабельные: hue, saturation, color, luminosity (W3C `SetLum`/`SetSat`/`ClipColor` на целочисленных весах `77/150/29` / Q8; точные формулы и округления — зафиксировать в doc-комментариях и golden-векторах);
  - `composite_pixel(mode, backdrop_rgba, src_rgba, opacity: u8) -> Rgba8` — эталонная формула source-over/blend из `10` §4.3 (`wS=as*(255-ab)`, `wB=as*ab`, `wD=(255-as)*ab`, `W=wS+wB+wD`, `ao=(as*255 + ab*(255-as)+127)/255`, `Cout=(Cs*wS + B*wB + Cb*wD + W/2)/W`; при `W==0` → (0,0,0,0));
  - `onion_tint(rgba, is_previous: bool)` (red/blue: `R'=R,G'=G/2,B'=B/2` / `R'=R/2,G'=G/2,B'=B`); 
  - `Opacity`: `mul8(cel.opacity, layer.opacity)` helper.
- **Тесты:** unit-таблицы для каждого режима на реперных значениях (0,1,127,128,254,255), `soft_light` (ветки x≤0.25, sqrt), HSL-режимов (реперные цвета, серые/ахроматические случаи), source-over при alpha ∈ {0,1,127,128,254,255} × opacity ∈ {0,1,128,255} × ab ∈ {0,128,255}, `W=0`, `as=0`; свойства: `normal` при `opacity=255`, `alpha=255` → замена; `alpha=0` → фон; `blend` симметрии (multiply/screen/difference симметричны по каналам; overlay — нет); golden-векторы (например, SHA-подобный список значений или фиксированные массивы) — сохранить в тесте/текстовом golden-файле; детерминизм.
- **Зависимости:** P0; от P1-04 — только `Rgba8` (можно определить `Rgba8` в P1-04 и начать P1-05 после или параллельно, согласовав тип).
- **Критерий приёмки:** все 19 режимов + source-over реализованы целочисленно, без `f32` в основном пути (исключение — `soft_light`/HSL, если фиксированная целочисленная аппроксимация `isqrt`/Q8; выбрать и задокументировать), golden-векторы проходят, property-тесты не находят значений вне 0..255/NaN.

### P1-06. Median cut и палитровые утилиты

- **Результат:**
  - `median_cut(colors: &[(Rgba8, u32 count)], max_colors: u16) -> Vec<Rgba8>` — детерминированный: гистограмма, рекурсивное деление коробок по каналу с наибольшим размахом (R/G/B; alpha — политика: либо отдельный проход/порог, либо учитывать в метрике; зафиксировать в doc-комментарии и тестах), сортировка по значению канала (tie — по упакованному цвету/индексу), деление по медиане (взвешенной по count), средний цвет коробки `round(sum/count)`; при числе уникальных цветов ≤ `max_colors` — вернуть уникальные цвета в фиксированном порядке (частота убыв., затем упакованный цвет) или отсортированные — зафиксировать;
  - `quantize_pixels(pixels, max_colors, preserve_transparency?) -> (Vec<Rgba8> palette, Vec<u8> indices, QuantizeReport {colors_before, colors_after, reduced})` — вспомогательная функция для будущих импорта/GIF (без форматов);
  - `palette` утилиты: `resolve_active_palette`, `validate_palette_set(set, frame_count, color_mode)`, `palette_color_at`, `remap`-заглушка не нужна (P1 не делает remap; только проверка запретов), `transparent` helper (`is_transparent(index)`);
  - golden-палитры для фиксированных изображений (например, градиент 16×16, 64 уникальных цвета → 8; фото-подобный паттерн).
- **Тесты:** детерминизм (два вызова равны), число цветов ≤ max, при ≤max — без потерь; взвешенность по count; golden-палитры; пустой вход/1 цвет/max_colors=1/256; пиксели после квантования отображаются в ближайшие цвета из палитры (проверка `rgba_to_index`); `QuantizeReport`.
- **Зависимости:** P1-04.
- **Критерий приёмки:** детерминированный median cut с golden-палитрами; тесты границ; палитровые инварианты проверяются функцией валидации.

### P1-07. Промежуточное представление модели (`ModelIr`, JSON) и сериализация

- **Результат:** модуль `core::model::ir` (или `core::ir`):
  - `ModelIr`/функции `to_json(&Document/Sprite...) -> JsonValue` и `from_json(&JsonValue) -> CoreResult<…>` для: canvas, colorMode, colorSpace, layers (плоский список с parentId/order/flags/opacity/blendMode/clipping/userData), frames, cels (с `contentId`, `x,y` знаковые), tags, palettes (с ссылкой на содержимое записей? — **решение:** палитры в IR включают записи `entries` (hex + name) для простоты P1; `PLTE`-бинарь — P6), settings, metadata; контент описывается дескрипторами (`contentId`, format, width, height), сами пиксели в IR не входят (будут `PIXL` в P6);
  - канонический JSON (ключи по алфавиту через `BTreeMap`/`JsonValue`); списки в фиксированном порядке (layers — обход дерева/порядок, cels — `(frame_index, layer order, layer_id)`, tags — порядок, palettes — порядок кадров);
  - строгий `from_json`: проверка типов/полей, неизвестные поля в `DOCM`-эквиваленте → `FORMAT_UNSUPPORTED`/`INVALID_ARGUMENT` (решение P1: `INVALID_ARGUMENT`/`FORMAT_UNSUPPORTED` — зафиксировать; в P6 `FORMAT_UNSUPPORTED` для будущих версий), отсутствие обязательных → ошибка; после разбора — валидаторы P1-01; ошибки с `details.field`/путём;
  - задел под `.pixora`: имена/структура полей согласованы с `11` §4.3 (`DOCM`, `META.counts`, `contents[]`) — без контейнера/TOC/CRC.
- **Тесты:** golden JSON для фиксированного документа (RGBA/Indexed, 2 кадра, linked cel, тег, палитры); round-trip JSON ↔ модель (равенство структуры и валидаторов); ошибки парсинга (типы, пропущенные поля, неизвестное поле, неверный `frameId` в cel); детерминизм строки; parse→serialize идемпотентен.
- **Зависимости:** P1-01, P1-02 (дескрипторы контента), P0 `JsonValue`.
- **Критерий приёмки:** `to_json`/`from_json` покрывают всю модель P1; golden-строка стабильна; ошибки структурированы.

### P1-08. Тестовая инфраструктура P1 и стартовые бенчмарки

- **Результат:**
  - в `pixora-testkit` (или в тестах core, если не требует зависимостей): генераторы тестовых документов/пикселей с seed (например, `DocGen`/`PixelGen`), полезные для будущих golden/property-тестов (P1 может добавить `Dataset`-хелперы с seed; использовать `SplitMix64`);
  - микро-бенчмарки на `BenchHarness` (примеры/опциональные тесты, не в CI как жёсткие пороги): `PixelDraft` по 1000 пикселям в 1 тайле / в 100 тайлах, `TileArena` alloc/release, `Region` union/subtract на N прямоугольниках, `blend` по 64×64, `rgba_to_index` LRU, `median_cut` на N уникальных цветах; запись в `target/bench/` или temp; baseline — после первых прогонов (не коммитить абсолютные числа как обещания);
  - при необходимости — helper сравнения `Region`/`TileDeltaSet` в тестах core (внутренние `#[cfg(test)]` модули).
- **Зависимости:** P1-02…P1-06; `pixora-testkit` уже имеет `BenchHarness`/`SplitMix64`.
- **Критерий приёмки:** бенчмарк-заготовки компилируются и запускаются; генераторы детерминированы; никаких жёстких порогов в CI.

### P1-09. Интеграция, покрытие, отчёт P1

- **Результат:** полный прогон `fmt`/`clippy`/`tests`/`doc`; отчёт `Documentation/Implementation/P1_CORE_REPORT.md` (что сделано, отклонения, результаты, baseline-наблюдения); обновление `Documentation/Implementation/README.md` (P1 → завершён, P2 → следующий); при отклонениях — IADR.
- **Критерий приёмки:** DoD P1 (см. §5) выполнен.

---

## 4. Порядок и параллелизм

```
P1-04 (ColorValue/Rgba8/палитровые типы) ──► P1-05 (BlendMath, source-over, onion tint)
        │                                           │
        ├──► P1-06 (median cut)                     │
        ▼                                           ▼
P1-01 (Model + инварианты, использует Rgba8/BlendMode/PixelFormat)
        │
        ▼
P1-02 (PixelBuffer/TileArena/ContentStore) ──► P1-03 (PixelDraft/CoW/TileDeltaSet/expand/trim)
        │
        ▼
P1-07 (ModelIr JSON) ──► P1-08 (генераторы/бенчмарки) ──► P1-09 (интеграция, отчёт)
```

- **Рекомендуемый старт:** P1-04 + P1-05 (чистые функции цвета, не зависят от пиксельных буферов) параллельно с P1-01 (типы модели) и P1-02 (буферы/арена). P1-03 — после P1-02; P1-07 — после P1-01/02; P1-08/09 — завершение.

---

## 5. DoD этапа P1

1. `core::model` содержит все сущности `03_DOCUMENT_MODEL.md` с типами ID из P0; инварианты проверяются функциями и покрыты тестами (включая негативные).
2. `PixelBuffer` (тайлы 64×64, разреженность, неизменяемость), `TileArena`/`ContentStore` (refcount/пул) и `PixelDraft` (CoW, `TileDeltaSet`, `dirty` `Region`, `noOp`, расширение/trim) реализованы; base никогда не мутирует; property-тесты проходят.
3. `ColorValue`, парсер/канонизация hex, конверсии RGBA8/Indexed8/Gray8A, `ColorMapper` (LRU) и правила `rgba_to_index`/`transparent_index`/alpha записей соответствуют `10`; тесты/golden-векторы проходят.
4. `BlendMath`: все 19 режимов + source-over + opacity + onion tint; целочисленные формулы по `10` §4; golden-векторы зафиксированы; граничные alpha/opacity покрыты.
5. `median_cut` детерминирован и покрыт golden-палитрами; `QuantizeReport` корректен; палитровые валидаторы проверяют набор палитр/кадров/`transparent_index`.
6. `ModelIr`: канонический JSON (`JsonValue`) для модели P1 + строгий `from_json`; golden-JSON и round-trip тесты; согласованность имён с `11` §4.3.
7. `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace --all-targets --locked`, `cargo doc --workspace --no-deps --locked` — зелёные; `pixora-archtests` по-прежнему зелёные; `pixora-core` без внешних зависимостей (или новое IADR).
8. Бенчмарк-заготовки P1-08 запускаются; отчёт `P1_CORE_REPORT.md` заполнен; обновлён индекс `Documentation/Implementation/README.md`.

---

## 6. Риски P1 и меры

| Риск | Влияние | Мера |
|---|---|---|
| Расхождение формул blend/HSL с ожидаемым W3C-эталоном | Неверный рендер в P2+ | Golden-векторы до реализации (таблица вход→выход), реперные значения 0/1/127/128/254/255; документирование целочисленных аппроксимаций (`soft_light`, `isqrt`) |
| Ошибки CoW/refcount (утечки, мутация base) | Память/целостность истории | `Arc`/явный refcount, тестовый хук арены, property-тесты, запрет `unsafe`; проверка `base` до/после |
| Слишком сложная/медленная `TileArena`/`ContentStore` | Производительность P2+ | Простая разреженная `BTreeMap`, пул по формату, бенчмарки; оптимизация после baseline |
| Неоднозначности Indexed (alpha записей, `transparentIndex`, ближайший цвет) | Разные трактовки в P2/P5/P6 | Строгие правила из `10` §3; тесты на exact/nearest/tie/alpha=0; зафиксировать в doc-комментариях |
| Расширение контента/trim ломает координаты | Визуальные сдвиги | Property-тесты: пиксель `(x,y)` до и после остаётся на том же месте холста; явные функции с возвратом `(dx,dy)` |
| `ModelIr` разойдётся с будущим `.pixora` | Миграции в P6 | Имена/структура по `11` §4.3, версия `documentFormat` в IR-заготовке; тесты сериализации |
| `median_cut` недетерминирован/зависит от порядка | Golden-тесты/воспроизводимость | Явная сортировка/tie-break, фиксированный порядок каналов; golden-палитры |
| Разрастание P1 (залезть в P2/P3) | Сроки | Строго по списку задач; `Change`/транзакции/рендер/инструменты/форматы не реализуются |
| Отсутствие внешнего zlib/CRC32C | Не влияет на P1 | CRC32C нужен в P2/P6 (recovery/`.pixora`); решение — отдельный IADR P2/P6 |

---

## 7. Оценка и следующий шаг

- **Оценки длительности** не фиксируются до оценки команды; объём — 9 задач, из которых P1-04/P1-05/P1-06 — чистые функции (удобны для параллельной работы и ранних golden-тестов), P1-01/P1-02 — ядро типов/памяти, P1-03 — ключевая по риску CoW.
- **Первый шаг P1:** P1-04 (`Rgba8`/`ColorValue`/парсер hex) + P1-05 (`mul8`/`luma`/`BlendMode`/blend-функции/source-over) с golden-векторами — они не зависят от буферов и сразу дают фундамент для P1-01/06.
