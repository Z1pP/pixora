# Отчёт этапа P0 — Project Foundation

- **Дата:** 19.12.2026
- **Статус:** завершён (все WP0.1–WP0.8 закрыты)
- **Связанные документы:** [`../Architecture/21_DEVELOPMENT_ROADMAP.md`](../Architecture/21_DEVELOPMENT_ROADMAP.md) (§P0), [`P1_PLAN.md`](P1_PLAN.md), [`IADR-0001`](adr/IADR-0001-rust-workspace-and-toolchain.md)

---

## 1. Что сделано

Выбран стек (**Rust stable, edition 2021**, workspace без внешних зависимостей в P0) и создан инженерный фундамент Pixora: структура крейтов, базовые типы и порты, геометрия/регионы, политика лимитов/TTL, тестовая инфраструктура (детерминированные часы/ID/планировщик, PRNG, временные workspace, golden-хранилище с минимальным PNG, benchmark-харнесс, `TestHost`-каркас), структурированное логирование с redaction и метриками, архитектурные тесты зависимостей, CI и локальные скрипты проверки.

Доменная логика Pixora (документ, пиксельные буферы, рендер, история, инструменты, форматы, Application API, MCP, UI) в P0 **не реализовывалась** — это предмет P1+.

---

## 2. Закрытие работ WP0.1–WP0.8

| WP | Содержание | Результат |
|---|---|---|
| WP0.1 | Выбор стека, структура репозитория, сборочная система, линтеры, целевые ОС | Rust workspace (`Cargo.toml`, `rust-toolchain.toml`, `rustfmt.toml`, `.editorconfig`, `.gitignore`), `IADR-0001`, крейты `pixora-core`/`testkit`/`observability`/`archtests`; CI-матрица Linux/macOS/Windows |
| WP0.2 | Базовые типы и порты | `pixora-core::util` (66 `ErrorCode`, `CoreError`, `ResultEnvelope`/`ErrorEnvelope`/`ApiMeta`/`Warning`, префиксные ID + `DocumentSelector`, канонический `JsonValue` с парсером), `pixora-core::geometry` (`Point`, `Rect`, `IntRect`, `Region`), `pixora-core::ports` (`Clock`, `IdGenerator`, `Scheduler`, `CancelToken`, `ProgressSink`, `ByteSource`/`ByteSink`), `pixora-core::policy` (`Policy`) |
| WP0.3 | Тестовая инфраструктура | `pixora-testkit`: `VirtualClock`, `ManualScheduler`, `DeterministicIdGenerator`, `SplitMix64`, `TempWorkspace`, `RecordingProgressSink`, `GoldenStore`/`RgbaImage` (минимальный PNG, CRC32/Adler-32), `BenchHarness` (JSON, baseline, tolerance), `TestHost`; golden-фикстура `tests/goldens/checker_8x8.png` |
| WP0.4 | CI и архитектурные тесты зависимостей | `.github/workflows/ci.yml`; `pixora-archtests/tests/dependency_rules.rs` (5 тестов: состав workspace, отсутствие зависимостей core, правила слоёв, отсутствие циклов, запрет упоминаний адаптеров/сети в core); `scripts/check.ps1`, `scripts/check.sh` |
| WP0.5 | Логирование/наблюдаемость, redaction | `pixora-observability`: `Redactor` (Bearer, `key=value`/`key: value`, JSON-ключи, абсолютные пути, относительные пути внутри root), `Logger`/`StderrLogSink`/`MemoryLogSink`, `MetricsRegistry` |
| WP0.6 | Процессы и документация | Шаблон/правила IADR, этот отчёт, `P1_PLAN.md`, корневой `README.md`, `Documentation/Implementation/README.md`, реестр рисков (ниже) |
| WP0.7 | Каркас безопасности | `forbid(unsafe_code)`, `pixora-core` без зависимостей/сети/`std::process::Command` (архитектурный тест), redaction в логах, запрет production-зависимости от testkit, отсутствие секретов в argv/логах (правило зафиксировано) |
| WP0.8 | План P1 | `P1_PLAN.md`: задачи P1-01…P1-09 с зависимостями, результатами, критериями приёмки, тестами и рисками |

---

## 3. Карта созданных файлов

