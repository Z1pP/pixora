# Отчёт этапа P6 — File Format Engine

> **Обновление Stage 9:** ограничение stored DEFLATE writer’а закрыто — `zlib_compress` теперь пишет детерминированный LZ77 + fixed/dynamic Huffman DEFLATE (stored fallback), golden `.pixora` обновлены (2 188/2 087 Б), см. [`STAGE9_DEFLATE_ENCODER_REPORT.md`](STAGE9_DEFLATE_ENCODER_REPORT.md). Остальные ограничения P6 в силе.

> **Обновление Stage 13:** ограничения PNG reader закрыты — поддержаны 16-bit (конвертация в 8-bit) и Adam7 interlace; GIF export получил дизеринг и diff-кадры (`optimize_frames`), см. [`STAGE13_FORMATS_REPORT.md`](STAGE13_FORMATS_REPORT.md). Остальные ограничения P6 в силе.

- **Дата:** 19.12.2026
- **Статус:** завершён (задачи P6-01…P6-10 закрыты, DoD P6 выполнен)
- **Основание:** [`P6_PLAN.md`](P6_PLAN.md), `Documentation/Architecture/11_FILE_FORMAT_ENGINE.md`, `12_APPLICATION_API.md`, `10_COLOR_MANAGEMENT.md` (§7), `18_PERFORMANCE_ARCHITECTURE.md` (§10), `19_TESTING_ARCHITECTURE.md` (§3.4), `21_DEVELOPMENT_ROADMAP.md` (§P6)
- **Предусловие:** P5 завершён ([`P5_CORE_REPORT.md`](P5_CORE_REPORT.md), [`IADR-0006`](adr/IADR-0006-p5-tool-engine-animation-rendering-cache.md))
- **Решения и отклонения:** [`adr/IADR-0007-p6-file-format-engine-decisions.md`](adr/IADR-0007-p6-file-format-engine-decisions.md)

---

## 1. Что сделано

Реализован файловый слой Pixora 1.0: `.pixora`-контейнер с CRC32C, кодеками raw/zlib, recovery и миграциями; PNG reader/writer; палитровые кодеки; Sprite Sheet + JSON; GIF export; JSON metadata; ASE import/export; FileService с workspace roots, root-jail и атомарной записью; API-операции `open_document`/`save_document`/`save_document_as`/`export_*`/`import_palette`/`export_palette`/`list_roots`; fuzz-smoke и golden `.pixora`; ручные бенчмарки B1/B2/B3/B13. Все крейты остались без внешних зависимостей и `unsafe`, `pixora-core` dependency-free.

### 1.1. Компрессия и контрольные суммы (`pixora-core::formats::compression`)

- `crc32c` (Castagnoli), `crc32_ieee` (PNG), `adler32`, `zlib_compress`, `zlib_decompress`; проверены known vectors (`123456789` → `0xE3069283`/`0xCBF43926`, `Wikipedia` → `0x11E60398`).
- `zlib_compress` — детерминированные stored DEFLATE-блоки (≤65 535 байт, `0x78 0x01`, Adler-32 BE): валидный RFC 1950 без реального сжатия.
- `zlib_decompress` — полный inflate (stored/fixed/dynamic Huffman, back-references, проверка zlib header/FCHECK/Adler-32), лимит вывода → `LIMIT_EXCEEDED`; протестирован на реальных zlib-потоках `sample.aseprite`.

### 1.2. `.pixora` контейнер (`pixora-core::formats::pixora`)

- **Writer** (`write_pixora`, `write_pixora_snapshot`): Header 32 байта (`PIXORA\r\n`, major 1, minor 0, flags, header_size 32, CRC32C первых 20 байт, reserved), chunk records (fourcc/index/flags/stored_length/crc_stored/payload), TOC (entry_count + 48-байтовые записи), Footer 40 байт (`PIXEND\r\n`, toc_offset/length/count/crc). Чанки в каноническом порядке: `META, DOCM, PLTE(n), PIXL(n), THMB?, PREV?, EXTN?`.
  - `DOCM` — канонический JSON `ModelIr`; палитровые `entries` выносятся в `PLTE` (в DOCM остаются `chunkIndex/entryCount/entryNames?`).
  - `META` — манифест (`pixora.container/documentFormat`, `app`, `documentId`, `title`, `createdAt/modifiedAt`, `canvas`, `colorMode`, `counts`, `contents[{contentId,chunkIndex,format,width,height,tileSize:64,tilesX,tilesY,presentTiles,pixelHash:"crc32c:<hex>"}]`, `palettes`, `chunks`, `features`, `extensions`).
  - `PLTE` — `entryCount u16`, `format u16=0 (RGBA8)`, `transparent_index u8`, `has_transparent u8`, reserved[2], RGBA-записи; raw.
  - `PIXL` — `pixel_format` (1 RGBA8/2 Indexed8/3 Gray8A), `empty_value`, `tile_size=64`, `tiles_x/tiles_y`, `width/height`, `present_count`, записи `(tx u16, ty u16, 64×64×bpp)` в порядке `(ty, tx)` только для тайлов с непустыми пикселями; края дополнены `empty_value`; zlib.
  - `THMB` — PNG первого кадра ≤256 px (nearest-даунскейл по большей стороне); `PREV` — PNG первого кадра 1:1 (оба raw); рендер через `Compositor` с прозрачным фоном.
  - `EXTN` — JSON `{"extensions": {...}}` (zlib), единственное место хранения `metadata.extensions`: writer удаляет `extensions` из DOCM (в т.ч. при `include_extn=false`, чтобы опция предсказуемо опускала расширения), reader вливает обратно в `metadata.extensions`.
  - `PixoraWriteOptions{include_preview, include_thumbnail, include_extn}`; вывод полностью детерминирован (два writer’а дают идентичные байты).
- **Reader** (`read_pixora(bytes, policy, recover_partial)`):
  - проверяет размер файла (`max_file_bytes`), магию, header_size/CRC, major/minor/flags (major>1/0 → `FORMAT_UNSUPPORTED`, minor новее → `UNSUPPORTED_MINOR_VERSION`, flags → `UNKNOWN_FLAGS_IGNORED`), footer magic, `toc_offset+toc_length == footer_start`, TOC CRC/count/length, каждую запись (offset в границах, fourcc/index/flags/stored_length/crc_stored совпадают с TOC), уникальность `(fourcc,index)`, синглтоны `META/DOCM/THMB/PREV/EXTN` только с index 0 и ≤1 раз;
  - декодирует payload (raw length match; zlib с лимитом `min(uncompressed_length, max_uncompressed_bytes)`; `uncompressed_length > max_uncompressed` → `LIMIT_EXCEEDED`; проверка CRC32C хранимого и распакованного payload);
  - неизвестные чанки: с битом `optional` → `UNKNOWN_CHUNK_SKIPPED`, без → `FORMAT_UNSUPPORTED`;
  - `META`/`DOCM` JSON разбираются строгим парсером; `DOCM` валидируется через `ModelIr::from_json_with_policy` (ошибки парсинга/модели → `FORMAT_CORRUPT`, `FORMAT_UNSUPPORTED` пробрасывается);
  - `META.contents` ↔ `PIXL` ↔ `DOCM.contents`: дубликаты `contentId`/`chunkIndex` запрещены, каждый `PIXL` упомянут ровно один раз; `PLTE` — каждая палитра DOCM ссылается на существующий `PLTE`, каждый `PLTE` ровно один раз упомянут, `entryCount` совпадает;
  - `PIXL`: `tile_size==64` (иначе `FORMAT_UNSUPPORTED`), неизвестный `pixel_format` → `FORMAT_UNSUPPORTED`, соответствие формата/размеров дескриптору, точная длина по `present_count`, границы/сортировка/уникальность координат тайлов, `pixelHash` (CRC32C распакованного буфера);
  - `THMB`/`PREV` валидируются `decode_png` (лимит 16 MiB); `EXTN` — валидный JSON;
  - `documentFormat > 1` → `FORMAT_UNSUPPORTED` (`details.actualDocumentFormat/supportedDocumentFormat`), `< 1` → `MigrationRegistry::with_builtins()` (встроенная миграция `0→1`: `documentFormat=1`, дефолтные `colorSpace:"sRGB"`, `settings` (grid 16, snapToGrid=false, backgroundColorPreference=checker), `metadata={}`, предупреждение `FORMAT_MIGRATED`).
