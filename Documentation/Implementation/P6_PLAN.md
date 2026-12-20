# План этапа P6 — File Format Engine

- **Дата:** 19.12.2026
- **Статус:** завершён (задачи P6-01…P6-10 закрыты; отчёт — [`P6_CORE_REPORT.md`](P6_CORE_REPORT.md))
- **Основание:** [`../Architecture/21_DEVELOPMENT_ROADMAP.md`](../Architecture/21_DEVELOPMENT_ROADMAP.md) (§P6), `11_FILE_FORMAT_ENGINE.md`, `12_APPLICATION_API.md`, `10_COLOR_MANAGEMENT.md` (§7), `18_PERFORMANCE_ARCHITECTURE.md` (§10), `19_TESTING_ARCHITECTURE.md` (§3.4)
- **Предусловие:** P5 завершён (см. [`P5_CORE_REPORT.md`](P5_CORE_REPORT.md))
- **Итог:** фактические контракты, отклонения и ограничения — в [`P6_CORE_REPORT.md`](P6_CORE_REPORT.md) §5 и [`IADR-0007`](adr/IADR-0007-p6-file-format-engine-decisions.md).

---

## 1. Цель и границы этапа

**Цель:** реализовать сохранение/открытие/экспорт/импорт: `.pixora` (полный формат, миграции, recovery), PNG, Sprite Sheet + JSON, JSON metadata, ASE import/export, GIF export, палитровые кодеки; интегрировать FileService/WorkspaceRoot, scopes, аудит и артефакты; зафиксировать smoke-бенчмарки B1/B2/B3/B13 и fuzz-проверки парсеров.

**Входит в P6:**

