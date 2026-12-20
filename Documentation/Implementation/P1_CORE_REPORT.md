# Отчёт этапа P1 — Core Data Model · Pixel Engine · Color

- **Дата:** 19.12.2026
- **Статус:** завершён (задачи P1-01…P1-09 закрыты, DoD P1 выполнен)
- **Основание:** [`P1_PLAN.md`](P1_PLAN.md), `Documentation/Architecture/03_DOCUMENT_MODEL.md`, `04_PIXEL_ENGINE.md`, `10_COLOR_MANAGEMENT.md`, `11_FILE_FORMAT_ENGINE.md` §4.3, ADR-0001…0004, ADR-0013, ADR-0014
- **Предусловие:** P0 завершён ([`P0_FOUNDATION_REPORT.md`](P0_FOUNDATION_REPORT.md))
- **Решения и отклонения:** [`adr/IADR-0002-p1-core-model-decisions.md`](adr/IADR-0002-p1-core-model-decisions.md)

---

## 1. Что сделано

Реализовано ядро P1 в `crates/pixora-core` без внешних зависимостей и без зависимостей от `pixora-testkit`/`pixora-observability`:

- **Модель документа (`core::model`)**: `Document`, `Sprite`, `CanvasSpec`, `Layer`/`LayerFlags`/`LayerKind`, `Frame`, `Cel`/`CelKey`, `FrameTag`, `PaletteSet`/`Palette`/`PaletteEntry`, `Selection` (на `BitMask`), `DocumentSettings`, `DocumentMetadata`, `Assets`, `GridSpec`, `ColorSpace`, `TagDirection`, `RgbColor`, `BackgroundPreference`, `PixelRatio`, префиксные ID из P0; чистые валидаторы всех инвариантов P1-01 с `CoreResult`/`ErrorCode`/`details.path`.
- **Пиксельный движок (`core::pixel`)**: `Tile`/`TileRef {index, generation}`/`TileArena` (refcount, поколения, пул буферов, статистика, потокобезопасность), `PixelBuffer` (тайлы 64×64, разреженность, ручные `Clone`/`Drop` с retain/release, `PartialEq` по пикселям, `expanded`/`trimmed`), `PixelView`, `PixelDraft` (CoW, `set_pixel`/`write_span`/`fill_rect`/`fill_rect_clipped`/`blit`/`blit_masked`, счётчик CoW-копий), `TileDeltaSet` (`apply`/`revert`), `DraftResult` (`dirty: Region`, `no_op`, `dirty_in_canvas`), `CelContent`/`ContentStore` (`Arc`-владение, `logical_bytes`/`unique_bytes`).
- **Цвет (`core::color`)**: `Rgba8`, `ColorValue` (hex/rgba/palette_index, строгий JSON), `ColorMode`/`PixelFormat`/`PixelValue`, `rgba_to_gray`/`gray_to_rgba`, палитры и `PaletteSet`, `validate_palette`/`validate_palette_set`, `active_palette`, `indexed_to_rgba`, `rgba_to_index`/`nearest_index_in_slice`/`color_distance_sq` (метрика `2ΔR²+4ΔG²+3ΔB²+4ΔA²`), `ColorMapper` LRU, `mul8`/`lerp8`/`clamp8`/`luma601`, все 19 `BlendMode`, `blend_rgb`, `composite_pixel` (Q8 source-over + blend), `effective_opacity`, `onion_tint`, детерминированный `median_cut` и `quantize_pixels` (`QuantizeResult`/`QuantizeReport`).
- **Промежуточное представление (`core::model::ModelIr`)**: канонический JSON (`documentFormat: 1`, camelCase-поля по `DOCM`), строгий парсер с `details.path`, канонизация порядка слоёв/cel’ов/палитр/контентов, дескрипторы контентов без пикселей, `to_json`/`from_json`/`into_document`, round-trip и golden-файлы.
- **Тестовая инфраструктура P1 (`pixora-testkit`)**: `PixelGen` (RGBA8/Indexed8/Gray8A-буферы и цвета с seed) и `DocGen` (валидные документы всех режимов с seed, линкованные cel’ы, тег, палитра); ручные микробенчмарки P1 на `BenchHarness` (ignored-тест, без порогов в CI).
- **Тесты**: unit/golden/property/интеграционные — 212 тестов проходят, 0 падений, 2 ignored (генератор golden-файлов и ручной бенчмарк).