```
Cargo.toml, Cargo.lock
rust-toolchain.toml, rustfmt.toml, .editorconfig, .gitignore
README.md
.github/workflows/ci.yml
scripts/check.ps1, scripts/check.sh
Documentation/Implementation/README.md
Documentation/Implementation/P0_FOUNDATION_REPORT.md
Documentation/Implementation/P1_PLAN.md
Documentation/Implementation/adr/IADR-0001-rust-workspace-and-toolchain.md

crates/pixora-core/Cargo.toml
crates/pixora-core/src/lib.rs
crates/pixora-core/src/util/{mod.rs, error.rs, envelope.rs, id.rs, json.rs}
crates/pixora-core/src/geometry/{mod.rs, rect.rs, region.rs}
crates/pixora-core/src/ports/{mod.rs, clock.rs, id_generator.rs, scheduler.rs, cancellation.rs, progress.rs, bytes.rs}
crates/pixora-core/src/policy/mod.rs

crates/pixora-testkit/Cargo.toml
crates/pixora-testkit/src/{lib.rs, clock.rs, ids.rs, rng.rs, scheduler.rs, fs.rs, progress.rs, naming.rs, golden.rs, bench.rs, host.rs}
crates/pixora-testkit/tests/golden_fixture.rs
crates/pixora-testkit/tests/goldens/checker_8x8.png

crates/pixora-observability/Cargo.toml
crates/pixora-observability/src/{lib.rs, redact.rs, log.rs, metrics.rs}

crates/pixora-archtests/Cargo.toml
crates/pixora-archtests/src/lib.rs
crates/pixora-archtests/tests/dependency_rules.rs
```

---

## 4. Реализованные контракты (кратко)

### 4.1. `pixora-core::util`

- **`ErrorCode`** — 66 кодов из `12_APPLICATION_API.md` §4.3 + MCP-дополнения (`CONFIRMATION_DECLINED`, `CONFIRMATION_STATE_INVALID`, `NO_ACTIVE_DOCUMENT`, `RATE_LIMITED`, `SESSION_NOT_FOUND`); `ALL`, `as_str()`, `Display`, `FromStr`; тест на уникальность/round-trip.
- **`CoreError`** — `{code, message, details: Option<JsonValue>, retryable}`; `new`, `retryable`, `with_details`, `invalid_argument`, `limit_exceeded`, `cancelled`, `not_found`, `to_json` (опускает `details`, если нет). `CoreResult<T>`.
- **Envelope** — `API_VERSION = "1.0"`, `ApiMeta {api_version, request_id, warnings, extra}` (стандартные поля не перезаписываются `extra`), `Warning`, `ResultEnvelope<T: ToJson>` → `{ok:true,data,meta}`, `ErrorEnvelope` → `{ok:false,error,meta}`.
- **ID** — `IdKind` (15 префиксов), `DocumentId`…`RequestId` (макрос `define_id!`): `parse`, `from_suffix`, `from_generated_suffix`, `as_str`, `suffix`, `Display`, `FromStr`, `ToJson`; валидация суффикса `[0-9A-Za-z-]{1,64}`; `DocumentSelector::{Active, Id}` с `resolve(active)`.
- **JSON** — `JsonValue::{Null,Bool,Int,Float,String,Array,Object}`; `ToJson`; `From` для примитивов/коллекций; `to_json_string()` (канонический: ключи по алфавиту, без пробелов, non-finite float → `null`); `JsonValue::parse` (строгий: surrogate pairs, `\uXXXX`, лимит глубины 128, запрет дублей ключей/leading zeros/trailing data); ошибки с позицией.

### 4.2. `pixora-core::geometry`

- **`Point {x: i32, y: i32}`**, `offset` с проверкой переполнения.
- **`Rect {x: i32, y: i32, width: u32, height: u32}`** — `is_empty`, `x0/y0/x1/y1 -> i64`, `area`, `contains`, `to_int_rect`, `intersection`, `union`, `translate` (возвращают `Option` при выходе за диапазоны), `ToJson`.
- **`IntRect {x0,y0,x1,y1: i64}`** — полуоткрытый непустой прямоугольник, `intersection`, `union`, `translate`, `to_rect`.
- **`Region`** — нормализованный набор непересекающихся `IntRect` (сортировка по `(y0,x0)`, слияние по строкам/столбцам): `from_rect(s)`, `from_int_rect(s)`, `empty`, `bounds`, `area`, `contains`, `intersects`, `union`, `union_rect`, `intersect`, `clip`, `subtract`, `subtract_rect`, `translate`, `is_normalized`. Реализация — coordinate compression + horizontal/vertical merge; property-тест на 120 случайных парах регионов (120×24×24 точек) против точечного оракула.