- **`pixora-core::formats::compression`:** CRC32C (Castagnoli), CRC32 (IEEE), Adler-32; детерминированный zlib-writer (stored DEFLATE-блоки, RFC 1950) и полноценный inflate-reader (stored/fixed/dynamic Huffman) с лимитом вывода (защита от zip-бомб).
- **`.pixora`:** контейнер (Header 32 байта, chunk records, TOC, Footer 40 байт, CRC32C), кодеки raw/zlib, чанки `META`/`DOCM`/`PLTE`/`PIXL`/`THMB`/`PREV`/`EXTN`; канонический JSON; тайловый `PIXL` (тайл 64×64, `empty_value`, только присутствующие тайлы, края дополнены `empty_value`, `pixelHash=crc32c:<hex>`); `PREV`/`THMB` (PNG первого кадра, thumbnail ≤256 px nearest); `EXTN` для расширений; строгий reader (границы, CRC хранимого и распакованного payload, дубликаты/синглтоны, `tile_size=64`, `present_count`, `pixelHash`, `record_offset`, неизвестные optional/critical чанки, будущие версии `container`/`documentFormat`); recovery-режим (скан чанков при повреждённых TOC/footer, замена недоступных `PIXL` пустым контентом с `CONTENT_MISSING`/`CHUNK_CRC_MISMATCH`/`RECOVERY_PARTIAL`); `MigrationRegistry` с встроенной миграцией `documentFormat 0 → 1` (`FORMAT_MIGRATED`).
- **PNG:** reader color types 0/2/3/4/6, bit depth 8 + 1/2/4 для grayscale/indexed, все 5 PNG-фильтров, `PLTE`, `tRNS`, `tEXt`, CRC/границы/лимит распаковки; 16-bit и Adam7 → `FORMAT_UNSUPPORTED`; writer: RGBA8 (type 6), RGB8 (type 2), Indexed8 (type 3 + `PLTE`/`tRNS`), Gray (type 0) / GrayAlpha (type 4), filter 0, stored zlib.
- **Sprite Sheet + JSON:** раскладки `horizontal`/`vertical`/`rows`/`columns`/`packed` (детерминированный shelf-алгоритм), `border_padding`/`shape_padding`/`inner_padding`/`trim`/`extrude`/`ignore_empty`/`scale`/`power_of_two`/`background`; JSON `hash`/`array` (`frames`, `meta.app/version/image/format/size/scale/frameTags/layers`); `spriteSourceSize`/`sourceSize`/`trimmed`/`duration`.
- **GIF export:** GIF89a, глобальная/локальная палитры, `NETSCAPE2.0` loop (0 = бесконечно), LZW-кодер/декодер, выбор палитры `auto`/`global`/`per_frame`, точная палитра при ≤ лимита и median cut с `COLORS_REDUCED`, прозрачность (порог alpha < 128, резерв индекса), disposal 2/1, задержки `clamp(round(ms/10),1,65535)` + `GIF_DELAY_ROUNDED`; минимальный GIF-парсер/декодер для проверок.
- **JSON metadata:** схема `{app, schema_version:"1.0", document, layers, frames, tags, palettes, cels?, settings?, metadata}` + `counts`, `include_cels`/`include_palette_entries`/`include_user_data`/`include_settings`/`pretty`.
- **ASE/ASEPRITE:** reader (header/frame/chunk-проверки, 32/16/8 bpp, `0x2019` + старые `0x0004`/`0x0011`, слои/группы по `child_level`, флаги, blend 0..18, UUID в `userData.ase`, cels raw/linked/zlib/tilemap-skip, linked cels с наследованием placement/opacity цели, теги `0x2018`, user data `0x2020`, color profile `0x2007`, raw-сохранение slices/tilesets/external files/ICC в `metadata.extensions.ase.rawChunks`, опции `keep_groups`/`import_tilemaps`/`preserve_indexed`/`allow_partial`); writer (layers/groups, linked cel только при совпадении слоя/контента/placement/opacity/zIndex, zlib cels, палитры по кадрам, теги, rawChunks, `skip_unsupported_layers`, проверки int16 → `VALUE_OUT_OF_RANGE`, tilemap → `UNSUPPORTED_LAYER`).
- **Палитровые кодеки:** GPL, ACT (768/772), JASC-PAL, RIFF PAL (`0x0300`), COL (768/772), HEX; probe по magic/расширению; round-trip; предупреждения `ALPHA_DROPPED`/`PALETTE_NAMES_DROPPED`; лимит 256 записей.
- **FileService/WorkspaceRoot (`pixora-app`):** настраиваемые roots (`set_workspace_root`/`add_workspace_root`/`clear_workspace_roots`), нормализация относительных POSIX-путей, root-jail с канонизацией и проверкой симлинков, лимит `max_file_bytes`, атомарная запись temp+rename с backup/rollback (в т.ч. парная запись PNG+JSON), FNV-1a 64 fingerprint диска, `roots_json` без абсолютных путей.
- **Операции `PixoraApp`:** `open_document`, `save_document`, `save_document_as`, `list_roots`, `import_palette`, `export_palette`, `export_png`, `export_gif`, `export_spritesheet`, `export_json_metadata`, `export_ase`; `source_path`/`source_format`/`disk_state`/`saved_revision` в `DocumentEntry`, `already_open`, `FILE_CHANGED_ON_DISK`, `close_document(save=true)`, события `DocumentOpened`/`DocumentSaved`, аналитика/аудит через общий `execute`; экспорт читает только закоммиченный снимок (staging не входит), требует scope `export`, возвращает файл или artifact; `OPERATIONS`/`get_capabilities` обновлены.
- **Тесты:** core `p6_formats.rs` (18), `p6_pixora.rs` (14), `p6_ase.rs` (11); app `p6_files.rs` (9), `p6_export.rs` (11); golden `.pixora` (`p6_fixture_rgba.pixora`, `p6_fixture_indexed.pixora`); fuzz/property-проверки случайных/мутированных/усечённых байтов для `.pixora`/PNG/GIF/ASE/палитр; ручные ignored-бенчмарки `p6_benchmarks.rs` (B1/B2/B3/B13, 15 замеров).
- **Документация:** `P6_PLAN.md`, `P6_CORE_REPORT.md`, `adr/IADR-0007-p6-file-format-engine-decisions.md`; обновлены `Documentation/Implementation/README.md` и корневой `README.md`.

**Не входит в P6 (зафиксировано в отчёте и IADR-0007):**

- фоновая асинхронная обработка больших импортов/экспортов через TaskManager (прогресс/отмена на уровне задач) — базовая реализация синхронная, API-контракт `CANCELLED`/`meta.task_id` зарезервирован на следующие этапы;
- потоковый/параллельный writer и реальное DEFLATE-сжатие (writer использует детерминированные stored-блоки; inflate поддерживает все типы блоков);
- дисковый Artifact Store, autosave/recovery journal вне `open_document(allow_partial)`, персистентность in-memory состояния;
- PNG 16-bit/Adam7, импорт GIF, полноценный tilemap-рендер ASE и экспорт пользовательских userData/slices/tilesets ASE (сырые чанки сохраняются);
- полноценный MCP-каталог файловых инструментов (P7), Desktop UI (P8), hardening/rate limiting (P9).

---

## 2. Задачи

### P6-01. `pixora-core::formats::compression`