Границы P1 соблюдены: `Change`/`ChangeSet`, транзакции, история, `DocumentStore`/снимки, композитор/рендер, инструменты, форматы файлов, Application API, MCP и UI **не реализовывались**.

---

## 2. Закрытие задач P1-01…P1-09

| Задача | Содержание | Результат |
|---|---|---|
| **P1-01** | Модель документа и инварианты | `core::model::{types,validate}`: все сущности P1, `Document::validate(&Policy)` / `Sprite::validate`, `validate_document`/`validate_sprite`; проверяются canvas/лимиты, дерево слоёв без циклов и с `order 0..n-1`, фон, clipping (включая `z_index = 0` cel’ов), кадры, cel’ы и ссылки на слой/кадр/контент/формат, теги, палитры, selection, settings/metadata, `revision >= 1`; 11 интеграционных тестовых функций покрывают валидные и негативные случаи всех групп инвариантов |
| **P1-02** | `PixelBuffer`, `TileArena`, `ContentStore` | `core::pixel::{tile,buffer,content}`: `TILE_SIZE = 64`, `TileGeometry`, `Tile`, `TileRef`, `TileArena` (явный refcount, поколения, пул до 256 буферов/8 MiB, `stats`, многопоточный тест), `PixelBuffer` (разреженность, краевые тайлы, `from_raw`/`empty`/`to_raw`/`expanded`/`trimmed`/`view`, `Clone`/`Drop`), `PixelView`, `CelContent`, `ContentStore`; пустой буфер не хранит тайлов; утечки проверены в тестах |
| **P1-03** | `PixelDraft`, `TileDeltaSet`, dirty, expand/trim | `core::pixel::draft`: CoW-черновик (копия тайла один раз, base не мутирует), `WritableTile`, `set_pixel`, `write_span`, `fill_rect`/`fill_rect_clipped`, `blit`/`blit_masked`, `finish(track_exact_dirty) -> DraftResult`, точный и тайловый `dirty: Region`, `no_op`, `TileDeltaSet::{apply,revert}`; property-тест на 40 сценариях × 80 случайных операций (сверка с эталонной сеткой, revert → base, отсутствие утечек); `expanded`/`trimmed` в `PixelBuffer` возвращают буфер и сдвиг `(dx,dy)` |
| **P1-04** | `ColorValue`, форматы и преобразования | `core::color::{rgba,format,palette}`: строгий hex-парсер `#RRGGBB`/`#RRGGBBAA` (регистр любой, `#RGB` запрещён), канонизация, `ColorValue` JSON round-trip и коды `INVALID_COLOR`/`COLOR_MISMATCH`/`INVALID_PALETTE_INDEX`/`UNSUPPORTED_COLOR_MODE`; `ColorMode ↔ PixelFormat`; `ColorMapper` LRU (ёмкость, hits/misses, вытеснение); правила `rgba_to_index` (alpha=0 → `transparent_index`, exact → первый индекс, nearest → tie меньший индекс) и `indexed_to_rgba` (прозрачный индекс приоритетнее цвета записи, alpha записи сохраняется) |
| **P1-05** | Формулы смешения (19 режимов) | `core::color::{math,blend}`: `mul8`, `lerp8`, `clamp8`, `luma601`, `isqrt`; 19 `BlendMode` с wire-именами; сепарабельные формулы и целочисленные HSL-режимы; `composite_pixel` Q8; `effective_opacity`, `onion_tint`; golden-таблица всех 19 режимов, golden-векторы `soft_light` (включая границу 63/64 и `isqrt`-ветку), сетка alpha × opacity × backdrop alpha против независимой формулы, свойства симметрии/асимметрии |
| **P1-06** | Median cut и палитровые утилиты | `core::color::quantize`: детерминированный `median_cut` (RGB-кластеризация, взвешенная alpha, правила tie-break, сортировка результата), golden-палитры для 8×8 RGB-сетки и 64-цветного градиента (инвариантность к порядку входа), `quantize_pixels` (бюджет 1..=256, резерв индекса 0 при `preserve_transparency`, `QuantizeReport`/`QuantizeResult`), проверка соответствия индексов `rgba_to_index`; валидаторы палитр/наборов палитр |
| **P1-07** | `ModelIr`, канонический JSON | `core::model::ir`: `ModelIr`, `ContentDescriptor`, `to_json`/`to_json_string`/`from_json`/`from_json_with_policy`/`from_json_str`/`into_document`/`into_document_with_policy`; канонический порядок и camelCase-поля по `11` §4.3; строгий парсер (`FORMAT_UNSUPPORTED` для неизвестных полей и будущих версий, `INVALID_ARGUMENT`/`VALUE_OUT_OF_RANGE` с `details.path`); golden JSON для RGBA и Indexed (`tests/goldens/p1_model_*.json`), round-trip всех трёх режимов, проверка несоответствия дескрипторов и `ContentStore` |
| **P1-08** | Генераторы и бенчмарки | `pixora-testkit::generators::{PixelGen, DocGen}` (seed → идентичные буферы/документы; `DocGen` генерирует валидные документы RGBA/Indexed/Grayscale с линкованными cel’ами, тегом и палитрой; проверен round-trip через `ModelIr`); `crates/pixora-testkit/tests/p1_benchmarks.rs` (7 сценариев на `BenchHarness`; `#[ignore]` — запуск вручную, без порогов в CI) |
| **P1-09** | Интеграция, покрытие, отчёт | `fmt`/`clippy`/`test`/`doc` и `scripts/check.ps1` зелёные; `pixora-archtests` (5 тестов) зелёные; этот отчёт; обновлены [`README.md`](README.md) и корневой [`README.md`](../../README.md); решения/отклонения — в [`IADR-0002`](adr/IADR-0002-p1-core-model-decisions.md) |

