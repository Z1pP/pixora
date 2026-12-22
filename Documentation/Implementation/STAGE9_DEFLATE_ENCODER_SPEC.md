# Stage 9 — Реальный DEFLATE-энкодер для `.pixora` и PNG: техническая спецификация

> **Статус:** реализовано (ветка `feature/stage9-deflate`).
> **База:** Stage 8 (`main`, `a4f3f16`). **Связанные:** `11_FILE_FORMAT_ENGINE.md`, `STAGE9_DEFLATE_ENCODER_REPORT.md`, `P6_CORE_REPORT.md` (исторические ограничения writer’а), `IADR-0007` (исходное решение о stored-блоках).

## 1. Цель и границы

Заменить stored-only zlib writer на полноценный детерминированный RFC 1950/1951 DEFLATE-энкодер (LZ77 + fixed/dynamic Huffman), чтобы `.pixora`, PNG-экспорт/превью и ASE-экспорт писали реально сжатые данные:

- `pixora-core::formats::compression::zlib_compress` реализует LZ77 (окно 32 KiB, hash chains) и Huffman-кодирование (fixed и dynamic), выбирая **наименьший** из вариантов stored / fixed / dynamic;
- zlib-заголовок остаётся `0x78 0x01`, трейлер — Adler-32 big-endian; результат побайтно детерминирован;
- декодер (`zlib_decompress`/`inflate_deflate`) не меняется: он уже читает stored/fixed/dynamic; старые файлы со stored-блоками остаются совместимыми;
- формат контейнера `.pixora` v1.0 не меняется (кодек `zlib` (1) уже был объявлен в chunk flags; меняется только содержимое zlib-потоков);
- preview-энкодер `pixora-app::support::encode_png_rgba` использует общий `zlib_compress` вместо локального `zlib_stored`;
- golden-декодер `pixora-testkit` (`RgbaImage::decode_png`) читает сжатые PNG через `pixora-core::formats::compression::zlib_decompress`; golden-writer остаётся stored для стабильности checked-in golden-байт.

**Нецели:** параллельная/потоковая компрессия, `compression_level` как реальный параметр (остаётся зарезервированным; используется единая детерминированная политика), PNG-фильтры (кроме filter 0) / 16-bit / Adam7, GIF/ASE изменения, новые внешние зависимости или `unsafe`. Stage 9 supersedes решение IADR-0007 о stored-only writer’е; контейнер и API совместимы.

## 2. Алгоритм encoder’а

### 2.1. LZ77

- Окно `WINDOW_SIZE = 32_768`, минимальное совпадение `3`, максимальное `258`.
- 15-битный хэш по 3 байтам (`HASH_SIZE = 32_768`), цепочки через `head`/`prev` (ring по окну), лимит прохода по цепочке `MAX_CHAIN = 64`.
- Жадный выбор: при равной длине сохраняется более близкий кандидат (первый в цепочке); при длине 258 поиск останавливается.
- После literal/совпадения вставляются позиции в hash chains (для совпадения — все позиции внутри него), что сохраняет находки для последующих совпадений.
- Токены: `Literal(u8)` / `Match { length, distance }`; distance ≤ 32 768, length 3..=258.

### 2.2. Huffman и ограничение длины

- `build_huffman_lengths(freqs, max_bits)`: бинарное дерево по частотам (min-heap, детерминированный tie-break по символу/порядку), затем ограничение длины (алгоритм zlib overflow adjustment: `bl_count` + повтор `bl_count[bits]-=1; bl_count[bits+1]+=2; bl_count[max]-=1`), проверка полноты Kraft; при невозможности/несогласованности — детерминированный fallback `balanced_lengths` (полное дерево с длинами `bits`/`bits-1`, короткие коды — более частым символам).
- Длины: litlen ≤ 15 бит (286 символов + EOB 256), distance ≤ 15 (≤ 30 символов; при отсутствии совпадений задаётся один код длины 1), code-length алфавит ≤ 7 (19 символов).
- Канонические коды: стандартное распределение по `bl_count`/`next_code`; при записи код бит-реверсится, т.к. DEFLATE упаковывает биты данных LSB-first, а Huffman-код — начиная со старшего бита.
- Fixed-таблица: litlen 288 кодов (`0..143`=8, `144..255`=9, `256..279`=7, `280..287`=8), distance 32 кода по 5 бит (включая неиспользуемые 30/31 для корректной канонической раскладки).
- EOB (256) добавляется всегда.

### 2.3. Dynamic block header

- `BFINAL=1`, `BTYPE=10`.
- `HLIT` = 257..286 (по последнему ненулевому litlen-коду, минимум 257), `HDIST` = 1..30, `HCLEN` = 4..19.
- Длины litlen+distance кодируются RLE-символами code-length алфавита: `16` (повтор предыдущей длины 3..6), `17` (нули 3..10), `18` (нули 11..138), литералы `0..15`; порядок передачи длин code-length алфавита — `[16,17,18,0,8,7,9,6,10,5,11,4,12,3,13,2,14,1,15]`.
- Длины/экстры длины и дистанции — стандартные таблицы RFC 1951 (длина 258 кодируется символом 285 с 0 extra; дистанции 1..32768 — символами 0..29).

