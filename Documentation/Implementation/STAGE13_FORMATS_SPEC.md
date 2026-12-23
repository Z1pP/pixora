# Stage 13 — Форматы: PNG 16-bit/Adam7 reader + GIF dither/diff: техническая спецификация

> **Статус:** реализовано (ветка `feature/stage13-formats`).
> **База:** Stage 12 (`main`, `4360457`). **Связанные:** `PRODUCT_READINESS_ASSESSMENT.md` (GA-блокер №4 закрыт), `11_FILE_FORMAT_ENGINE.md`, `14_MCP_TOOLS_SPECIFICATION.md`, `STAGE13_FORMATS_REPORT.md`.

## 1. Цель и границы

Закрыть GA-блокер форматов из оценки готовности:

- **PNG reader:** поддержать 16-битные PNG (color types 0/2/4/6) с конвертацией сэмплов в 8 бит и Adam7 interlace (все color types и допустимые bit depth, включая 1/2/4/8/16), сохранив существующие лимиты/CRC/ошибки и writer без изменений (8-бит, filter 0, non-interlaced).
- **GIF export:** поддержать дизеринг (`none`, `floyd_steinberg`, `bayer`) и `optimize_frames` (изменённые прямоугольники/diff-кадры с disposal 1 и автоматическим fallback на полные кадры при стирании «непрозрачный → прозрачный»), а также корректное композитирование sub-rect/disposal в тестовом парсере.
- **API/MCP/UI:** параметры `dither`/`optimize_frames` в `export_gif`, поля `color_handling.dither`/`color_handling.optimized_frames` в ответе, обновление строгой схемы MCP и docs-as-code, контролы в диалоге экспорта SPA.

**Нецели:** 16-битный/Adam7 PNG writer; импорт GIF; PNG-фильтры в writer (остаётся filter 0); параллельная/потоковая компрессия; новые внешние зависимости/`unsafe`; изменение каталога MCP (68 инструментов) и реестра операций (126).

## 2. PNG decoder (`pixora-core::formats::png`)

- **Разрешённые глубины:** type 0 — 1/2/4/8/16; type 3 — 1/2/4/8; types 2/4/6 — 8/16; иные комбинации → `FORMAT_UNSUPPORTED`.
- **Adam7:** 7 проходов (`x0,y0,dx,dy` = `(0,0,8,8)`, `(4,0,8,8)`, `(0,4,4,8)`, `(2,0,4,4)`, `(0,2,2,4)`, `(1,0,2,2)`, `(0,1,1,2)`), пустые проходы пропускаются; каждый проход имеет собственные scanlines/фильтры/`bpp`; interlace 0 — один полный проход; interlace >1 → `FORMAT_CORRUPT`.
- **Ожидаемый распакованный объём:** сумма по проходам `(row_bytes + 1) * pass_height` с checked-арифметикой; превышение `max_uncompressed` → `LIMIT_EXCEEDED` с `details.limit/actual`.
- **Unfilter:** фильтры 0–4 по байтам с `bpp = ceil(channels * bit_depth / 8).max(1)` (для 16-bit RGBA `bpp=8`, для sub-byte — 1), предыдущая строка в пределах прохода.
- **16-бит → 8-бит:** `u8 = (v * 255 + 32767) / 65535` (округление); для типов 0/4 `gray`/`alpha` также конвертируются в 8 бит; `PngDecoded.bit_depth` сохраняет исходное значение 16; `rgba`/`gray` всегда 8-битные.
- **tRNS:** сравнение по исходной глубине: для 16-бит — полные 16-битные сэмплы (gray 2 байта, RGB 6 байт), для 8/меньше — значения 0..255 (tRNS трактуется как 16-битное значение и сравнивается с сэмплом); transparent pixel → alpha 0.
- **Mapping:** проходы раскладываются в row-major полного изображения (`x = x0 + px*dx`, `y = y0 + py*dy`), заполняя `rgba`, `gray` (type 0/4), `indexed` (type 3 с проверкой диапазона PLTE). CRC/PLTE/tEXt/лимиты/неизвестные критические чанки — как раньше.

## 3. GIF encoder (`pixora-core::formats::gif`)

### 3.1. Dithering

- `GifDitherMode::{None, FloydSteinberg, Bayer}` (`parse`: `none|floyd_steinberg|bayer`, иное → `INVALID_ARGUMENT`; `as_str`).
- `GifOptions` + `dither` (default `None`), `optimize_frames` (default `false`); `GifEncodeResult` + `dither`, `optimized_frames`.
- `map_to_palette` исключает прозрачную запись палитры из кандидатов для непрозрачных пикселей (исправление: ранее непрозрачный чёрный мог отобразиться в прозрачный индекс при совпадении RGB).
- **None:** точное соответствие/кэш + ближайший цвет (как раньше).
- **Floyd–Steinberg:** построчная диффузия ошибки RGB (7/16 вправо, 3/16 вниз-влево, 5/16 вниз, 1/16 вниз-вправо), прозрачные пиксели не дизерятся; ошибка — разница clamp(adjusted) и выбранного цвета палитры.
- **Bayer:** упорядоченная матрица 4×4 (`[0,8,2,10; 12,4,14,6; 3,11,1,9; 15,7,13,5]`), смещение `((m+0.5)/16 - 0.5) * 32` до ближайшего цвета.
- Точная палитра (без квантования) сохраняет пиксели байт-в-байт при любом режиме дизеринга.

### 3.2. Diff-кадры (`optimize_frames`)