- **Recovery:** при ошибке строгой проверки и `recover_partial=true` сканирует записи чанков от offset 32 (ASCII-uppercase fourcc, границы, CRC хранимого/распакованного payload); битые/отсутствующие `PIXL` подставляются пустыми с `CHUNK_CRC_MISMATCH`/`CONTENT_MISSING`/`RECOVERY_PARTIAL`, контент заменяется пустыми пикселями (`empty_value`); недоступные `META`/`DOCM` → ошибка строгого прохода (`FORMAT_CORRUPT`).
- **Golden:** `p6_fixture_rgba.pixora` (20 936 байт) и `p6_fixture_indexed.pixora` (8 727 байт) — байты фиксированного `support::fixture(mode)` с preview/thumbnail/extn.

### 1.3. PNG (`pixora-core::formats::png`)

- **Reader** `decode_png(bytes, max_uncompressed) -> PngDecoded{width,height,color_type,bit_depth,rgba,gray,indexed,text}`: color types 0/2/3/4/6, bit depth 8 + 1/2/4 для gray/indexed, все 5 фильтров (None/Sub/Up/Average/Paeth), `PLTE`, `tRNS` (gray 16-bit sample, RGB 6 байт, indexed alpha-таблица), `tEXt` (key→value), CRC каждого чанка, границы, `IEND` обязателен; 16-bit и Adam7 → `FORMAT_UNSUPPORTED`; неизвестные критические чанки → `FORMAT_UNSUPPORTED`, ancillary игнорируются; ожидаемый распакованный размер и inflate ограничены `max_uncompressed` (`LIMIT_EXCEEDED`); ошибки → `FORMAT_CORRUPT`.
- **Writer:** `encode_png_rgba` (type 6), `encode_png_rgb` (type 2), `encode_png_indexed` (type 3 + `PLTE`/`tRNS`, tRNS обрезается, `transparent_index` → alpha 0), `encode_png_gray` (type 0 без alpha / type 4 с alpha); filter 0, stored-zlib IDAT, CRC32 IEEE; детерминированы.
- **Импорт в приложении:** `png_to_model` (RGBA8; indexed + `preserve_indexed` → `ColorMode::Indexed` с палитрой и прозрачным индексом/добавлением `#00000000` при <256 записях, fallback RGBA8 + `INDEXED_TRANSPARENCY_UNAVAILABLE` при полной непрозрачной палитре; gray → `ColorMode::Grayscale`/`Gray8a`; `tEXt` → `metadata.extensions.png.text`). `preserve_indexed=false` → RGBA8.

### 1.4. Палитровые кодеки (`pixora-core::formats::palette_codecs`)

- `PaletteFormat::{Gpl, Act, JascPal, RiffPal, Col, Hex}` (`as_str`, `extension`, `parse`), `probe_palette_format(ext, bytes)`, `decode_palette(format, bytes) -> PaletteDecodeResult{entries, warnings}`, `encode_palette(format, palette) -> (bytes, warnings)`.
- **GPL:** `GIMP Palette`, `Name:`/`Columns:`/`#`, строки `R G B [alpha|name...]`; writer `Name:`/`Columns: min(n,16)`/`%3d %3d %3d[\tname]` (alpha не пишется → `ALPHA_DROPPED`).
- **ACT:** 768/772 байта (big-endian count/transparent index); writer 772 (transparent index = `palette.transparent_index`/alpha=0 запись/`0xFFFF`), names/alpha → предупреждения.
- **JASC-PAL:** `JASC-PAL\n0100\n<count>\nR G B...`; строгая проверка count/диапазонов.
- **RIFF PAL:** `RIFF`/`PAL ` + `data` (version `0x0300`, count u16 LE, RGBA-записи); writer корректно считает размер RIFF.
- **COL:** 768 (256 RGB) или 772 (count u16 LE + 2 reserved + RGB); writer 768.
- **HEX:** строки `RRGGBB[AA]` (опционально `#`, inline-комментарии `//`, `;`, `#`); 8-значный alpha валидируется и игнорируется с `ALPHA_DROPPED`; writer `rrggbb\n`.
- Round-trip всех форматов; лимит >256 записей → `LIMIT_EXCEEDED`; ошибки → `FORMAT_CORRUPT`/`FORMAT_UNSUPPORTED`; `PALETTE_NAMES_DROPPED` для форматов без имён (GPL имена сохраняет).

### 1.5. Sprite Sheet + JSON (`pixora-core::formats::spritesheet`)

- `SheetType::{Horizontal, Vertical, Rows, Columns, Packed}`, `SheetDataFormat::{Hash, Array}`, `SheetFrameInput`, `SheetOptions`, `SheetPlacement`, `SheetResult`, `SheetMeta{image_filename, scale, format, tags, layers}`, `build_sheet`, `build_sheet_json`, `sheet_json_dimensions`, `limit_error`, `rect_to_json`.
- Layouts: grid-раскладки (horizontal/vertical/rows/columns) с выравниванием по максимальному размеру ячейки в столбце/строке и центрированием кадра; `packed` — детерминированный shelf (сортировка по высоте/ширине/индексу; ширины-кандидаты `max_w`, `ceil(sqrt(area*1.2))`, `ceil(sqrt(area))`, `sum_w`; выбор по `(площадь, высота, ширина)`).
- Опции: `border_padding`, `shape_padding`, `inner_padding`, `trim` (bbox по alpha>0, `spriteSourceSize`/`sourceSize`), `extrude` (дублирование краевых пикселей в зазор), `ignore_empty`, `scale` 1..=16 nearest, `power_of_two`, `background` (композит всего листа), `data_format`. `SheetOptions::validate` отклоняет `columns+rows`, отсутствие обязательного параметра, `extrude>shape_padding`, `scale` вне 1..=16, 0 кадров.
- JSON: `frames` (hash: ключ — имя; array: `filename`), поля `frame{x,y,w,h}`, `rotated:false`, `trimmed`, `spriteSourceSize`, `sourceSize`, `duration`; `meta{app:"Pixora", version:"1.0.0", image, format:"RGBA8888", size, scale, frameTags, layers}`; направления `forward|reverse|ping_pong|ping_pong_reverse`.

### 1.6. GIF export (`pixora-core::formats::gif`)