### 2.4. Выбор блока и zlib

- `compress_deflate(raw)` формирует три кандидата: stored (`encode_stored_body`, блоки ≤65 535), fixed, dynamic; выбирается минимальный по числу байт (при равенстве остаётся более ранний: stored → fixed → dynamic).
- `zlib_compress` = `[0x78, 0x01]` + тело + `adler32(raw)` BE. Пустой ввод кодируется fixed-блоком (EOB; 8 байт всего zlib-потока) вместо 5-байтного stored-тела, т.к. это меньше.
- Random/incompressible данные автоматически остаются stored; таблицы/JSON/пиксели сжимаются dynamic; короткие потоки — fixed/dynamic.

## 3. Интеграция

- **`pixora-core::formats::png`:** `encode_png_raw` использует общий `zlib_compress` → IDAT сжат (все цветовые режимы writer’а: RGBA/RGB/Indexed/Gray/GrayAlpha). Декодер не менялся.
- **`pixora-core::formats::pixora`:** `prepare_chunk` с `zlib=true` использует новый `zlib_compress` для `META`, `DOCM`, `PIXL`, `EXTN`; `PLTE`, `PREV`, `THMB` остаются raw (PNG внутри уже сжат). Формат v1.0/заголовки/CRC/TOC/footer не меняются; старые файлы читаются существующим inflate.
- **`pixora-core::formats::ase`:** compressed cel’ы используют новый writer (чтение — существующий inflate).
- **`pixora-app::support::encode_png_rgba`:** удалён локальный `zlib_stored`; используется `pixora_core::formats::compression::zlib_compress`. Preview PNG стал компактнее; при `Policy::for_tests().preview.max_bytes = 256 KiB` preview 256×256 теперь помещается в лимит без даунскейла (обновлён golden `p5_rgba_tools`, см. отчёт).
- **`pixora-testkit::golden`:** декодер PNG использует `zlib_decompress` (принимает stored/fixed/dynamic); writer golden’ов сознательно оставлен stored, чтобы checked-in golden-файлы и golden-fixture контракт оставались стабильными. Внутренние unit-тесты testkit для encoder’а сохраняют прежнюю семантику.
- **Документация модулей:** обновлены заголовки `compression.rs`, `png.rs`, `pixora.rs`, `support.rs`, `golden.rs`.

## 4. Тесты и критерии приёмки

- **`pixora-core/tests/stage9_deflate.rs` (3 теста):**
  1. `deflate_roundtrip_determinism_block_types_and_limits` — 10 паттернов (empty, 1 байт, hello, 100k повторов, 64k нулей, 70k random, ramp, long match, window match 30k×2, all bytes): детерминизм байт, заголовок `[0x78,0x01]`, roundtrip, `LIMIT_EXCEEDED` при `max_output = len-1`; выбор типов блоков 1/2/2/0 для fixed/dynamic/stored; разумные коэффициенты сжатия; проверка окна 32 KiB.
  2. `legacy_stored_and_compressed_streams_remain_readable` — ручной legacy stored-zlib (включая >65 535 и пустой) читается; новый поток для тех же данных короче.
  3. `png_writer_uses_compressed_deflate_and_decodes_identically` — solid 64×64 PNG < 1500 байт и декодируется идентично; градиент тоже roundtrip.
- **Unit-тест `formats::compression::tests::huffman_lengths_respect_limits_and_kraft`:** Fibonacci-частоты (глубокая несбалансированная tree) ограничиваются до 15/7 бит с полным Kraft; fallback на 286 равных символах; single-symbol код длины 1.
- **`pixora-app/tests/p18_compression.rs` (1 тест):** preview PNG/экспорт PNG < raw/4, детерминизм, совпадение preview/export пикселей, artifact=file, saved `.pixora` < raw pixel payload, close→open рендерит идентичный preview.
- **Golden:** `p6_fixture_rgba.pixora`/`p6_fixture_indexed.pixora` перегенерированы (команда `PIXORA_UPDATE_GOLDENS=1 cargo test -p pixora-core --test p6_pixora pixora_golden_bytes_for_fixed_documents`); `p5_rgba_tools.png` обновлён (256×256 без downscale при сжатом PNG); golden-декодер testkit читает сжатые preview PNG.
- **Внешняя проверка (вручную при разработке):** Python `zlib.decompress` успешно распаковал потоки encoder’а для всех 9 тестовых паттернов (типы 0/1/2), включая 70 000 random и 100 000 повторов.
- **Регрессия:** весь workspace `cargo test --workspace --all-targets --locked`; `scripts/check.ps1` (fmt/clippy `-D warnings`/tests/doc); archtests 12/12; без новых зависимостей/`unsafe`.
- **Контракт:** 68 MCP-инструментов, 126 операций, 9 шаблонов, 8 промптов; формат `.pixora` v1.0 и API экспорта не менялись.

## 5. Открытые вопросы

Нет. Принятые решения: единая детерминированная политика сжатия (без пользовательского level), выбор наименьшего из stored/fixed/dynamic, greedy LZ77 с hash chains (без lazy matching) как достаточный баланс; golden-файлы `.pixora` и `p5_rgba_tools.png` обновляются; testkit golden-writer остаётся stored, decoder поддерживает сжатые потоки.