- `use_diff = optimize_frames && frames.len() > 1 && !frames_have_erasure(frames)`, где erasure — пара соседних кадров с пикселем `prev.alpha >= 128 && cur.alpha < 128`. При наличии erasure или для одного кадра — полный fallback на прежнее кодирование (`optimized_frames=false`), поведение и размеры как раньше.
- При `use_diff` палитра(ы) резервируют прозрачный индекс (даже если исходные кадры полностью непрозрачны): `max_colors` уменьшается на 1 для непрозрачных цветов; `auto`/`global`/`per_frame` работают как раньше.
- Все кадры сначала квантуются/дизерятся в полные индексные кадры; затем строятся display RGBA (palette + прозрачный индекс) и diff:
  - кадр 0 — полный прямоугольник `0,0,w,h`, `disposal=1`;
  - кадр i>0 — bounding box изменившихся display-пикселей; внутри прямоугольника неизменённые пиксели кодируются прозрачным индексом (skip), изменённые — индексом текущего кадра; `disposal=1`; полностью идентичный кадр — прямоугольник `1×1` (skip-кадр);
  - GCE: `disposal=1`, transparent flag/index при наличии прозрачного индекса; image descriptor получает `left/top/width/height` прямоугольника; LZW кодирует индексы прямоугольника.
- Финальный `GifEncodeResult.optimized_frames = true` только если diff-кадры реально построены (защитные проверки на невозможность overlay → fallback).

### 3.3. Parser/verification

- `DecodedGifFrame` дополнен `left/top/width/height: u16`; `indices` остаётся row-major полного экрана (вне прямоугольника — нули-заглушки).
- `DecodedGif::frame_rgba(index)` теперь композитирует кадры `0..=index`: учитывает прямоугольник кадра, прозрачный индекс (skip), disposal 1/2/3 (2 — восстановление прямоугольника в прозрачный фон, 3 — восстановление предыдущего состояния), возвращает отображаемый кадр до disposal целевого кадра. Для полных кадров поведение совпадает с прежними тестами.

## 4. Application API, MCP и UI

- `export_gif` (`pixora-app`): параметры `dither` (default `"none"`; неизвестное значение → `INVALID_ARGUMENT` с `details.field="dither"`) и `optimize_frames` (bool, default `false`); ответ `color_handling` дополнен `dither` и `optimized_frames`.
- `pixora-mcp` каталог: `export_gif` schema `dither` enum `["none","floyd_steinberg","bayer"]`, новый `optimize_frames` bool; `14_MCP_TOOLS_SPECIFICATION.md` синхронизирован (docs-as-code тест `p7_catalog`), `11_FILE_FORMAT_ENGINE.md` обновлён (PNG/Adam7/16-bit, GIF dither/diff).
- SPA (`app.html`): в диалоге Export добавлены `Dither` select и `Optimize frames` checkbox; для GIF параметры передаются в `document/export` (`dither`, `optimize_frames`).
- Контракт: 68 MCP-инструментов, 126 операций, 9 шаблонов, 8 промптов не менялись; новые поля аддитивны.

## 5. Тесты и критерии приёмки

- `pixora-core/tests/stage13_formats.rs` (4):
  1. `png_16bit_color_types_and_trns_decode_to_rgba8` — 16-bit RGBA/RGB+tRNS/gray+tRNS/gray+alpha, конверсия с округлением, tRNS по 16 бит, indexed-16-bit → Unsupported, Sub-фильтр с `bpp=8`;
  2. `png_adam7_interlaces_rgba_indexed_subbyte_and_16bit` — Adam7 RGBA8 5×5, indexed 4-bit 5×3, 16-bit RGBA 3×3 (равенство ожидаемым пикселям), `LimitExceeded`;
  3. `gif_dither_modes_produce_patterns_and_preserve_exact_palette` — 3 режима: детерминизм, различие байт/паттернов, рост переходов против `none`, точная палитра без потерь, парсинг режимов/ошибка;
  4. `gif_diff_frames_roundtrip_size_and_fallback` — полные vs diff кадры (размер, прямоугольники, 1×1 skip, disposal 1, композитированный roundtrip global/per-frame), прозрачная анимация без erasure, fallback при erasure, одиночный кадр.
- `pixora-app/tests/p21_formats.rs` (2): импорт 16-bit Adam7 PNG через `open_document` + `get_pixel` (включая полупрозрачный `#80808080`); `export_gif` с `dither=bayer`/`optimize_frames=true` (diff-кадр, композитированные пиксели), `floyd_steinberg` без оптимизации, ошибки параметров.
- Обновлены существующие тесты: `p6_formats.rs` (16-bit/Adam7 теперь валидны, неизвестный interlace → Corrupt; struct-литералы `GifOptions`), `p6_export.rs` (неизвестный dither → `INVALID_ARGUMENT`).
- `p7_catalog` docs-as-code зелёный после обновления схемы/спеки; полный workspace: `scripts/check.ps1` (fmt, clippy `-D warnings`, tests `--locked`, doc), archtests 12/12; новых зависимостей/`unsafe` нет.

## 6. Открытые вопросы

Нет. Принятые решения: 16-битные PNG конвертируются в 8-бит с округлением, `bit_depth` в `PngDecoded` остаётся 16; PNG writer не расширяется; GIF dithering поддерживает `none|floyd_steinberg|bayer`; `optimize_frames` opt-in (default false) с fallback при erasure и резервированием прозрачного индекса; парсер `frame_rgba` композитирует кадры.