- `GifOptions{loop_count, max_colors, palette_mode}`, `GifPaletteMode::{Auto, Global, PerFrame}`, `GifFrameInput{duration_ms, rgba}`, `GifEncodeResult{bytes,width,height,frame_count,frame_delays_cs,total_duration_ms,global_palette,per_frame_palettes,colors_reduced,warnings}`, `encode_gif(frames,width,height,&options)`.
- GIF89a: GCT + локальные таблицы, `NETSCAPE2.0` loop **всегда** пишется с явным `loop_count` (0 = бесконечно, 65535 — валидное значение), GCE (disposal 2 при прозрачном индексе, иначе 1), полные кадры, trailer.
- Палитры: точная глобальная при числе уникальных непрозрачных цветов ≤ лимита (−1 при прозрачности) в `auto`; иначе median cut по гистограмме (глобально или на кадр) с `COLORS_REDUCED`; `max_colors` 2..=256; прозрачность `alpha < 128` (индекс добавляется в палитру); опция `palette: global` форсирует одну палитру, `per_frame` — локальные на каждый кадр.
- Задержки: `delay_cs = clamp(round(ms/10), 1, 65535)`, `GIF_DELAY_ROUNDED` при `ms % 10 != 0` или ограничении.
- LZW: `min_code_size = max(2, ceil_log2(next_pow2(palette_len)))`, CLEAR/EOI, рост ширины кода `next_code > (1 << code_size)` (согласовано с задержкой декодера на один вход), сброс словаря при 4096.
- Верификационный парсер/декодер: `parse_gif(bytes, max_pixels) -> DecodedGif{width,height,loop_count,frames}`, `DecodedGifFrame{indices,palette,transparent_index,delay_cs,disposal}`, `DecodedGif::frame_rgba(index)`; требует trailer, поддерживает GCT/LCT/расширения, отклоняет некорректные данные/превышение `max_pixels`.

### 1.7. ASE/ASEPRITE (`pixora-core::formats::ase`)

- **Reader** `read_ase(bytes, policy, &AseReadOptions) -> AseImport{model, contents, warnings}`: проверка размера файла (`max_file_bytes`), header (magic `0xA5E0`, `file_size`, frames, width/height, depth 8/16/32, canvas pixels ≤ `max_canvas_pixels`), frame headers (`0xF1FA`, границы, old/new chunk count), границ и размеров чанков; неизвестные чанки → `UNKNOWN_CHUNK_SKIPPED`, `0x2016/0x2021` → предупреждения; распаковка cel’ов с лимитом `max_uncompressed_bytes` (`LIMIT_EXCEEDED`).
  - Глубина: 32→RGBA8, 16→Gray8a, 8→Indexed8 (палитры `0x2019` + старые `0x0004`/`0x0011` со шкалой 255/63; обновление на том же кадре заменяет запись; Indexed без палитры получает дефолтную 256-цветную с `transparent_index`; `preserve_indexed=false` → RGBA8 с `INDEXED_TO_RGBA`).
  - Слои: дерево по `child_level` (stack), image/group/tilemap, reference (флаг 64), flags (visible=1, editable→locked=!2, background=8, continuous=16, collapsed=32), blend 0..18 → 19 режимов (`BLEND_MODE_APPROXIMATED`), UUID → `user_data.ase.uuid`; `keep_groups=false` — группы пропускаются, дети в корень, `GROUP_PROPERTIES_DROPPED`; `import_tilemaps=false` — слой пропускается с `TILEMAP_UNRESOLVED` (пустой результат при `allow_partial` → fallback-слой «Layer 1»).
  - Cel’ы: raw (0), zlib (2), linked (1; два прохода, вперёд/назад/цепочки; **наследуют placement/opacity/zIndex цели**; неразрешимые → ошибка или `LINKED_CEL_UNRESOLVED` при `allow_partial`), tilemap (3) → `TILEMAP_UNRESOLVED`; дубликат cel’а на слой/кадр → `FORMAT_CORRUPT`; `z_index`/координаты/opacity переносятся.
  - Теги `0x2018` (from/to в границах, direction 0..3, repeat, legacy RGB; нулевой RGB → `#CCCCCC`; User Data тега может задать RGBA); User Data `0x2020` (properties-типы 0x01..0x13, `maps`, `text`, `color`) → `extensions.ase.userData` (субъект `sprite`/`layer`/`cel`/`tag`/`slice`/`tileset`/`other`; palette/color-profile субъект не сбрасывают).
  - Color Profile `0x2007`: type 0 → `Unspecified`, 1 → `Srgb`, 2 (ICC) → rawChunk `{type:0x2007, hex, icc_bytes}`; `0x2008/0x2022/0x2023` → rawChunks `{type, hex}` в `metadata.extensions.ase.rawChunks`.
  - `Document` собирается через `ModelIr::from_document` + `ContentStore`; валидируется `Document::validate` (ошибка → `INVALID_IMPORT_RESULT`).
- **Writer** `write_ase(document, &AseWriteOptions) -> AseExport{bytes, warnings, frame_count, layer_count, cel_count, layers_written, cels_written, tags_written, palettes_written}`: header 128 байт (patch `file_size`/frames/canvas/depth/flags=1/speed=первый кадр/transparent_index/pixel ratio/grid), кадры (`0xF1FA`, patch size/count), в первом кадре: палитра при смене, теги `0x2018` (валидные; `TAG_REMOVED`), слои `0x2004` pre-order с `child_level`, rawChunks, затем cel’ы; в последующих — палитры при смене и cel’ы. Cel’ы: linked (type 1) только если ранее в том же слое был cel с тем же `contentId`, x, y, opacity, zIndex; иначе type 2 (zlib stored). Проверки: координаты/размеры cel’а int16/u16 → `VALUE_OUT_OF_RANGE`; tilemap-слои → `UNSUPPORTED_LAYER` или пропуск с `UNSUPPORTED_LAYER_SKIPPED`; отсутствующий контент → `FORMAT_CORRUPT`; `metadata.custom` → `METADATA_NOT_EXPORTED`.

### 1.8. FileService, API-операции и экспорт (`pixora-app`)