### 4.3. `pixora-core::ports`

- **`Clock`** (`now_unix_ms`, `monotonic_ms`) + `SystemClock` (монотонная база — `OnceLock<Instant>`).
- **`IdGenerator`** (`next_suffix(IdKind)` + типизированные `next_*_id`) + `SystemIdGenerator` (ULID-подобные 26-символьные Crockford base32, 48 бит времени + 80 бит случайности/счётчика, потокобезопасный, монотонный; не криптографический).
- **`Scheduler`** (`schedule_after(delay_ms, task)`, `ScheduledTask`) + `ThreadScheduler` (P0-заглушка: поток на задачу).
- **`CancelToken`** (cloneable `Arc<AtomicBool>`; `cancel`, `is_cancelled`, `check() -> CoreResult<()>`).
- **`ProgressSink`/`ProgressUpdate`/`NoopProgressSink`**.
- **`ByteSource`** (`read`, `size_hint`, `read_exact_bytes` → `FORMAT_CORRUPT` с деталями) и **`ByteSink`** (`write`, `flush`); реализации для `&[u8]` и `Vec<u8>`.

### 4.4. `pixora-core::policy`

`Policy` (10 групп):

- `LimitsPolicy` — canvas (4096 side / 16 777 216 px), layers 1000, frames 2000, tags 1000, polygon points 1024, palette entries 256, plan ops 2000, pages 200/50, strings 1024, title 256, name 128, file 256 MiB, uncompressed 512 MiB, sheet 64M px, GIF 2000 frames, resource bytes 4 MiB, resource layers/frames 500, history entries 20.
- `TransactionPolicy` — min 1 с, default 5 мин, max 1 ч, max lifetime 1 ч, `renew_on_use=true`.
- `HistoryPolicy` — 500 записей, soft 128 MiB / hard 256 MiB, checkpoint every 50, coalesce window 800 мс / max 5 с.
- `PreviewPolicy` — side 64…1024…4096, bytes 2 MiB, onion ghosts 8, sheet frames 64 / 16M px.
- `ContextPolicy` (TTL 24 ч, 16/док), `TaskPolicy` (TTL 1 ч, poll 1000 мс, 4 активных), `ArtifactPolicy` (TTL 24 ч, 256 MiB), `IdempotencyPolicy` (1 ч, 10 000), `RateLimitPolicy` (60 req/s, 120 mutations/min, 10 exports/min, 60 previews/min), `McpPolicy` (confirmation `elicitation`, in-flight 16, подписки 8/64 URI, coalesce 100 мс, tools page 50/100, legacy off).
- `Policy::validate()` (проверка согласованности диапазонов с `details.field`), `Policy::production_defaults()`, **`Policy::for_tests()`** (уменьшенные лимиты/бюджеты, высокие rate limits), `Policy::to_json()`.
- Все значения — **политики**, а не обещания производительности; уточняются бенчмарками.

### 4.5. `pixora-testkit`

