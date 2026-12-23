# Stage 13 — Форматы: PNG 16-bit/Adam7 reader + GIF dither/diff: отчёт о реализации

> **Статус:** реализовано, проверено локально; PR `feature/stage13-formats`.
> **Спецификация:** [`STAGE13_FORMATS_SPEC.md`](STAGE13_FORMATS_SPEC.md).

## 1. Итог

- **PNG reader (`pixora-core::formats::png`):** поддержаны 16-битные PNG (color types 0/2/4/6; конвертация сэмплов в 8 бит с округлением `(v*255+32767)/65535`, `tRNS` сравнивается по исходной 16-битной глубине) и Adam7 interlace для всех color types/глубин (1/2/4/8/16), включая sub-byte indexed/gray. Unfilter выполняется по проходам с корректным `bpp`; ожидаемый распакованный объём считается суммой по проходам с checked-арифметикой и лимитом `max_uncompressed`; неизвестный interlace → `FORMAT_CORRUPT`. Writer не менялся (8-бит, filter 0, non-interlaced).
- **GIF export (`pixora-core::formats::gif`):** добавлены `GifDitherMode::{None, FloydSteinberg, Bayer}` (`none`/`floyd_steinberg`/`bayer`) и `GifOptions::optimize_frames`:
  - дизеринг применяется при отображении на палитру (Floyd–Steinberg с диффузией ошибки, упорядоченный Bayer 4×4); прозрачные пиксели не дизерятся; исправлено исключение прозрачной записи палитры из кандидатов для непрозрачных пикселей; точная палитра сохраняет пиксели без потерь;
  - `optimize_frames=true` при отсутствии erasure-переходов «непрозрачный → прозрачный» кодирует кадры после первого diff-прямоугольником (disposal 1, неизменённые пиксели — прозрачный индекс, идентичный кадр — 1×1 skip), резервируя прозрачный индекс в палитре; при наличии erasure/одном кадре — полный fallback на прежнее поведение; результат сообщает `optimized_frames`;
  - тестовый парсер `DecodedGifFrame` получил `left/top/width/height`, а `frame_rgba` композитирует кадры с учётом прямоугольников, прозрачности и disposal 1/2/3.
- **API/MCP/UI:** `export_gif` принимает `dither` и `optimize_frames`, возвращает `color_handling.dither` и `color_handling.optimized_frames`; схема MCP-каталога и `14_MCP_TOOLS_SPECIFICATION.md` синхронизированы (docs-as-code), `11_FILE_FORMAT_ENGINE.md` обновлён; в SPA-диалог Export добавлены выбор Dither и флажок Optimize frames.
- **Контракт:** 68 MCP-инструментов, 126 операций, 9 шаблонов, 8 промптов не менялись; новых зависимостей/`unsafe` нет.

## 2. Измерения

| Сценарий | Результат |
|---|---|
| 48×48 opaque 4 кадра (движущийся квадрат, идентичный 3-й кадр, добавленный квадрат в 4-м), global palette, `optimize_frames=false` | 403 байта |
| То же, `optimize_frames=true` | **231 байт** (−42.7%; diff-прямоугольники 16×12, 1×1, 5×5) |
| 16×16 grayscale-градиент → 2 цвета, `dither=none/bayer/floyd_steinberg` | 91 / 92 / 100 байт; паттерны переходов различаются, точная палитра без потерь |

Пиксельная точность round-trip подтверждена для 16-bit PNG (все color types), Adam7 RGBA8/4-bit indexed/16-bit RGBA, GIF dither/diff (global/per-frame, прозрачные сцены, fallback).

## 3. Файлы

- `crates/pixora-core/src/formats/png.rs`: `PngPass`/`png_passes`, `png_sample_to_u8`, переписанный `decode_png` (16-bit, Adam7, tRNS по исходной глубине, unfilter по проходам).
- `crates/pixora-core/src/formats/gif.rs`: `GifDitherMode`, расширенные `GifOptions`/`GifEncodeResult`/`IndexedFrame`, `map_to_palette` с дизерингом, `build_global_palette(..., reserve_transparent)`, `build_diff_frames`, обновлённый `encode_gif`, `DecodedGifFrame` rect-поля и композитированный `frame_rgba`.
- `crates/pixora-app/src/ops_export.rs`: парсинг `dither`/`optimize_frames`, передача в `GifOptions`, поля `color_handling`.
- `crates/pixora-mcp/src/catalog.rs`: enum `dither`, `optimize_frames`, описание output.
- `crates/pixora-desktop/src/app.html`: контролы Dither/Optimize frames в диалоге экспорта GIF.
- `crates/pixora-core/tests/stage13_formats.rs` (новый, 4 теста), `crates/pixora-app/tests/p21_formats.rs` (новый, 2 теста); обновлены `p6_formats.rs`/`p6_export.rs`.
- Документация: `STAGE13_FORMATS_SPEC.md`, этот отчёт, `11_FILE_FORMAT_ENGINE.md`, `14_MCP_TOOLS_SPECIFICATION.md`, `PRODUCT_READINESS_ASSESSMENT.md` (блокер форматов закрыт, оценка обновлена), `README.md`, `Documentation/Implementation/README.md`, `P9_RELEASE_GUIDE.md`, заметки в исторических отчётах P6/P9.

## 4. Проверки

- `scripts/check.ps1` — **All checks passed** (fmt, clippy `-D warnings`, `cargo test --workspace --all-targets --locked`, doc).
- `cargo test`: **548 passed, 0 failed, 10 ignored** (88 сьютов; Stage 12: 542 passed / 10 ignored / 86 сьютов: +6 новых тестов в `stage13_formats` (4) и `p21_formats` (2), +2 сьюта); archtests **12/12**.
- `pixora-core/tests/stage13_formats`: 4 passed; `pixora-app/tests/p21_formats`: 2 passed; `p7_catalog`: 4 passed; `p6_formats`: 18 passed; `p6_export`: 11 passed.

## 5. Ограничения

- PNG writer остаётся 8-битным, non-interlaced, filter 0; 16-битные PNG при импорте конвертируются в 8-бит (потери младших 8 бит, округление), исходная глубина видна в `PngDecoded.bit_depth`.
- 16-битный `tRNS` и полупрозрачность 16-bit alpha конвертируются в 8-бит; цветовой профиль/гамма по-прежнему не применяются.
- GIF: `optimize_frames` по умолчанию выключен; при наличии erasure-переходов («непрозрачный → прозрачный») оптимизация отключается для всей последовательности (fallback на полные кадры); импорт GIF по-прежнему не поддерживается.
- Дизеринг влияет только на отображение в палитру (не на точную палитру); Floyd–Steinberg/Bayer не являются адаптивными к палитре (фиксированная сила/веса).
- UI-поля Dither/Optimize frames проверены статически/через web_command; автоматизированного браузерного E2E по-прежнему нет.
- Остальные ограничения Stages 9–12/P10/P9/P6/P7 сохраняются.