---

## 3. Карта созданных/изменённых файлов P1

```
crates/pixora-core/src/lib.rs                         # подключение model/pixel/color, реэкспорты
crates/pixora-core/src/color/{mod.rs,math.rs,rgba.rs,format.rs,palette.rs,blend.rs,quantize.rs}
crates/pixora-core/src/geometry/bitmask.rs           # BitMask для Selection/blit_masked
crates/pixora-core/src/geometry/mod.rs
crates/pixora-core/src/pixel/{mod.rs,tile.rs,buffer.rs,draft.rs,content.rs}
crates/pixora-core/src/model/{mod.rs,types.rs,validate.rs,ir.rs}
crates/pixora-core/src/util/json.rs                  # empty_object(), From<u8>/From<u16>
crates/pixora-core/tests/support/mod.rs
crates/pixora-core/tests/p1_model_validation.rs
crates/pixora-core/tests/p1_model_ir.rs
crates/pixora-core/tests/goldens/{p1_model_rgba.json,p1_model_indexed.json}

crates/pixora-testkit/src/generators.rs
crates/pixora-testkit/src/lib.rs
crates/pixora-testkit/tests/p1_benchmarks.rs

scripts/check.ps1, scripts/check.sh                 # добавлен шаг cargo doc

Documentation/Implementation/P1_CORE_REPORT.md
Documentation/Implementation/adr/IADR-0002-p1-core-model-decisions.md
Documentation/Implementation/README.md
Documentation/Implementation/P1_PLAN.md              # статус
README.md                                            # статус и структура P1
```

---

## 4. Реализованные контракты (кратко)

### 4.1. Модель и валидаторы

- `Document { id, revision, sprite, selection, settings, metadata, contents: ContentStore, tile_arena: Arc<TileArena> }`; `Document::new` создаёт ревизию 1, пустое выделение и дефолтные настройки/метаданные; `Document::validate(&Policy)` и `Sprite::validate(&ContentStore, &Policy)` — чистые проверки без мутаций.
- `CanvasSpec { width, height, pixel_ratio }`; `background_preference` и `snap_to_grid` — в `DocumentSettings`, `grid` — в `Sprite.grid` (см. IADR-0002 §2.1). `PixelRatio` — положительные `u16`; `GridSpec` — положительные `width/height`, знаковые `origin_x/origin_y`.
- `Layer`: `order: u32` (в валидном документе siblings образуют `0..n-1`), `opacity: u8`, `blend_mode: BlendMode`, `flags` (5 булевых полей), `clipping`, `user_data: Option<JsonValue>` (только объект).
- `Frame.duration_ms: u16` (валидно 1..=65535; `0` → `VALUE_OUT_OF_RANGE`); `Cel` хранит знаковые `x,y: i32` и `z_index: i32`.
- `FrameTag.name`: 1..=64 символов (и не больше `Policy::limits.max_name_len`), `repeat: u16` (0 = бесконечно), `color: RgbColor` строго `#RRGGBB`.
- `Selection { mask: BitMask, bounds: Option<Rect>, mask_revision: u64 }`; `bounds` обязан совпадать с `mask.bounds()`.
- Валидатор документа проверяет все инварианты P1-01, включая: ≥1 слой и кадр, уникальность ID, существование/тип родителя, отсутствие циклов, `order`, ограничения фона (тип `image`, корень, `order=0`, `locked`, `opacity=255`, `blend_mode=normal`, не clipping, не более одного), clipping (не группа/не фон, есть ближайший нижний non-clipping sibling — не группа/не фон, `z_index` cel’ов = 0), cel’ы только на не-группах, формат контента = `color_mode.pixel_format()`, теги (существующие кадры, `start_index <= end_index`, лимиты), палитры (через `validate_palette_set` + порядок по кадрам + лимиты имён), `revision >= 1`.