- **Время/планирование:** `VirtualClock` (`DEFAULT_TEST_EPOCH_MS = 1_700_000_000_000`, `advance_ms`, `set_unix_ms` не откатывает monotonic), `ManualScheduler` (`pending`, `run_due`, `advance_and_run`; задачи, планирующие новые задачи, выполняются в том же проходе).
- **ID/случайность:** `DeterministicIdGenerator` (`doc_000001`, `lyr_000001`, … — счётчик на вид), `SplitMix64` (проверенные векторы, диапазоны, `bool_with_probability`, `shuffle`).
- **FS:** `TempWorkspace` (уникальный каталог в `%TEMP%/pixora-testkit`, запись/чтение относительных путей, очистка на Drop, запрет `..`/абсолютных путей).
- **Прогресс:** `RecordingProgressSink`.
- **Golden:** `RgbaImage` (`new`, `filled`, `from_fn`, `get_pixel`/`set_pixel`, `encode_png`/`decode_png`), `GoldenStore` (`compare`, `write`, `path_for`; статусы `Created`/`Updated`/`Matched`; `Mismatch` с числом пикселей, размерами и первым отличием; env `PIXORA_UPDATE_GOLDENS=1` или `with_update`). PNG-кодек: только RGBA8, filter 0, stored DEFLATE, CRC32 IEEE, Adler-32, поддержка multi-block; предназначен исключительно для тестов.
- **Benchmark:** `BenchHarness` (`measure`, `record`; `BenchResult {min,median,p95,mean ns}`, JSON `<dir>/<name>.json`, baseline `<dir>/baseline/<name>.json`, `BaseLineVerdict::{NoBaseline, BaselineUpdated, WithinTolerance, Regression}`, env `PIXORA_UPDATE_BASELINES=1` или `with_update_baselines`).
- **`TestHost`** — связка `Policy::for_tests()`, `VirtualClock`, `DeterministicIdGenerator`, `ManualScheduler`, `TempWorkspace`, `RecordingProgressSink` (каркас; сервисы AppHost подключаются в P1+).

### 4.6. `pixora-observability`

- **`Redactor`** — `redact_text` (Bearer-токены, `key=value`/`key: value`/кавычки для чувствительных ключей, Windows drive/UNC/POSIX-пути → `[redacted-path]`, URL и относительные пути сохраняются), `redact_json` (рекурсивно; чувствительные ключи → `[REDACTED]`), `relative_path(path, root)` (нормализация разделителей, запрет `..`/выхода за root).
- **`Logger`** — уровни `Debug<Info<Warn<Error`, фильтрация, redaction сообщения/target/полей, `LogRecord::to_json_value`; `StderrLogSink` (JSON-строка в stderr — stdout свободен для stdio MCP), `MemoryLogSink`.
- **`MetricsRegistry`** — атомарные счётчики (`inc`, `add`, `get`, `snapshot`, `reset`), потокобезопасность.

### 4.7. `pixora-archtests`

5 тестов:
1. `workspace_contains_expected_foundation_crates` — обязательные крейты, каждый отнесён к слою, все перечислены в workspace.
2. `core_has_no_dependencies` — `pixora-core` без зависимостей.
3. `dependency_edges_follow_layering` — правила `Core`, `Application`, `Adapter`, `Infrastructure`, `Test` (normal/dev).
4. `no_dependency_cycles` — DFS-проверка циклов.
5. `core_sources_do_not_reference_adapters_or_network` — в `crates/pixora-core/src` нет `pixora_app`, `pixora_mcp`, `pixora_desktop`, `pixora_cli`, `pixora_testkit`, `pixora_observability`, `std::net`, `std::process::Command`.

---

## 5. Проверки

Выполнено локально (Windows, Rust 1.99.1):

| Команда | Результат |
|---|---|
| `cargo fmt --all -- --check` | OK |
| `cargo clippy --workspace --all-targets -- -D warnings` | OK (0 предупреждений) |
| `cargo test --workspace --all-targets --locked` | OK |
| `cargo doc --workspace --no-deps --locked` | OK |

Тесты по крейтам (на момент отчёта):

| Крейт / цель | Тестов |
|---|---:|
| `pixora-core` (unit) | 50 |
| `pixora-observability` (unit) | 11 |
| `pixora-testkit` (unit) | 34 |
| `pixora-testkit` (`tests/golden_fixture.rs`) | 1 |
| `pixora-archtests` (`tests/dependency_rules.rs`) | 5 |
| **Итого** | **101** |

Проверено покрытие ключевых свойств: канонический JSON/surrogate/глубина/дубли; round-trip всех 66 кодов; ID-валидация/уникальность/потокобезопасность; геометрия и `Region` против точечного оракула; overflow-ветки `Rect`/`IntRect`; дефолтные/тестовые политики и их валидация; виртуальные часы/планировщик; PNG round-trip (включая >65 535 байт), обнаружение повреждений; golden-сценарии Created/Matched/Mismatch/Updated и golden-фикстура; benchmark measure/record/baseline/regression; redaction секретов/путей/JSON; логи и метрики; архитектурные правила.