- `crc32c`, `crc32_ieee`, `adler32`, `zlib_compress` (stored DEFLATE), `zlib_decompress` (полный inflate: stored/fixed/dynamic, проверка zlib header/adler32, `LIMIT_EXCEEDED` при превышении лимита вывода).
- Known vectors CRC32C/CRC32/Adler32; round-trip размеров 0…70 000+; ошибки повреждения/усечения; распаковка реальных zlib-потоков из ASE-фикстуры.

### P6-02. `.pixora` контейнер

- `pixora-core/src/formats/pixora.rs`: `write_pixora`/`write_pixora_snapshot`/`read_pixora`/`looks_like_pixora`/`MigrationRegistry`; `PixoraWriteOptions{include_preview,include_thumbnail,include_extn}`; `DOCM` = канонический `ModelIr` JSON с палитрами в `PLTE` (`chunkIndex`/`entryCount`/`entryNames` в DOCM, обратная сборка entries при чтении); `META` манифест; `PIXL` тайлы; `PREV`/`THMB` PNG; `EXTN` (единственное хранение extensions; при `include_extn=false` опускается); строгая валидация; recovery-скан; миграция `0→1` (дефолтные `colorSpace`/`settings`/`metadata` + `FORMAT_MIGRATED`).
- Тесты `p6_pixora.rs`: golden-байты RGBA/Indexed, round-trip модель+рендер во всех режимах, детерминизм, linked cels (один `PIXL`), пустой контент (0 тайлов), `EXTN`/`THMB`/`PREV`, future/unknown chunks/flags/minor, будущий `documentFormat`, миграция v0→v1, CRC header/footer/TOC/payload/uncompressed, усечения, zip-бомба/лимиты, `tile_size`/`present_count`/`pixelFormat`/`pixelHash`/PLTE-ссылки/дубликаты, recovery TOC/footer/PIXL/недоступные META/DOCM.

### P6-03. PNG (чтение и запись)

- `pixora-core/src/formats/png.rs`: `decode_png(bytes, max_uncompressed) -> PngDecoded{width,height,color_type,bit_depth,rgba,gray,indexed,text}`; `encode_png_rgba`/`encode_png_rgb`/`encode_png_indexed`/`encode_png_gray`.
- Тесты: round-trip всех writer-режимов, subbyte 1/2/4-bit gray/indexed, tRNS (gray/RGB/indexed), фильтры 1–4, tEXt, ошибки (signature/CRC/truncation/interlace/16-bit/critical/фильтр/палитра/лимит).

### P6-04. Палитровые кодеки

- `pixora-core/src/formats/palette_codecs.rs`: `PaletteFormat::{Gpl,Act,JascPal,RiffPal,Col,Hex}`, `probe_palette_format`, `decode_palette`, `encode_palette`; GPL имена/alpha-колонка, ACT 768/772 + transparent index, JASC-PAL 0100, RIFF PAL 0x0300, COL 768/772, HEX 6/8 hex (alpha игнорируется с `ALPHA_DROPPED`), loss-warnings, лимит 256.

### P6-05. Sprite Sheet + JSON

- `pixora-core/src/formats/spritesheet.rs`: `SheetType`, `SheetDataFormat`, `SheetFrameInput`, `SheetOptions`, `SheetPlacement`, `SheetResult`, `SheetTagMeta`, `SheetLayerMeta`, `SheetMeta`, `build_sheet`, `build_sheet_json`.
- Детерминированный packed-shelf: сортировка по высоте/ширине/индексу, перебор ширин полок (`max_w`, `sqrt(area*1.2)`, `sqrt(area)`, `sum_w`), выбор по `(area, height, width)`; grid выравнивает кадры в ячейках; padding/extrude/trim/scale/power_of_two/background/ignore_empty; JSON hash/array.

### P6-06. GIF export

- `pixora-core/src/formats/gif.rs`: `GifOptions{loop_count,max_colors,palette_mode}`, `GifPaletteMode::{Auto,Global,PerFrame}`, `GifFrameInput`, `GifEncodeResult`, `encode_gif`; LZW-кодер (clear/EOI/ранний рост code size `next_code > 2^code_size`) и декодер; `parse_gif(bytes,max_pixels) -> DecodedGif`, `DecodedGif::frame_rgba`.
- Тесты: точный round-trip, loop/delay/прозрачность/disposal/global vs per-frame/quantization `COLORS_REDUCED`, LZW на больших/повторяющихся/шумных кадрах, ошибки парсера, fuzz.

### P6-07. ASE import/export