- **`files.rs`:** `WorkspaceRoot{root_id, display_name, path, writable}`, `FileDiskState{size, hash}`, `normalize_relative_path` (POSIX-нормализация `\`→`/`; отклоняет пустые, >1024, NUL, абсолютные/`C:`, сегменты `''`/`.`/`..` и с завершающей `.`/пробелом), `select_root`, `resolve_input_path` (существование, canonicalize, root-jail, обычный файл), `resolve_output_path` (создание/канонизация родителей, root-jail, защита от симлинков), `read_file_limited` (`max_file_bytes` → `LIMIT_EXCEEDED`), `disk_state_of`, `write_files_atomic` (проверка `writable`, резолв всех путей и `FILE_EXISTS` до записи, temp в том же каталоге + `sync_all`, backup существующих целей, переименования, откат при ошибке), `hash_bytes` (FNV-1a 64 hex), `roots_json` (без абсолютных путей), `READ_FORMATS`/`WRITE_FORMATS`.
- **`app.rs`:** `DocumentEntry` расширен `source_format`, `disk_state`, `saved_revision`; `PixoraApp` — `workspace_roots` + публичные `set_workspace_root`/`add_workspace_root`/`clear_workspace_roots`; диспетчеризация файловых операций в `ops_files`/`ops_export`; `execute_inner` доступен крейту.
- **`ops_files.rs`:**
  - `open_document`: `documents:create`+`documents:read`; чтение файла с лимитом; `already_open` по нормализованному `source_path` (+ сверка fingerprint → `FILE_CHANGED_ON_DISK`); probe формата (`pixora`/PNG/ASE; GIF → `FORMAT_UNSUPPORTED`; прочее → `FORMAT_UNSUPPORTED`, известное расширение с битой сигнатурой → `FORMAT_CORRUPT`); импорт `.pixora` (с `options.allow_partial`/`recover_partial`), PNG (`preserve_indexed`), ASE (`keep_groups`/`import_tilemaps`/`preserve_indexed`/`allow_partial`); `remap_and_publish` переназначает все ID (layers/frames/palettes/contents/tags), пересобирает буферы в единую `TileArena`, валидирует (`into_document_with_policy`), `mark_saved()`, пишет `source_path/source_format/disk_state/saved_revision`, события `DocumentOpened`/`WorkspaceChanged`, активный документ, контекст (`bind_context`), ответ `{document_id, revision:1, format, title, canvas, color_mode, warnings, already_open:false, source_path, no_change:false, context_id?}`.
  - `save_document`/`save_document_as`/`save_document_internal`: `documents:write`, writable root, путь из параметра/текущий (`SAVE_PATH_REQUIRED`), проверка внешнего изменения при сохранении в тот же путь (`FILE_CHANGED_ON_DISK`), `overwrite` или self-overwrite, `compression_level` 0..9, `include_preview/include_thumbnails/include_extn` (по умолчанию true), запись `write_pixora`, лимит `max_file_bytes`, атомарная запись, обновление `source_path/disk_state/saved_revision` + `mark_saved()` + событие `DocumentSaved`, ответ `{document_id, path, revision, saved_revision, bytes_written, format:"pixora", warnings}`.
  - `import_palette`: `documents:write`; чтение файла, probe формата (magic/расширение) или явный `format`; `decode_palette`; `mode=new|replace_active`; `new` → `create_palette(activate=true)` на указанном/свободном кадре (нет свободного → `CONFLICT no_free_frame`), `replace_active` → `set_palette` для активной/указанной/`palette_id` палитры (для Indexed другое число записей → `PALETTE_INDEX_REMAP_REQUIRED`); имена записей переносятся через `{hex, name}` (мутация `palette_entry_color` теперь игнорирует поле `name` при разборе `ColorValue`); ответ `{palette_id, frame_id, entry_count, revision, undo_entry_id, warnings}`.
  - `export_palette`: `export`; активная/указанная палитра, `encode_palette`, файл через root или artifact; ответ `{output, format, entry_count, warnings}`; `media_type` `text/plain` для GPL/JASC/HEX, `application/octet-stream` для ACT/RIFF/COL.
  - `export_output_for_path`/`store_artifact_output` — общие помощники для файла/артефакта (используются `ops_export`).
  - `list_roots` — roots без абсолютных путей (`formats_read`/`formats_write`).
- **`ops_export.rs`:** все экспорты проверяют scope `export`, читают только committed `snapshot`, не меняют документ/историю.
  - `export_png`: `frame_id`/`frame_index` (по умолчанию активный кадр контекста/0), `region` (клип холстом; вне холста → `OUT_OF_BOUNDS`), `background` (`transparent`|hex), `color_mode` (`auto`|`rgba`|`rgb`|`indexed`|`grayscale`), `scale` 1..=16 nearest, `compression_level` 0..9, `path?`, `overwrite?`; режимы/предупреждения как в §1.3/`IADR-0007`; ответ `{output, width, height, effective_scale, frame_id, frame_index, color_mode_used, revision, warnings}` (+ `region?`).
  - `export_gif`: выбор кадров `tag_id` | `frame_ids` | `frame_indices` (взаимоисключающе), `use_tag_repeat`, `loop` 0..65535, `scale`, `background` (`transparent`|`#RRGGBB`), `palette` (`auto`|`global`|`per_frame`), `max_colors` 2..256, `dither` (`none`; иначе `UNSUPPORTED_PARAMETER`), `path?`, `overwrite?`; последовательность через `animation::export_sequence` (направления/повторы, `TAG_REPEAT_ZERO_AS_ONE`), лимит `max_gif_frames`; рендер полных кадров, `encode_gif`; слияние предупреждений без дублей; ответ `{output, frame_count, width, height, loop, total_duration_ms, effective_scale, frames_used[{frame_id,frame_index,duration_ms,delay_cs}], color_handling{global_palette,per_frame_palettes,colors_reduced}, revision, warnings}` (+ `tag_id?`).
  - `export_spritesheet`: `path?`/`sheet_path?`/`data_path?`, `overwrite?`, `type` (`horizontal|vertical|rows|columns|packed`), `columns?`/`rows?`, `border_padding`/`shape_padding`/`inner_padding` (0..=1024), `trim`, `extrude` (0..=16, ≤ shape_padding), `ignore_empty`, `scale`, `power_of_two`, `frames{frame_ids?|frame_indices?}`/top-level селекторы/`tag_id?`, `use_tag_repeat`, `layer_id?`, `data_format` (`hash|array`), `image_filename?`, `background?`, `compression_level?`; P1-параметры `split_layers/split_tags/merge_duplicates/trim_by_grid` → `UNSUPPORTED_PARAMETER`; `layer_id` фильтрует документ до поддерева слоя (слой принудительно видим, reference исключены); рендер кадров в `SheetFrameInput`, `build_sheet` + лимит `max_sprite_sheet_pixels`, имена `<title> <seq_pos>.png`, `meta.image`, `frameTags` (выбранный тег с `from=0..len-1` / все теги / `[]`), `layers` — все слои; вывод artifact-bundle (2 артефакта) или парная атомарная запись (temp+rename с откатом, `FILE_EXISTS` до записи); ответ `{outputs{sheet{...,width,height}, data}, frame_count, frames[...], sheet{width,height,format}, tag_filter?, layer_id?, revision, warnings}`.
  - `export_json_metadata`: схема `{app, schema_version:"1.0", document, layers, frames, tags, palettes, cels?, settings?, metadata}` + `counts{layers,frames,tags,cels,palettes,palette_entries}`; флаги `include_cels`/`include_palette_entries`/`include_user_data`/`include_settings`/`pretty` (собственный pretty-printer с отступом 2 пробела и финальным `\n`, компактный канонический JSON при `pretty=false`); лимиты `max_file_bytes`/`max_uncompressed_bytes`; ответ `{output, schema_version, revision, counts, warnings}`.
  - `export_ase`: резерв `frame_ids/frame_indices/frames` → `UNSUPPORTED_PARAMETER`; `compression_level` 0..9 (валидируется); `skip_unsupported_layers`; `write_ase`; ответ `{output, frame_count, layer_count, cel_count, written_chunks{layers,cels,tags,palettes}, revision, warnings}`.
- **`ops_document.rs`/`ops_query.rs`/`mutations/palette.rs`:** `OPERATIONS` дополнен `open_document`, `save_document`, `save_document_as`, `export_png/gif/spritesheet/json_metadata/ase/palette`, `import_palette`; `get_capabilities.operations` их отдаёт; `list_roots`/`workspace_state.roots` — `files::roots_json`; `get_document_info.saved.saved_revision` — из `DocumentEntry`; `close_document(save=true)` вызывает `save_document_internal`, возвращает `saved:true`; `op_create_palette` вставляет палитру в `PaletteSet` по позиции кадра (инвариант сортировки).

### 1.9. Тесты, golden и fuzz

- **Core:**
  - `p6_formats.rs` (18): checksum vectors; zlib round-trip размеров/лимит/повреждения; PNG writer-режимы (RGBA/RGB/Gray/GrayA/Indexed+tRNS), subbyte 1/2/4-bit gray/indexed и tRNS, фильтры 1–4 + tEXt, ошибки/лимиты; palette codecs round-trip/alpha/probe/ошибки/лимит; spritesheet layouts/pixels/padding/trim/scale/power_of_two/background/extrude/ignore_empty/валидация/JSON hash+array; GIF round-trip/loop/delay/прозрачность/disposal/палитры/квантование/LZW большие и шумные кадры/ошибки; fuzz случайных/мутированных PNG/GIF.
  - `p6_pixora.rs` (14): round-trip модель+render parity всех режимов, golden-байты RGBA/Indexed, детерминизм, linked cels/один PIXL, EXTN/THMB/PREV/пустой контент, unknown chunks/flags/minor/versions/documentFormat, миграция 0→1, CRC header/footer/TOC/payload/распакованного payload, усечения, zip-бомба/лимиты, structural validation (дубликаты, PIXL format/tile_size/present_count/truncation/pixelHash/PLTE), recovery TOC/footer/PIXL/недоступные META/DOCM.
  - `p6_ase.rs` (11): sample fixture (все поля), sample export round-trip (render parity), round-trip RGBA/Indexed/Grayscale (слои/группы/теги/палитры), linked cels (вперёд/назад/наследование placement/отсутствие ложной связи), запись-ошибки/tilemap, tilemap import/options, old palette/смена палитр по кадрам, color profile/user data, corrupt/unsupported/limits, fuzz demo-мутаций.
- **App:**
  - `p6_files.rs` (9): roots/workspace_state/capabilities, save/open round-trip + saved_state + already_open + FILE_CHANGED_ON_DISK + audit, внешние изменения/close_document save/discard/SAVE_PATH_REQUIRED, path security/ошибки форматов/лимиты/symlink/права, PNG-варианты (RGBA/indexed/grayscale/preserve_indexed), ASE sample import + `.pixora` recovery + garbage, лимиты/bind_context, import/export палитр (new/replace_active/свободный кадр/ошибки/probe/файлы/артефакты/ACT/HEX), indexed palette remap/alpha warnings.
  - `p6_export.rs` (11): PNG artifact/file/pixels/frame/region/scale/background/rgb/grayscale/ошибки/права/indexed-документ/fallback; GIF базовый/loop/tag repeat/ping_pong/frame-ids/scale/background/per_frame/quantization/ошибки/лимит; Sprite Sheet artifact-bundle+JSON+pixels/раскладки/padding/trim/scale/POT/extrude/background/пути/атомарная пара/tag/frames/layer/ошибки/лимит; JSON metadata схема/флаги/файлы/индексные палитры/лимит; ASE artifact/file/roundtrip via open_document/индексы/grayscale; scope/snapshot isolation (staged не попадает, после commit попадает)/audit.
- **Golden `.pixora`:** `crates/pixora-core/tests/goldens/p6_fixture_rgba.pixora` (20 936 байт), `p6_fixture_indexed.pixora` (8 727 байт). Обновление: `PIXORA_UPDATE_GOLDENS=1 cargo test -p pixora-core --test p6_pixora pixora_golden_bytes_for_fixed_documents`.
- **Fuzz:** детерминированный `SplitMix64` в `p6_formats.rs`, `p6_pixora.rs` (через `p6_ase.rs`/random mutations) и `p6_ase.rs`; без паник, только `CoreResult`-ошибки; coverage-guided fuzz не добавлялся.
- **Бенчмарки:** `p6_benchmarks.rs` (ignored, 15 замеров) — B1/B2/B3/B13; см. §6.1.

---

## 2. Закрытие задач P6-01…P6-10

| Задача | Содержание | Результат |
|---|---|---|
| **P6-01** | Компрессия/CRC | `pixora-core/src/formats/compression.rs`: CRC32C/CRC32-IEEE/Adler32, stored-zlib writer, полный inflate с лимитом; тесты в `p6_formats.rs` + реальные потоки в `p6_ase.rs` |
| **P6-02** | `.pixora` контейнер | `pixora-core/src/formats/pixora.rs` (writer/reader/recovery/MigrationRegistry, META/DOCM/PLTE/PIXL/THMB/PREV/EXTN); golden + `p6_pixora.rs` (14) |
| **P6-03** | PNG | `pixora-core/src/formats/png.rs` (reader types 0/2/3/4/6, 1/2/4/8-bit, tRNS, фильтры, tEXt; writer RGBA/RGB/Indexed/Gray); `png_to_model` в `ops_files.rs`; тесты в `p6_formats.rs`, `p6_files.rs`, `p6_export.rs` |
| **P6-04** | Палитровые кодеки | `pixora-core/src/formats/palette_codecs.rs` (GPL/ACT/JASC-PAL/RIFF PAL/COL/HEX + probe); `import_palette`/`export_palette`; тесты в `p6_formats.rs`, `p6_files.rs` |
| **P6-05** | Sprite Sheet + JSON | `pixora-core/src/formats/spritesheet.rs` (5 раскладок, packed shelf, padding/trim/extrude/scale/POT/background, JSON hash/array); `export_spritesheet`; тесты в `p6_formats.rs`, `p6_export.rs` |
| **P6-06** | GIF export | `pixora-core/src/formats/gif.rs` (GIF89a, палитры/median cut, LZW, loop/delay/disposal, `parse_gif`); `export_gif`; тесты в `p6_formats.rs`, `p6_export.rs` |
| **P6-07** | ASE import/export | `pixora-core/src/formats/ase.rs` (reader 32/16/8 bpp, слои/группы, linked/raw/zlib/tilemap cels, палитры 0x2019/старые, теги, user data, color profile, rawChunks; writer с linked-детекцией и проверками); тесты `p6_ase.rs` (11), `p6_files.rs`, `p6_export.rs` |
| **P6-08** | FileService/WorkspaceRoot и API | `pixora-app/src/{files,ops_files,ops_export}.rs`, `app.rs`, `ops_document.rs`, `ops_query.rs`, `mutations/palette.rs`; все операции `open/save/export/import_palette/export_palette/list_roots` + scopes/аудит/события/артефакты; тесты `p6_files.rs` (9), `p6_export.rs` (11) |
| **P6-09** | Тесты, golden, fuzz | 43 core + 20 app тестов, 2 golden `.pixora`, fuzz-smoke во всех парсерах; MCP-срез P4 и P3/P5 golden не сломаны |
| **P6-10** | Бенчмарки B1/B2/B3/B13, проверки, отчёт, IADR, README | `p6_benchmarks.rs` (15 ignored-замеров, §6.1); `.\scripts\check.ps1` — **All checks passed**; `P6_PLAN.md`, этот отчёт, `IADR-0007`, обновлены индексы и корневой `README.md` |

---

## 3. Карта созданных/изменённых файлов P6

```
crates/pixora-core/src/formats/mod.rs                    # NEW: pub mod ase/compression/gif/palette_codecs/pixora/png/spritesheet
crates/pixora-core/src/formats/compression.rs            # NEW: CRC32C/CRC32-IEEE/Adler32, stored-zlib writer, full inflate + limit
crates/pixora-core/src/formats/png.rs                    # NEW: PNG reader (0/2/3/4/6, 1/2/4/8-bit, tRNS, filters, tEXt) + 4 encoder
crates/pixora-core/src/formats/pixora.rs                 # NEW: .pixora writer/reader/recovery/MigrationRegistry
crates/pixora-core/src/formats/palette_codecs.rs         # NEW: GPL/ACT/JASC-PAL/RIFF PAL/COL/HEX + probe
crates/pixora-core/src/formats/spritesheet.rs            # NEW: layouts/packed shelf/trim/extrude/scale/POT, JSON hash/array
crates/pixora-core/src/formats/gif.rs                    # NEW: GIF89a encoder, palettes/median cut/LZW, parse_gif/DecodedGif
crates/pixora-core/src/formats/ase.rs                    # NEW: ASE reader/writer (layers/groups/cels/palettes/tags/user data/profile/rawChunks)
crates/pixora-core/src/lib.rs                            # + pub mod formats
crates/pixora-core/tests/p6_formats.rs                   # NEW: 18 тестов compression/PNG/palette/spritesheet/GIF/fuzz
crates/pixora-core/tests/p6_pixora.rs                    # NEW: 14 тестов .pixora round-trip/golden/corruption/recovery/migrations
crates/pixora-core/tests/p6_ase.rs                       # NEW: 11 тестов ASE sample/roundtrip/linked/options/palettes/profile/fuzz
crates/pixora-core/tests/goldens/p6_fixture_rgba.pixora  # NEW golden (20 936 байт)
crates/pixora-core/tests/goldens/p6_fixture_indexed.pixora # NEW golden (8 727 байт)

crates/pixora-app/src/files.rs                           # NEW: WorkspaceRoot, path-jail, atomic write, disk hash, roots_json
crates/pixora-app/src/ops_files.rs                       # NEW: open_document/save_document(_as)/import_palette/export_palette/list_roots
crates/pixora-app/src/ops_export.rs                      # NEW: export_png/gif/spritesheet/json_metadata/ase
crates/pixora-app/src/app.rs                             # DocumentEntry fields, workspace_roots + setters, dispatch, execute_inner pub(crate)
crates/pixora-app/src/lib.rs                             # mod files/ops_files/ops_export
crates/pixora-app/src/ops_document.rs                    # OPERATIONS P6, create_document fields, close(save), list_roots/workspace roots
crates/pixora-app/src/ops_query.rs                       # saved_revision из DocumentEntry
crates/pixora-app/src/mutations/palette.rs               # вставка палитры по позиции кадра; name в palette entry ColorValue
crates/pixora-app/tests/p6_files.rs                      # NEW: 9 тестов roots/save/open/path security/PNG/ASE/palettes/audit
crates/pixora-app/tests/p6_export.rs                     # NEW: 11 тестов export_* / scopes / snapshot isolation / audit
crates/pixora-app/tests/p6_benchmarks.rs                 # NEW: ignored B1/B2/B3/B13 (15 замеров)

Documentation/Implementation/P6_PLAN.md                  # этот план (статус: завершён)
Documentation/Implementation/P6_CORE_REPORT.md           # этот отчёт
Documentation/Implementation/adr/IADR-0007-p6-file-format-engine-decisions.md
Documentation/Implementation/README.md                   # статус этапов, IADR-0007
README.md                                                # статус, структура, P6, команды, P7
```

---

## 4. Реализованные контракты (кратко)

### 4.1. Новые операции Application API

| Операция | Вход (основное) | Ответ (`data`) |
|---|---|---|
| `open_document` | `path` (относительный к root), `root_id?`, `format?`=`auto` (`pixora\|png\|ase\|aseprite`), `options?` (`allow_partial?`, `recover_partial?`, `preserve_indexed?`, `keep_groups?`, `import_tilemaps?`), `bind_context?`=true | `document_id, revision:1, format, title, canvas, color_mode, warnings[], already_open, source_path, no_change, context_id?` |
| `save_document` / `save_document_as` | `document_id`, `path?` (обязателен для `_as`), `root_id?`, `overwrite?`=false, `options?{compression_level? 0..9, include_thumbnails?=true, include_preview?=true, include_extn?=true}` | `document_id, path, revision, saved_revision, bytes_written, format:"pixora", warnings[]` |
| `list_roots` | — | `roots[{root_id, display_name, writable, formats_read[], formats_write[]}]` (без абсолютных путей) |
| `import_palette` | `document_id`, `path`, `format?`=auto (`gpl\|act\|pal\|col\|hex`), `mode`=`new` (`new\|replace_active`), `palette_id?`, `frame_id?`/`frame_index?`, `name?` | `palette_id, frame_id, entry_count, revision, undo_entry_id, warnings[]` |
| `export_palette` | `document_id`, `palette_id?`, `format` (`gpl\|act\|pal\|col\|hex`), `path?`, `overwrite?`=false | `output{kind,path?,artifact_id?,resource_uri?,bytes,media_type}, format, entry_count, warnings[]` |
| `export_png` | `document_id`, `path?`, `frame_id?`/`frame_index?`, `region?`, `background?`=transparent, `color_mode?`=auto (`auto\|rgba\|rgb\|indexed\|grayscale`), `scale?`=1..16, `compression_level?` 0..9, `overwrite?`=false, `context_id?` | `output{...media_type:"image/png"}, width, height, effective_scale, frame_id, frame_index, color_mode_used, revision, warnings[], region?` |
| `export_gif` | `document_id`, `path?`, `tag_id?` \| `frame_ids?` \| `frame_indices?`, `use_tag_repeat?`=false, `loop?`=0..65535, `scale?`, `background?`=transparent, `palette?`=auto (`auto\|global\|per_frame`), `max_colors?`=256 (2..256), `dither?`=none, `overwrite?`=false | `output{...media_type:"image/gif"}, frame_count, width, height, loop, total_duration_ms, effective_scale, frames_used[{frame_id,frame_index,duration_ms,delay_cs}], color_handling{global_palette,per_frame_palettes,colors_reduced}, revision, warnings[], tag_id?` |
| `export_spritesheet` | `document_id`, `path?`, `sheet_path?`, `data_path?`, `overwrite?`, `type?`, `columns?`/`rows?`, `border_padding?`/`shape_padding?`/`inner_padding?`, `trim?`, `extrude?`, `ignore_empty?`, `scale?`, `power_of_two?`, `frames?{frame_ids?|frame_indices?}`, `tag_id?`, `use_tag_repeat?`, `layer_id?`, `data_format?` (`hash\|array`), `image_filename?`, `background?`, `compression_level?` | `outputs{sheet{...,width,height,media_type:"image/png"}, data{...,media_type:"application/json"}}, frame_count, frames[{frame_id,frame_index,name,frame{x,y,w,h},duration_ms,trimmed,sprite_source_size,source_size}], sheet{width,height,format:"RGBA8888"}, tag_filter?, layer_id?, revision, warnings[]` |
| `export_json_metadata` | `document_id`, `path?`, `include_cels?`=true, `include_palette_entries?`=true, `include_user_data?`=false, `include_settings?`=true, `pretty?`=true, `overwrite?`=false | `output{...media_type:"application/json"}, schema_version:"1.0", revision, counts{layers,frames,tags,cels,palettes,palette_entries}, warnings[]` |
| `export_ase` | `document_id`, `path?`, `overwrite?`=false, `compression_level?`=6 (0..9), `skip_unsupported_layers?`=false (селекторы кадров → `UNSUPPORTED_PARAMETER`) | `output{...media_type:"application/x-aseprite"}, frame_count, layer_count, cel_count, written_chunks{layers,cels,tags,palettes}, revision, warnings[]` |

Все экспорты читают committed snapshot, не меняют документ/историю; без `path` создают artifact (`pixora://artifacts/art_...`), с `path` — атомарно пишут в workspace root (`FILE_EXISTS` без `overwrite=true`, `PATH_NOT_ALLOWED` вне root). `open_document` требует `documents:create`+`documents:read`; `save_document*`/`import_palette` — `documents:write`; экспорт/`export_palette` — `export`. `save_document_internal` помечает `engine.mark_saved()` и `saved_revision`; `get_document_info` отдаёт `saved.saved_revision`. `list_roots`/`get_workspace_state.roots` — из `files::roots_json`.

### 4.2. Форматы и файлы

- `.pixora`: канонический DOCM (`ModelIr` JSON) + `PLTE`-палитры + `META` + тайловые `PIXL` + `THMB/PREV` + `EXTN`; CRC32C хранимого/распакованного payload и TOC/header/footer; recovery; миграция 0→1; writer детерминирован (stored-zlib).
- PNG: reader types 0/2/3/4/6, depth 8 + 1/2/4, tRNS, фильтры, tEXt; writer RGBA/RGB/Indexed/Gray/GrayA; 16-bit/Adam7 → `FORMAT_UNSUPPORTED`.
- Palette codecs: GPL/ACT/JASC-PAL/RIFF PAL/COL/HEX; probe; loss-warnings; лимит 256.
- Sprite Sheet: 5 раскладок, packed shelf, padding/trim/extrude/scale/POT/background, JSON hash/array, атомарная пара файлов или artifact-bundle.
- GIF: GIF89a, loop 0..65535 (всегда NETSCAPE), палитры auto/global/per_frame + median cut, LZW, delay clamp/round, disposal 2/1, прозрачность alpha<128; `parse_gif` для верификации.
- ASE: import/export RGBA/Indexed/Grayscale, группы, linked/raw/zlib cels, палитры по кадрам (0x2019/старые), теги, color profile, rawChunks, user data (чтение); writer с linked-детекцией и проверками int16/tilemap.

---

## 5. Отклонения, решения и ограничения P6

Полный перечень решений — в [`IADR-0007`](adr/IADR-0007-p6-file-format-engine-decisions.md); кратко:

1. **Stored DEFLATE writer.** `zlib_compress` пишет детерминированные stored-блоки (валидный RFC 1950, но без сжатия): `.pixora`/PNG/ASE крупнее; reader читает любые сжатые потоки (stored/fixed/dynamic). `compression_level` API валидируется (0..9), но не влияет на размер. Реальная компрессия/параллельный writer — кандидат на P9.
2. **DOCM = `ModelIr` JSON + `PLTE`.** Палитровые `entries` вынесены в `PLTE` (`chunkIndex/entryCount/entryNames` в DOCM), что сохраняет канонический JSON и строгий парсер P1; это отклонение от иллюстративного списка полей `DOCM` в `11` §4.3.
3. **EXTN — единственное место `metadata.extensions`.** Writer удаляет `extensions` из DOCM; `include_extn=false` опускает расширения; reader вливает EXTN обратно. Recovery не восстанавливает частично повреждённые META/DOCM/PLTE.
4. **PNG v1.0:** 16-bit и Adam7 → `FORMAT_UNSUPPORTED`; writer filter 0; `sRGB/gAMA/iCCP/pHYs` не сохраняются (только `tEXt`); неизвестные критические чанки → `FORMAT_UNSUPPORTED`.
5. **GIF только экспорт** (импорт → `FORMAT_UNSUPPORTED`); diff-кадры, dither (bayer) не реализованы; `loop=65535` пишется явно (не sentinel); прозрачность бинарная (alpha < 128); disposal 2 при прозрачном индексе, иначе 1; `dither != "none"` → `UNSUPPORTED_PARAMETER`.
6. **ASE:** tilemap-слои не рендерятся (cel’ы типа 3 пропускаются с `TILEMAP_UNRESOLVED`; экспорт tilemap-слоёв без `skip_unsupported_layers` → `UNSUPPORTED_LAYER`); `clipping` Pixora в ASE не переносится; `layer.user_data`, типизированные `userData`-записи, slices/tilesets/external не реэкспортируются (только сохранённые из ASE `rawChunks` и ICC; userData читается в `extensions.ase.userData`); `metadata.custom` → `METADATA_NOT_EXPORTED`; `Palette.name/source` в ASE не хранятся (имена записей `0x2019` хранятся); `seed`-генерируемые ID контента — `cnt_XXXXXX`.
7. **P1-параметры экспорта** (`split_layers`, `split_tags`, `merge_duplicates`, `trim_by_grid`, выбор кадров в `export_ase`, `dither != none`, `frame_ids/frame_indices` в `export_ase`) → `UNSUPPORTED_PARAMETER`. `export_png auto` всегда RGBA8 (без автоматического RGB/Indexed); явный `indexed` при неточном композите → `UNSUPPORTED_COLOR_MODE` (без fallback).
8. **Синхронные операции/нет фоновых задач и персистентности.** `CANCELLED`, `meta.task_id`, прогресс для больших импортов/экспортов не реализованы (синхронное выполнение в текущем потоке); автосохранение/recovery journal на диске, дисковый Artifact Store и персистентность документов/истории между перезапусками отсутствуют (артефакты и документы in-memory). Recovery `.pixora` доступен через `open_document(options.allow_partial=true)` (скан чанков); `NEEDS_CONFIRMATION` в текущей реализации не генерируется.
9. **Лимиты вывода PNG/экспорта:** `check_output_pixels_limit` требует `width*height*4 <= max_uncompressed_bytes`; `check_output_bytes_limit` — `bytes <= max_file_bytes`; GIF-кадры ограничены `max_gif_frames`; Sprite Sheet — `max_sprite_sheet_pixels`; JSON metadata — `max_file_bytes`/`max_uncompressed_bytes`; большие тесты/бенчмарки при необходимости поднимают лимиты в `Policy` (см. `benchmark_policy`).
10. **MCP-срез P4 не расширялся:** 22 инструмента без файловых операций; операции P6 доступны через `PixoraApp`/`get_capabilities`; полный каталог и файловые MCP-инструменты — P7.
11. **Fuzz:** детерминированный smoke (случайные/мутированные/усечённые байты) в обычных тестах; coverage-guided fuzz-инфраструктура (cargo-fuzz и т.п.) не добавлялась из-за zero-dependency/offline-ограничений.
12. **Симлинк-проверка:** тест пытается создать symlink; если ОС (Windows без привилегий) запрещает — проверка пропускается, path-jail покрыт traversal/absolute/drive/`.`/trailing-dot-space кейсами.

---

## 6. Результаты проверок

Полный локальный прогон `.\scripts\check.ps1` (Windows PowerShell, stable Rust 1.99.1, `cargo 1.99.1`, `clippy 0.1.99`) — **All checks passed**:

| Проверка | Результат |
|---|---|
| `cargo fmt --all -- --check` | зелёная |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | зелёная (0 предупреждений) |
| `cargo test --workspace --all-targets --locked` | **375 passed, 0 failed, 7 ignored** |
| `cargo doc --workspace --no-deps --locked` | зелёная |
| `pixora-archtests` | **9/9** (слои/циклы/зависимости core, `pixora-app`, `pixora-mcp` + чистота исходников) |

Детализация тестов:

- **`pixora-core`:** unit **138**; `p1_model_ir` **8** (+1 ignored); `p1_model_validation` **11**; `p2_history` **16**; `p2_render` **11**; `p5_animation` **6**; `p5_render_cache` **3**; `p6_formats` **18**; `p6_pixora` **14**; `p6_ase` **11** → **236 passed + 1 ignored**;
- **`pixora-app`:** unit **3**; `p3_api` **6**; `p3_tools` **7**; `p3_tool_goldens` **5**; `p5_render_api` **2**; `p5_tools` **6**; `p5_animation_api` **5**; `p5_goldens` **3**; `p6_files` **9**; `p6_export` **11**; `p3_benchmarks`/`p5_benchmarks`/`p6_benchmarks` — 0 → **57 passed + 3 ignored**;
- **`pixora-mcp`:** unit **6**; `p4_protocol` **3**; `p4_security` **4**; `p4_tasks` **3**; `p4_resources` **3**; `p4_stdio` **2**; `p4_parity` **1**; `p4_benchmarks` (ignored) → **22 passed + 1 ignored** (срез P4 не расширялся и не сломан);
- **`pixora-observability`:** unit **11**;
- **`pixora-testkit`:** unit **38**; `golden_fixture` **1**; `p2_render_goldens` **1**; `p1_benchmarks`/`p2_benchmarks` (ignored) → **40 passed + 2 ignored**;
- **`pixora-archtests`:** `dependency_rules` **9**.

Итого P6 добавил 63 проходящих теста (core 43: `p6_formats` 18, `p6_pixora` 14, `p6_ase` 11; app 20: `p6_files` 9, `p6_export` 11) и 1 ignored-бенчмарк (`p6_benchmarks`).

### 6.1. Smoke-бенчмарки B1/B2/B3/B13 (только ручной запуск)

Команда:

```bash
cargo test -p pixora-app --test p6_benchmarks -- --ignored --nocapture
```

Конфигурация: `Policy` с поднятыми лимитами (`max_canvas_side=1024`, `max_frames=256`, `max_file_bytes=64 MiB`, `max_uncompressed_bytes=256 MiB`, `max_sprite_sheet_pixels=64M`, `max_gif_frames=256`, `artifacts.max_total_bytes=256 MiB`); D2-like документ — 128×128, 3 слоя, 8 кадров; `anim` — 64×64 (8 и 24 кадра); sample ASE — 64×64, 4 кадра, 3 слоя. Debug test profile, значения зависят от окружения; пороги в CI не проверяются. Репрезентативный прогон (25×):

| ID / замер | iters | min, ns | median, ns | p95, ns | mean, ns |
|---|---:|---:|---:|---:|---:|
| B1 `p6_b1_open_pixora_d2_128` | 12 | 54 714 900 | **56 169 700** (~56.2 ms) | 59 015 000 | 56 291 833 |
| B2 `p6_b2_save_pixora_d2_128_full` | 12 | 71 995 700 | **76 566 900** (~76.6 ms) | 77 415 600 | 75 781 875 |
| B2 `p6_b2_save_pixora_d2_128_no_thumbs` | 12 | 29 224 800 | **29 598 200** (~29.6 ms) | 31 702 600 | 29 878 583 |
| B3 `p6_b3_import_png_128` | 12 | 7 162 300 | **7 426 100** (~7.4 ms) | 7 891 600 | 7 456 158 |
| B3 `p6_b3_import_ase_sample_64x4` | 12 | 3 652 200 | **3 815 800** (~3.8 ms) | 4 362 600 | 3 869 566 |
| B13 `p6_b13_export_png_128_rgba` | 10 | 16 471 200 | **20 394 800** (~20.4 ms) | 24 431 600 | 20 344 890 |
| B13 `p6_b13_export_png_128_rgb` | 10 | 15 883 500 | **16 523 700** (~16.5 ms) | 17 605 500 | 16 558 850 |
| B13 `p6_b13_export_png_128_gray` | 10 | 15 238 700 | **17 435 800** (~17.4 ms) | 17 758 400 | 16 852 550 |
| B13 `p6_b13_export_gif_64_8f` | 10 | 17 639 100 | **22 642 500** (~22.6 ms) | 27 969 200 | 22 474 390 |
| B13 `p6_b13_export_gif_64_24f` | 8 | 46 127 800 | **52 015 700** (~52.0 ms) | 55 486 700 | 50 879 900 |
| B13 `p6_b13_export_spritesheet_d2_horizontal` | 10 | 82 107 500 | **90 258 900** (~90.3 ms) | 101 226 000 | 90 165 050 |
| B13 `p6_b13_export_spritesheet_d2_packed_trim_extrude` | 8 | 189 852 900 | **199 243 500** (~199.2 ms) | 208 693 700 | 199 690 250 |
| B13 `p6_b13_export_json_metadata_d2` | 12 | 3 162 400 | **4 055 300** (~4.1 ms) | 8 708 100 | 4 362 550 |
| B13 `p6_b13_export_ase_d2_128` | 10 | 3 529 800 | **3 991 600** (~4.0 ms) | 4 273 200 | 3 981 190 |
| B13 `p6_b13_export_ase_anim_64x24f` | 8 | 2 822 400 | **3 200 300** (~3.2 ms) | 3 639 800 | 3 155 512 |

Размеры артефактов (B2/B3): `.pixora` D2 128×128 full = **284 087 байт**, без thumbnails/preview = **152 413 байт**; PNG кадра 128×128 = **65 737 байт**; sample ASE = **2 136 байт**.

Наблюдения:

- **B2/B13/PICT:** доминируют stored-DEFLATE (копирование без сжатия) и рендер/склейка пикселей: PNG 128×128 ~16–20 мс, лист 8 кадров 128×128 ~90 мс, packed+trim+extrude+scale2 ~199 мс; `no_thumbs` сохраняет `.pixora` почти вдвое быстрее и в ~1.9 раза меньше (нет PNG preview/thumbnail). Это главный кандидат на оптимизацию (реальный deflate, параллельная компрессия, потоковый writer).
- **B1** открытие `.pixora` (~56 мс на 284 КБ debug) включает inflate (stored), JSON-парсинг DOCM/META, декодирование `PIXL` в тайлы и валидацию модели; recovery/CRC-проверки не пропускаются.
- **B3** импорт PNG (~7.4 мс) и sample ASE (~3.8 мс) заметно дешевле экспорта; sample ASE содержит динамические/фиксированные zlib-потоки, inflate работает корректно.
- **B13 GIF** масштабируется примерно линейно по кадрам (8 кадров ~22.6 мс, 24 ~52 мс на 64×64 debug) — median cut не включается (мало цветов); квантование тяжёлых кадров — отдельный кандидат для P9.
- **B13 JSON metadata** (~4 мс) и **ASE export** (~3–4 мс) дёшевы.

### 6.2. Golden-файлы P6

| Файл | Размер | Что фиксирует |
|---|---:|---|
| `crates/pixora-core/tests/goldens/p6_fixture_rgba.pixora` | 20 936 байт | детерминированные байты `.pixora` для `support::fixture(ColorMode::Rgba)` с `PREV`/`THMB` |
| `crates/pixora-core/tests/goldens/p6_fixture_indexed.pixora` | 8 727 байт | то же для `ColorMode::Indexed` (PLTE/tRNS, палитра с именами) |

P3/P5 golden PNG не менялись и остались зелёными.

---

## 7. Следующий шаг

- **P7 — Full MCP:** расширение каталога до 59 инструментов, файловые операции (`open_document`/`save_document`/`export_*` и др.) через MCP, подтверждения для overwrite/удаления, tasks/progress для больших импортов/экспортов, attached/HTTP-транспорты и др.
- **Кандидаты на оптимизацию (P9/по результатам B1/B2/B3/B13):** реальный DEFLATE-кодер (fixed/dynamic), параллельная/потоковая сборка `.pixora`/PNG/листа, оптимизация packed-раскладки и тримминга, кэширование рендера кадров при экспорте, PNG 16-bit/Adam7, GIF dither/diff-кадры, ASE userData/slices export.
- **Ограничения, зафиксированные для пользователей:** stored-DEFLATE (файлы больше), синхронные экспорт/импорт без `CANCELLED`/Task, in-memory артефакты/документы, GIF только экспорт, PNG без 16-bit/Adam7, recovery `.pixora` только через `allow_partial=true`, ASE tilemap не рендерится/не экспортируется без skip.

---

## 8. Ссылки

- План: [`P6_PLAN.md`](P6_PLAN.md)
- Решения: [`adr/IADR-0007-p6-file-format-engine-decisions.md`](adr/IADR-0007-p6-file-format-engine-decisions.md)
- Предыдущий этап: [`P5_CORE_REPORT.md`](P5_CORE_REPORT.md), [`IADR-0006`](adr/IADR-0006-p5-tool-engine-animation-rendering-cache.md)
- Индекс реализации: [`README.md`](README.md)
- Корневой обзор: [`../../README.md`](../../README.md)