### 4.2. Пиксельный движок

- `TILE_SIZE = 64`; `TileKey { tx, ty }`; `TileRef { index, generation }`; `Tile { width, height, bytes }` (1..=64); `TileArena::{alloc, alloc_tile, get, retain, release, stats, live_bytes, live_tiles, clear_pool}`.
- `PixelBuffer::{empty, from_raw, to_raw, get_pixel, empty_pixel, view, expanded, trimmed, stored_bytes, tile_count, tile_ref, tile_map, arena, format, width, height, size, empty_value}`; `empty_value` ненулевой только для `Indexed8`; отсутствие тайла читается как канонический пустой пиксель.
- `PixelView::{get_pixel, read_span, copy_region(IntRect), copy_region_rect(Rect), to_raw, buffer, format, width, height, size}`.
- `PixelDraft::new(&base)`: `read_pixel`, `read_span`, `copy_region`, `copy_region_rect`, `writable_tile(tx,ty) -> WritableTile`, `set_pixel`, `write_span(y,x0,&[PixelValue])`, `fill_rect(Rect, value)` (строго внутри буфера), `fill_rect_clipped(Rect, value)` (клип), `blit(source, src_rect, dst_x, dst_y)`, `blit_masked(..., &BitMask)` (маска в локальных координатах буфера-назначения), `finish(track_exact_dirty)`, `cow_copies()`, `working_tile_count()`.
- `DraftResult { buffer, delta, dirty, no_op }`; `TileDelta { tile_key, old_ref, new_ref }`; `TileDeltaSet { format, old_width, old_height, new_width, new_height, deltas }`; `apply`/`revert` проверяют формат/размеры/ref’ы и возвращают `Conflict`/`InvalidArgument`/`CorruptState` при несоответствии.
- `CelContent` (иммутабельный: `id`, `format`, `width`, `height`, `buffer` + `view`, `validate`, `into_buffer`), `ContentStore` (`insert`, `insert_shared`, `get`, `get_shared`, `remove`, `contains`, `len`, `iter`, `ids`, `logical_bytes`, `unique_bytes`).

### 4.3. Цвет

- `Rgba8`, `ColorValue` (`from_rgba`, `from_hex`, `from_palette_index`, `from_json`, `to_json`), `ColorMode`/`PixelFormat`/`PixelValue`, `rgba_to_gray`/`gray_to_rgba`, `ColorMapper`.
- `BlendMode` (19; `as_str`, `parse`, `FromStr`, `Display`, `ToJson`), `blend_rgb`, `composite_pixel`, `effective_opacity`, `onion_tint`.
- `median_cut(colors: &[(Rgba8,u32)], max_colors: u16) -> Vec<Rgba8>`, `quantize_pixels(pixels: &[Rgba8], max_colors: u16, preserve_transparency: bool) -> CoreResult<QuantizeResult>`.

### 4.4. `ModelIr`

- Поля JSON: `documentFormat`, `canvas`, `colorMode`, `colorSpace`, `layers`, `frames`, `cels`, `tags`, `palettes`, `activePaletteId` (опционально), `contents`, `settings` (включает `grid`, `snapToGrid`, `backgroundColorPreference`, опционально `userData`), `metadata` (`title?`, `createdAt?`, `modifiedAt?`, `appVersion?`, `custom?`, `extensions?`).
- Формы объектов: `canvas { width, height, pixelRatio { w, h } }`; `layers[] { id, parentId|null, kind, name, order, flags {visible,locked,background,continuous,collapsed}, opacity, blendMode, clipping, userData? }`; `frames[] { id, durationMs }`; `cels[] { layerId, frameId, contentId, x, y, opacity, zIndex }`; `tags[] { id, name, startFrameId, endFrameId, direction, repeat, color, userData? }`; `palettes[] { id, frameId, name?, source?, transparentIndex?, entries: [{ color, name? }] }`; `contents[] { contentId, format, width, height }`; `settings.grid { width, height, originX, originY }`.
- `ModelIr::from_document(&Document)` включает дескрипторы только для контентов, на которые ссылаются cel’ы; `into_document`/`into_document_with_policy` проверяют соответствие дескрипторов `ContentStore` и восстанавливают `Document` с пустым `Selection` (это эфемерное состояние, в IR не входит).