- `pixora-core/src/formats/ase.rs`: `read_ase(bytes,policy,&AseReadOptions)` → `AseImport{model,contents,warnings}`; `write_ase(document,&AseWriteOptions)` → `AseExport{bytes,warnings,frame_count,layer_count,cel_count,layers_written,cels_written,tags_written,palettes_written}`; `AseReadOptions{keep_groups,import_tilemaps,preserve_indexed,allow_partial}`, `AseWriteOptions{skip_unsupported_layers}`.
- Тесты `p6_ase.rs`: фикстура `sample.aseprite` (64×64, 4 кадра 120/100/160/100, слои Background/Hero/FX, opacity 200, тег `bounce` ping_pong, палитра 16 с именами, позиции), экспорт фикстуры + render-parity, round-trip RGBA/Indexed/Grayscale (слои/группы/теги/палитры), linked cel (вперёд/назад, наследование placement, отсутствие ложной связи при сдвиге), синтетические tilemap/old-palette/ICC/user-data, ошибки/лимиты/усечения/zlib-bomb, fuzz.

### P6-08. FileService/WorkspaceRoot и API-операции

- `pixora-app/src/files.rs`: `WorkspaceRoot`, `FileDiskState`, `normalize_relative_path`, `select_root`, `resolve_input_path`/`resolve_output_path`, `read_file_limited`, `disk_state_of`, `write_files_atomic` (temp+backup+rollback, проверка `overwrite` до записи), `hash_bytes` (FNV-1a 64), `roots_json`.
- `pixora-app/src/ops_files.rs`: `open_document` (probe `.pixora`/PNG/ASE/GIF-unsupported, PNG/ASE→`ModelIr`+`ContentStore`, remap всех ID через `app.ids`, пересборка буферов в общую `TileArena`, валидация, `mark_saved`, события/аудит, `already_open`, `FILE_CHANGED_ON_DISK`, `allow_partial`/`recover_partial`, `bind_context`), `save_document`/`save_document_as`/`save_document_internal` (`.pixora`, `compression_level` 0..9, `include_thumbnails`/`include_preview`/`include_extn`, overwrite/self-overwrite, external-change check, `saved_revision`), `import_palette` (`new`/`replace_active`, probe по magic/расширению, свободный кадр, сортировка палитр по позиции кадра, `PALETTE_INDEX_REMAP_REQUIRED` для indexed), `export_palette`, `list_roots`.
- `pixora-app/src/ops_export.rs`: `export_png`, `export_gif`, `export_spritesheet`, `export_json_metadata`, `export_ase`; общие помощники рендера/фона/масштаба/артефактов/путей; `Disallow` P1-параметров; лимиты; ответы по контракту `12_APPLICATION_API.md`.
- `pixora-app/src/app.rs`, `ops_document.rs`, `ops_query.rs`: новые поля `DocumentEntry`, workspace roots + публичные методы, диспетчеризация, `OPERATIONS`, `saved_revision` в `get_document_info`, `list_roots`/`workspace_state.roots`, `close_document(save=true)` через `save_document_internal`, очистка/события.

### P6-09. Тесты, golden и fuzz

- Core `p6_formats.rs` (18), `p6_pixora.rs` (14), `p6_ase.rs` (11); app `p6_files.rs` (9), `p6_export.rs` (11); golden `.pixora` (RGBA 20 936 байт, Indexed 8 727 байт); детерминированный SplitMix64-fuzz для всех парсеров (случайные/мутированные/усечённые байты — только структурированные ошибки, без паник).

### P6-10. Бенчмарки B1/B2/B3/B13, проверки, отчёт, IADR, README

- `crates/pixora-app/tests/p6_benchmarks.rs` (ignored, 15 замеров): B1 открытие `.pixora` (D2-like 128×128, 3 слоя, 8 кадров), B2 сохранение (full/no_thumbs), B3 импорт PNG 128×128 и ASE sample, B13 экспорт PNG (RGBA/RGB/Gray), GIF 8/24 кадров, Sprite Sheet (horizontal/packed+trim+extrude+scale), JSON metadata, ASE (D2 и 24 кадра).
- `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --all-targets --locked`, `cargo doc --workspace --no-deps --locked`, `.\scripts\check.ps1`.
- Документы: `P6_PLAN.md`, `P6_CORE_REPORT.md`, `adr/IADR-0007-p6-file-format-engine-decisions.md`; обновить `Documentation/Implementation/README.md` и корневой `README.md`.

---

## 3. DoD P6

