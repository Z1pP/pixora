# Stage 9 — Реальный DEFLATE-энкодер для `.pixora` и PNG: отчёт о реализации

> **Статус:** реализовано, проверено локально; PR `feature/stage9-deflate`.
> **Спецификация:** [`STAGE9_DEFLATE_ENCODER_SPEC.md`](STAGE9_DEFLATE_ENCODER_SPEC.md).

## 1. Итог

- **Encoder (`pixora-core::formats::compression`):** реализован детерминированный RFC 1950/1951 DEFLATE:
  - LZ77 (окно 32 KiB, hash chains по 3 байтам, max chain 64, совпадения 3..258, жадный выбор с приоритетом ближайшего совпадения);
  - fixed и dynamic Huffman с каноническими кодами и ограничением длин (15/15/7), overflow-adjustment + Kraft-проверка + детерминированный balanced fallback;
  - RLE-кодирование длин dynamic-таблиц (16/17/18), корректные extra-биты длин/дистанций, EOB;
  - автоматический выбор наименьшего из stored / fixed / dynamic (random остаётся stored, короткие потоки — fixed, повторяемые/структурированные — dynamic);
  - zlib header `0x78 0x01` сохранён; Adler-32 BE; декодер не менялся и по-прежнему читает все типы блоков, включая legacy stored.
- **Интеграция:** общий `zlib_compress` используется PNG-writer’ом (`IDAT`), `.pixora` (`META`/`DOCM`/`PIXL`/`EXTN`), ASE compressed cel’ами и preview-энкодером `pixora-app::support` (локальный `zlib_stored` удалён). Формат `.pixora` v1.0 и API не менялись; старые файлы со stored-блоками читаются.
- **Golden-инфраструктура:** golden-декодер `pixora-testkit` теперь делегирует zlib-распаковку в `pixora-core` (понимает сжатые PNG); golden-writer оставлен stored для стабильности checked-in PNG. Обновлены `p6_fixture_rgba.pixora`, `p6_fixture_indexed.pixora` и `p5_rgba_tools.png` (256×256: сжатый preview теперь помещается в byte-budget тестовой политики без downscale).
- **Контракт:** 68 MCP-инструментов, 126 операций, 9 шаблонов, 8 промптов; новых зависимостей/`unsafe` нет.

## 2. Измерения

### 2.1. Размеры файлов

| Артефакт | До (stored) | После (DEFLATE) | Уменьшение |
|---|---:|---:|---:|
| `p6_fixture_rgba.pixora` (8×6, PREV/THMB/EXTN) | 20 936 Б | **2 188 Б** | −89.6% (9.6× меньше) |
| `p6_fixture_indexed.pixora` | 8 727 Б | **2 087 Б** | −76.1% (4.2× меньше) |
| `.pixora` B2 128×128, 3 слоя, 8 кадров, full preview+thumbnails | 284 087 Б | **3 493 Б** | −98.8% (~81× меньше) |
| `.pixora` B2 без preview/thumbnails | 152 413 Б | **2 389 Б** | −98.4% (~64× меньше) |
| Preview/Export PNG 64×64 (solid + прямоугольник), сценарий `p18_compression` | ~16 650 Б (stored > raw) | **151 Б** | >100× меньше |
| Saved `.pixora` 64×64 (тот же сценарий) | > raw pixels (~16 650 Б) | **1 656 Б** | ~10× меньше |

### 2.2. Ручной `p6_benchmarks` (debug-профиль, текущая машина)

`cargo test -p pixora-app --test p6_benchmarks -- --ignored --nocapture` — 15 замеров, порогов в CI нет. Наблюдаемые медианы текущего прогона: B1 open `.pixora` D2 ~29.9 мс, B2 save full ~51.8 мс / no_thumbs ~27.0 мс, B13 export PNG 128 RGBA ~15.4 мс, spritesheet horizontal ~60.9 мс / packed+trim+extrude ~121.3 мс. Абсолютные значения debug-сборки ориентировочны; ключевой эффект этапа — кратное уменьшение размера файлов/артефактов при сохранении детерминизма.

## 3. Файлы

- `crates/pixora-core/src/formats/compression.rs`: LZ77/Huffman/BitWriter/CanonicalCodes/fixed+dynamic encoder, выбор минимального блока, unit-тест ограничения длин.
- `crates/pixora-app/src/support.rs`: preview PNG использует `pixora_core::formats::compression::zlib_compress`; удалён локальный stored-writer.
- `crates/pixora-testkit/src/golden.rs`: `decode_png` использует `zlib_decompress` (сжатые PNG), writer golden’ов оставлен stored; обновлены docs/комментарии.
- `crates/pixora-core/src/formats/png.rs`, `pixora.rs`: обновлены описания writer’а.
- `crates/pixora-core/tests/stage9_deflate.rs` (новый, 3 теста) + unit-тест в `compression.rs`.
- `crates/pixora-app/tests/p18_compression.rs` (новый, 1 тест).
- Golden-файлы: `crates/pixora-core/tests/goldens/p6_fixture_rgba.pixora`, `p6_fixture_indexed.pixora`, `crates/pixora-app/tests/goldens/p5_rgba_tools.png`; `crates/pixora-app/tests/p5_goldens.rs` (ожидание 256×256).
- Документация: `STAGE9_DEFLATE_ENCODER_SPEC.md`, этот отчёт, README, P9 guide, Implementation README.

## 4. Проверки

- `scripts/check.ps1` — **All checks passed** (fmt, clippy `-D warnings`, `cargo test --workspace --all-targets --locked`, `cargo doc`).
- `cargo test`: **534 passed, 0 failed, 10 ignored** (84 сьюта; было 529 passed / 10 ignored / 82 сьюта: +5 passed-тестов, +2 сьюта); archtests **12/12**.
- Внешняя проверка: Python `zlib.decompress` успешно декодировал потоки encoder’а на 9 паттернах (все три типа блоков 0/1/2, включая 70 000 random, 100 000 повторов, 30 000×2 window match, empty/one byte); legacy stored-потоки покрыты тестом.
- Совместимость: старые stored `.pixora`/PNG читаются существующим inflate; golden-декодер testkit читает новые сжатые preview PNG.

## 5. Ограничения

- Один детерминированный режим сжатия: `compression_level` (0..9) по-прежнему валидируется/резервируется, но не меняет алгоритм; нет parallel/streaming compression.
- LZ77 greedy без lazy matching (хорошее сжатие на типичных пикселях/JSON, но не оптимальное по сравнению с полными zlib-реализациями).
- PNG writer по-прежнему использует только filter 0; PNG 16-bit/Adam7, GIF dither/diff-кадры, streamed export остаются будущими направлениями.
- Golden `p5_rgba_tools.png` стал 256×256 (262 488 Б stored-формат testkit) вместо 128×128: сжатый preview теперь проходит byte-budget тестовой политики без даунскейла; это ожидаемое изменение поведения preview при реальном сжатии.
- Golden-писатель testkit остаётся stored для стабильности checked-in golden-байт; сжатые PNG поддерживаются только декодером testkit (через `pixora-core`).