---

## 5. Отклонения и решения

Все отклонения/уточнения зафиксированы в [`IADR-0002`](adr/IADR-0002-p1-core-model-decisions.md); кратко:

1. `background_preference` — только в `DocumentSettings` (не в `CanvasSpec`); `grid` — только в `Sprite` (в IR сериализуется в `settings.grid`). Устранено дублирование, wire-форма `DOCM` сохранена.
2. `ModelIr`: палитры с inline `entries` (`color`, `name?`), опциональный `activePaletteId` верхнего уровня, `contents[]` дескрипторы в самом IR, `metadata.extensions`; `documentFormat: 1`. Неизвестные поля → `FORMAT_UNSUPPORTED`, ошибки типов/полей → `INVALID_ARGUMENT` с `details.path`.
3. `TileRef` — структура `{index, generation}`, а не `u32`; пул `TileArena` — по длине буфера (до 256 буферов / 8 MiB); `ContentStore` использует `Arc<CelContent>` (retain — клонирование `Arc`, release — drop).
4. `TileDeltaSet::apply/revert` в P1 поддерживает только буферы неизменного размера; расширение/trim — через `PixelBuffer::expanded`/`trimmed` с возвратом сдвига.
5. `BlendMode::parse` возвращает `CoreError`; формулы `color_dodge`/`color_burn` и `soft_light`/HSL — строго по `10_COLOR_MANAGEMENT.md` §4.2 (целочисленные, с `isqrt` для `sqrt`-ветки `soft_light`).
6. `QuantizeReport` — псевдоним `QuantizeResult`; при `preserve_transparency` и наличии `alpha == 0` индекс 0 резервируется под прозрачный цвет.
7. Централизованная карта ошибок валидаторов: лимиты → `LIMIT_EXCEEDED`; структурные нарушения → `INVALID_ARGUMENT`; числовые диапазоны → `VALUE_OUT_OF_RANGE`; ссылки → `LAYER_NOT_FOUND`/`FRAME_NOT_FOUND`/`NOT_FOUND`; циклы → `GRAPH_CYCLE`; теги → `TAG_RANGE_INVALID`; формат контента → `UNSUPPORTED_COLOR_MODE`; палитры → коды `color::palette`.

---

## 6. Результаты проверок

Полный локальный прогон `.\scripts\check.ps1` (Windows PowerShell, stable Rust toolchain) — **All checks passed**:

| Проверка | Результат |
|---|---|
| `cargo fmt --all -- --check` | зелёная |
| `cargo clippy --workspace --all-targets -- -D warnings` | зелёная (0 предупреждений) |
| `cargo test --workspace --all-targets --locked` | **212 passed, 0 failed, 2 ignored** |
| `cargo doc --workspace --no-deps --locked` | зелёная, без предупреждений |
| `pixora-archtests` | 5/5 (зависимости, слои, циклы, отсутствие сети/адаптеров в core) |

Детализация тестов:

- `pixora-core` unit: **138** (включая color/quantize/blend/geometry/bitmask/pixel/tile/buffer/draft/content/model);
- `pixora-core` integration: `p1_model_validation` — **11**, `p1_model_ir` — **8** (+1 ignored helper генерации golden-файлов);
- `pixora-observability`: **11**;
- `pixora-testkit`: unit **38**, `golden_fixture` **1**, `p1_benchmarks` — **0** (+1 ignored ручной бенчмарк);
- `pixora-archtests`: **5**.

`pixora-core` по-прежнему без внешних зависимостей (`[dependencies]` пуст), `#![forbid(unsafe_code)]`; `Cargo.lock` не изменился по составу зависимостей.

### 6.1. Наблюдения по микробенчмаркам P1-08 (не обещания производительности)