1. `.pixora` пишется детерминированно и читается со строгой валидацией (CRC32C, границы, дубликаты, лимиты, future-версии), поддерживает recovery и миграцию `0→1`; golden-байты и round-trip модель+рендер подтверждены для RGBA/Indexed/Grayscale.
2. PNG reader покрывает color types 0/2/3/4/6, 8 бит + 1/2/4-bit gray/indexed, tRNS, фильтры 1–4; writer выдаёт RGBA/RGB/Indexed/Gray; ошибки/лимиты структурированы.
3. Палитровые кодеки GPL/ACT/JASC-PAL/RIFF PAL/COL/HEX проходят round-trip и проверки ошибок/warnings; Sprite Sheet и GIF проходят пиксельные/структурные/JSON-проверки; ASE читает `sample.aseprite` и обеспечивает round-trip render parity во всех режимах.
4. `PixoraApp` выполняет `open_document`/`save_document`/`save_document_as`/`export_*`/`import_palette`/`export_palette`/`list_roots` через `FileService` (roots, root-jail, относительные пути, overwrite, атомарность, лимиты), не ломая scope-модель, аудит, артефакты и MCP-срез P4.
5. Fuzz-smoke парсеров не вызывает паник; ручные B1/B2/B3/B13 замеры сняты и зафиксированы в отчёте.
6. `pixora-core` dependency-free; `pixora-app` зависит только от `pixora-core` (dev — `pixora-testkit`); `pixora-mcp` — только `pixora-app` + `pixora-observability` (dev — `pixora-testkit`); archtests 9/9.
7. `fmt`/`clippy -D warnings`/`test --workspace --all-targets --locked`/`doc`/`check.ps1` зелёные; P6_PLAN, P6_CORE_REPORT, IADR-0007 и README обновлены.

---

## 4. Риски и меры

| Риск | Влияние | Мера |
|---|---|---|
| Zip-бомбы/повреждённые контейнеры | OOM/паника | Лимиты распаковки до выделения (`max_uncompressed_bytes`/`max_file_bytes`), inflate с limit, проверка границ/CRC/length, fuzz-тесты |
| Расхождение `.pixora` writer/reader | Потеря данных/несовместимость | Единый `ModelIr` + независимый test-side парсер/сборщик контейнера в тестах, golden-байты, round-trip render parity |
| Path traversal/симлинки/абсолютные пути | Выход за workspace root | `normalize_relative_path`, canonicalize+`starts_with(root)`, проверка симлинков, тесты `../`, absolute, drive, symlink |
| Неатомарная парная запись PNG+JSON | Битый лист | `write_files_atomic`: temp в том же каталоге, backup/rollback, проверка FILE_EXISTS до записи; тест «JSON существует → PNG не создан» |
| Потеря точности при экспорте (RGB/Gray/Indexed/GIF/ASE) | Неожиданные пиксели | Явные ошибки (`UNSUPPORTED_COLOR_MODE`/`UNSUPPORTED_LAYER`/`VALUE_OUT_OF_RANGE`) либо предупреждения (`TRANSPARENCY_DROPPED`, `HUE_LOST`, `COLORS_REDUCED`, `GIF_DELAY_ROUNDED`, `METADATA_NOT_EXPORTED`, `INDEXED_TO_RGBA`, ...), проверки декодерами |
| LZW GIF ошибки code-size/dictionary | Нечитаемый GIF | Собственный декодер в тестах, round-trip на больших/повторяющихся/шумных кадрах, фикс раннего роста code size |
| Stored DEFLATE writer | Большие файлы/время | Зафиксировано в IADR-0007/отчёте; inflate читает сжатые потоки; оптимизация (реальный deflate/параллельность) — кандидат на P9 |
| Staging/незакоммиченные данные попадают в экспорт | Нарушение изоляции | Экспорт читает `entry.engine.snapshot()`; тест со staged `draw_pixel` + commit |
| Симлинк-тесты на Windows без прав | Ложные пропуски | Тест пытается создать symlink и корректно пропускает проверку, если ОС запрещает; path-jail покрыт остальными кейсами |

---

## 5. Ссылки

- Отчёт: [`P6_CORE_REPORT.md`](P6_CORE_REPORT.md)
- Решения: [`adr/IADR-0007-p6-file-format-engine-decisions.md`](adr/IADR-0007-p6-file-format-engine-decisions.md)
- Предыдущий этап: [`P5_CORE_REPORT.md`](P5_CORE_REPORT.md), [`IADR-0006`](adr/IADR-0006-p5-tool-engine-animation-rendering-cache.md)
- Следующий этап: P7 — Full MCP (`21_DEVELOPMENT_ROADMAP.md`)