---

## 6. Отклонения и уточнения относительно архитектуры/плана

1. **`max_lifetime_ms` по умолчанию = `max_ttl_ms` = 1 ч** (в архитектуре `max_lifetime` упоминался как пример «30 мин»). Сделано для согласованности с диапазоном `ttl_ms` 1000…3 600 000 из `12_APPLICATION_API.md`; значение остаётся политикой. В `Policy::for_tests()` — 120 с при max TTL 60 с.
2. **PNG в `pixora-testkit`** — не полноценный адаптер: только RGBA8 + stored DEFLATE + filter 0, для golden-файлов. Полный PNG-кодек — P6.
3. **`ThreadScheduler`** — простая P0-реализация (поток на задачу); для playback на P5 предполагается отдельный драйвер, а не таймер на кадр.
4. **`TestHost`** — каркас-связка портов; `Pixora.AppHost`/`PixoraApp` появятся на P3 (согласно `21_DEVELOPMENT_ROADMAP.md`).
5. **UI-фреймворк** не выбран окончательно: предварительный кандидат `egui`/`eframe` (+`wgpu`) зафиксирован в IADR-0001; окончательный IADR — перед P8.
6. **Нулевые внешние зависимости P0** — осознанно; выбор библиотек для сжатия/CRC32C/PNG/GIF/ASE/UI-wgpu будет отдельными IADR на P1/P6/P8.
7. **`Cargo.lock`** коммитится (приложение/workspace), несмотря на отсутствие внешних зависимостей.

---

## 7. Риски P0/P1 и меры

| Риск | Влияние | Мера |
|---|---|---|
| Неверный выбор UI-фреймворка (Rust-экосистема) | Дорогая переделка на P8 | Ранний прототип Canvas View на тестовом AppHost (допустим параллельно P7), отдельный IADR перед P8, тонкий UI-слой поверх Application API |
| Зависимость от собственных реализаций (zlib/PNG/GIF/CRC32C) | Сроки/качество P6 | Отдельные IADR по зависимостям с аудитом лицензий; мини-кодеки только для тестов; fuzz/golden-тесты |
| Рост сложности `pixora-testkit`/`observability` | Поддержка | Testkit — только dev; API минимальны; архитектурные тесты |
| Кроссплатформенные различия (пути, temp, тайминги) | Флейки в CI | Относительные пути в тестах, `TempWorkspace`, детерминированные порты; matrix CI; benchmark-тесты без жёстких порогов |
| Нулевые зависимости → изобретение велосипедов | Время | Использовать проверенные алгоритмы/векторы (SplitMix64, ULID, CRC/Adler, coordinate compression), покрывать golden/property-тестами |
| Benchmark-флейки | Ложные регрессии | `BenchHarness` сравнивает с tolerance; жёсткие пороги только после baseline; в PR — smoke |
| Ошибки в Region/JSON на границах | Баги в будущем рендере/API | Property-тесты, overflow-тесты, строгий парсер; ревью |

---

## 8. Открытые вопросы

1. Финальный выбор UI-фреймворка (P8; кандидат `egui`/`eframe`+`wgpu`).
2. Решение по zlib/CRC32C/PNG/GIF/ASE-реализациям: собственные модули vs внешние крейты (IADR на P1/P6).
3. Нужен ли `serde` для DTO/манифестов после P0 или достаточно собственного `JsonValue` (решение при проектировании DTO P3/P6).
4. Пороговые значения `Policy` и benchmark-бюджеты — после первых бенчмарков P1–P5.
5. Правила хранения `Cargo.lock`/версий toolchain при релизах (обновление `rust-toolchain.toml` по мере выхода stable).

---

## 9. Следующий шаг

Переход к **P1 (Core Data Model · Pixel Engine · Color)** по [`P1_PLAN.md`](P1_PLAN.md): модель документа и инварианты, тайловый `PixelBuffer` 64×64, CoW/`PixelDraft`/`TileDeltaSet`/`Region`, `ColorValue` и формулы blend/конверсий, палитры/`transparentIndex`/median cut, промежуточное представление модели (JSON) и тесты (unit/golden/property). Начинать с P1-01 и P1-02 параллельно с P1-04 (цветовые формулы — чистые функции).