Запуск: `cargo test -p pixora-testkit --test p1_benchmarks -- --ignored --nocapture` (debug-профиль тестов, Windows, 19.12.2026; числа зависят от машины и не являются CI-порогами; baseline-файлы не коммитились):

| Бенчмарк | Итераций | median, нс | p95, нс | Комментарий |
|---|---:|---:|---:|---|
| `pixel_draft_1000px_1tile` | 30 | 388 900 | 408 800 | 1000 записей в одном тайле + `finish(true)` |
| `pixel_draft_1000px_100tiles` | 10 | 1 433 800 | 1 553 200 | 1000 записей по 100 тайлам + `finish(false)` |
| `tile_arena_alloc_release_1000` | 20 | 1 120 100 | 5 242 700 | 1000 alloc/release 64×64 RGBA8 (пул) |
| `region_union_subtract_64rects` | 50 | 93 187 200 | 95 650 100 | 64 итерации union/subtract над `Region` |
| `composite_pixel_64x64_all_19_modes` | 10 | 11 233 000 | 11 289 500 | 19 режимов × 4096 пикселей |
| `color_mapper_lru_2048_lookups` | 30 | 6 264 200 | 6 327 400 | 2048 обращений к `ColorMapper` (ёмкость 96) |
| `median_cut_512colors_to_32` | 5 | 1 458 000 | 1 488 000 | 512 взвешенных цветов → 32 |

Наблюдение: `Region::union/subtract` при частых изменениях (много прямоугольников, повторная нормализация) заметно дороже остальных примитивов в debug-профиле — это кандидат на оптимизацию/агрегацию dirty-регионов в P2/P5 (сейчас корректность и детерминизм важнее; порогов нет). `PixelDraft` с 100 тайлами ожидаемо дороже одного тайла из-за CoW-копий и точного dirty-скана; на 1000 пикселей в одном тайле копирование однократное.

---

## 7. Открытые вопросы и риски для следующих этапов

- **P2 (история/транзакции/рендер):** `TileDeltaSet` и `DraftResult` — готовый задел для `PixelDeltaChange`/Undo, но `apply/revert` пока только для неизменного размера; при проектировании `ChangeSet`/истории зафиксировать владение старыми `TileRef` (история должна удерживать ссылки до вытеснения) и определить, как расширение/trim контента выражается в дельтах (замена `ContentId`/`PixelBuffer` или дельта с изменением размеров).
- **P2/P5 производительность:** оптимизировать частые `Region`-операции (агрегация/ограничение числа прямоугольников) после появления реальных сценариев dirty-регионов; повторить бенчмарки в release-профиле и зафиксировать baseline.
- **P6 (`.pixora`/форматы):** решить, переносятся ли записи палитр из inline `ModelIr.palettes[].entries` в `PLTE` и как `contents[]` соотносится с `META`/`PIXL`; при изменении схемы — поднять `documentFormat` и добавить миграцию. `Assets` в IR пока не сериализуются (зарезервированы).
- **Цвет:** формулы `color_dodge`/`color_burn` в `10_COLOR_MANAGEMENT.md` §4.2 отличаются от классических W3C; при желании приблизиться к W3C — отдельное архитектурное решение + обновление golden-векторов. Для HSL/soft_light зафиксированы целочисленные аппроксимации; при появлении GPU-бэкенда сверить с CPU-эталоном.
- **Indexed-валидация:** проверка «индекс пикселя < entries.length» для содержимого cel’ов в P1 не выполняется валидатором документа (требует обхода пикселей и палитры по кадру; архитектура `10` §5.1 допускает трактовку вне диапазона как прозрачного с ошибкой/предупреждением) — вынести в P2/P3 при появлении операций с палитрами/рендера.
- **`background`-слой:** валидатор проверяет свойства слоя, но не непрозрачность пикселей его cel’ов (аналогично — задача операций/импорта/рендера).

---

## 8. Следующий шаг

Этап **P2 — History/Transactions · Rendering core** (по `21_DEVELOPMENT_ROADMAP.md`): `Change`/`ChangeSet`, `TransactionScope`/lease-политика, дерево истории и `PixelDeltaChange` на базе `TileDeltaSet`/`TileArena`, `DocumentStore`/снимки, CPU-эталонный композитор и кэш рендера. Перед реализацией — составить `P2_PLAN.md` с задачами, инвариантами и критериями приёмки (аналогично P1).
