# Отчёт этапа P9 — Integration · Hardening · Release

> **Обновление Stage 9:** ограничение stored DEFLATE закрыто — `.pixora`/PNG/ASE/preview используют реальный DEFLATE (LZ77 + fixed/dynamic Huffman), см. [`STAGE9_DEFLATE_ENCODER_REPORT.md`](STAGE9_DEFLATE_ENCODER_REPORT.md). Остальные ограничения P9 в силе.

> **Обновление Stage 13:** PNG reader поддерживает 16-bit/Adam7, GIF export — дизеринг и diff-кадры (`optimize_frames`), см. [`STAGE13_FORMATS_REPORT.md`](STAGE13_FORMATS_REPORT.md). Остальные ограничения P9 в силе.
> **Обновление Stage 14:** версия продукта приведена к `1.0.0`, добавлен автоматизированный browser smoke E2E (`p22_browser_smoke`), бандл пересобран и верифицирован (`dist/pixora-1.0.0-windows-amd64`), см. [`STAGE14_RELEASE_E2E_REPORT.md`](STAGE14_RELEASE_E2E_REPORT.md).

- **Дата:** 20.12.2026
- **Статус:** завершён (задачи P9-01…P9-08 закрыты; остаточные отклонения зафиксированы в §5)
- **Основание:** [`P9_PLAN.md`](P9_PLAN.md), `Documentation/Architecture/21_DEVELOPMENT_ROADMAP.md` (§P9), `01_SYSTEM_DESIGN.md`, `12_APPLICATION_API.md`, `13_MCP_ARCHITECTURE.md`, `16_MCP_SECURITY.md`, `17_UI_ARCHITECTURE.md`, `18_PERFORMANCE_ARCHITECTURE.md`, `19_TESTING_ARCHITECTURE.md` (§8–9)
- **Предусловие:** P8 завершён ([`P8_CORE_REPORT.md`](P8_CORE_REPORT.md), [`IADR-0009`](adr/IADR-0009-p8-desktop-ui-decisions.md))
- **Решения и отклонения:** [`adr/IADR-0010-p9-integration-hardening-release.md`](adr/IADR-0010-p9-integration-hardening-release.md)
- **Матрица приёмки S01–S28:** [`P9_ACCEPTANCE_MATRIX.md`](P9_ACCEPTANCE_MATRIX.md)
- **Руководство по поставке и MCP:** [`P9_RELEASE_GUIDE.md`](P9_RELEASE_GUIDE.md)

---

## 1. Что сделано

P9 замкнул связку Desktop ↔ MCP на одном живом `PixoraApp`, добавил дисковый crash-recovery journal, закрыл приёмку S01–S28, выполнил hardening/soak/security-проверки, ускорил компоновку Canvas и `tools/list`, собрал переносимый релизный бандл и синхронизировал документацию. Внешние зависимости, `unsafe` и границы слоёв не менялись.

### 1.1. Attached AppHost RPC (`pixora-desktop`)

- `crates/pixora-desktop/src/attached_rpc.rs`:
  - `AttachedInfo { instance_id, endpoint, token, discovery_path }` с безопасным `to_ui_json()` (без токена: `enabled`, `protocol`, `instance_id`, `endpoint`, `attach_command`).
  - `AttachedHost` — accept-loop в отдельном потоке (nonblocking `TcpListener` с poll-интервалом 20 мс и `AtomicBool` остановки), соединение на клиента в отдельном потоке; `Drop` останавливает цикл, join’ит поток и удаляет discovery-файл.
  - `start_attached_host(desktop, instance_dir)`: bind `127.0.0.1:0`, per-run токен — 64-hex (`WebServer::generate_token()`), `instance_id = desktop-<pid>-<8hex>`, каталог discovery — `instance_dir` или `PIXORA_DESKTOP_INSTANCE_DIR`, иначе `<temp>/pixora-desktop/instances`; discovery JSON (`protocol:"pixora-attach/1"`, `instance_id`, `app:"pixora-desktop"`, `version`, `pid`, `addr`, `token`, `created_at_ms`) пишется атомарно (temp+rename); метаданные `mcp_attach` кладутся в `DesktopApp::set_mcp_attach_info`.
  - Транспорт: newline-delimited JSON поверх TCP; запрос `{id, token, action:"now"|"execute", operation?, params?, options?}`; ответ `{id, ok:true, result, server_time_ms}` или `{id, ok:false, error:{code, message}}`.
  - Безопасность: токен обязателен на каждый запрос и сравнивается constant-time (`web::constant_time_eq`), неверный токен → `UNAUTHORIZED` + закрытие соединения; `options.principal` принимается только с `kind="mcp"` (`ui`/`system` → `PERMISSION_DENIED` + закрытие), id 1..=128 символов, `display_name` ≤128, scope `lease:revoke` запрещён (`PERMISSION_DENIED`); строгая валидация `options` (`transaction_id`, `expected_revision`, `idempotency_key`, `context_id`, `timeout_ms`, `origin`); `params` обязан быть объектом; лимит строки запроса 16 МиБ (`LINE_TOO_LONG`), таймауты сокета 60 с; UTF-8/JSON-ошибки → `INVALID_REQUEST`.
- `crates/pixora-desktop/src/web.rs`: `WebServer` получил `Option<AttachedHost>`; новые конструкторы `bind_with_options(addr, desktop, token, enable_attach, instance_dir)` и `bind_loopback_with_attached(bind, port, desktop, token, enable_attach, instance_dir)`; прежние `bind`/`bind_loopback` сохранены (attach выключен); `attached_info()`; `constant_time_eq` стал `pub(crate)`.
- `crates/pixora-desktop/src/controller.rs`: `mcp_attach: Option<JsonValue>`, `set_mcp_attach_info`, поле `mcp_attach` в snapshot (enabled/protocol/instance_id/endpoint/attach_command, без токена).
- `crates/pixora-desktop/src/main.rs`: attached RPC включён по умолчанию; флаг `--no-mcp-attach`; вторая строка stdout `Pixora Desktop MCP attach: pixora-mcp --attach <instance_id>`; справка обновлена.
- `crates/pixora-desktop/src/app.html`: Settings показывает `Attached AppHost: <instance_id> · <attach_command> · <endpoint>` либо `Attached AppHost: disabled`.

### 1.2. MCP-клиент attached-режима и backend (`pixora-mcp`)

- `crates/pixora-mcp/src/attached.rs`:
  - `AttachedInstance` (instance_id, app, version, pid, addr, token, created_at_ms, discovery_path), `ATTACH_PROTOCOL="pixora-attach/1"`, `INSTANCE_DIR_ENV="PIXORA_DESKTOP_INSTANCE_DIR"`, `instance_dir()`; discovery-файл ограничен 64 КиБ, требует JSON-объект, протокол `pixora-attach/1`, непустые `instance_id`/`addr`, токен ≥32 символов, loopback-адрес (иначе явная ошибка).
  - `resolve_instances(reference)`: `auto`/`latest` — все опубликованные экземпляры, новые первыми (по `created_at_ms`, затем `instance_id`); путь к discovery JSON (по `/`, `\`, `.json` или абсолютному пути); иначе instance id / `<id>.json` в каталоге discovery. Понятные ошибки без утечки токена («No Pixora Desktop instance is published…», «was found…»).
  - `AttachedClient::connect(reference)` перебирает кандидатов до первого доступного: TCP connect (таймаут 5 с), read/write-таймауты 60 с, `set_nodelay(true)`, handshake `now` (валидирует токен и узнаёт часы хоста).
  - `now_ms()` — запрос `now` с fallback на последнее известное серверное время/системные часы; `execute(operation, params, options)` сериализует `CallOptions` (`principal`, `origin`, `transaction_id`, `expected_revision`, `idempotency_key`, `context_id`, `timeout_ms`), проверяет лимит строки ответа 64 МиБ; при обрыве/ошибке транспорта возвращает API-envelope `ok:false`, `error:{code:"ATTACHED_UNAVAILABLE", retryable:true, message}`.
- `crates/pixora-mcp/src/server.rs`:
  - `ApiBackend { Local(Box<PixoraApp>), Attached(Box<AttachedClient>) }`; `McpServer` работает через `execute_api`/`now_ms`; `new`/`with_secret`/`with_logger`/`with_secret_and_logger` остались локальными; добавлены `attached_with_logger`, `attached_with_secret_and_logger`, `is_attached`; `app()`/`app_mut()` для attached паникуют (локального приложения нет).
  - B16: `tools_list_cache: BTreeMap<String, JsonValue>` — кэш страниц `tools/list` по ключу `(scope_hash, cursor)`; ошибки/невалидные курсоры не кэшируются.
- `crates/pixora-mcp/src/main.rs`: `--attach <instance-id|auto|discovery.json>` и алиас `--instance <...>`; конфликты с `--workspace` и `--headless` отклоняются с явными сообщениями; `PreparedBackend` (`Local`/`Attached`), подключение до старта транспорта; `server_started` логирует `attached=true` и `instance_id` без токена; справка обновлена.
- `crates/pixora-archtests/tests/dependency_rules.rs`: для `pixora-mcp/src` `std::net` разрешён в `http.rs` и `attached.rs`, `std::fs` — только в `attached.rs` (чтение discovery-файла); запреты `pixora_core`/`pixora_desktop`/`pixora_cli`/`pixora_testkit`/`std::process::Command` и все границы крейтов сохранены.

### 1.3. Crash-recovery journal (`pixora-core`, `pixora-app`, `pixora-desktop`)

- `crates/pixora-core/src/history/engine.rs`: новый публичный `HistoryEngine::mark_unsaved()` — сбрасывает saved-baseline (`entry_id=None`, `state_hash=None`, `lost=true`) и снимает pinned-флаг записи; используется восстановленным документом, у которого ещё нет сохранённой версии.
- `crates/pixora-app/src/recovery.rs` + хуки:
  - `PixoraApp::enable_recovery_journal(dir)` (создаёт каталог, чистит `*.tmp`, сохраняет `RecoveryJournal { dir }`), `recovery_journal_dir()`, `disable_recovery_journal()`.
  - Снимок: `<entry_id>.pixora` (результат `write_pixora` с `include_preview=false`, `include_thumbnail=false`, `include_extn=true`; проверка лимита `max_file_bytes`) + `<entry_id>.json` (sidecar: `entry_id`, `document_id`, `title`, `revision`, `modified_at_ms`, `created_at_ms`, `source_path?`, `format:"pixora"`, `bytes`); запись атомарная (temp+rename с fallback remove+rename на Windows). `entry_id` = `document_id`.
  - `after_mutation(app, doc_id)`: если журнал включён — при `is_modified()` пишет/обновляет снимок, иначе удаляет запись; вызывается после успешных commit в `run_auto_mutation`/`commit_transaction_internal` (не `no_change`) и после `undo`/`redo`; ошибки журнала не ломают операцию (best-effort).
  - `on_saved_or_closed(app, doc_id)`: удаляет запись после `save_document_internal` (включая `save_document_as`, `close_document(save=true)`) и `close_document` (включая `discard=true`).
  - Операции (зарегистрированы в `app.rs`, `ops_document.rs::dispatch`, `OPERATIONS` и `get_capabilities`):
    - `recovery_list` (scope `documents:read`, `limit` 1..=`max_page_size`, только пары валидный sidecar + существующий snapshot, сортировка по `modified_at_ms` убыв., затем `entry_id`; `{entries:[...]}`).
    - `recovery_restore` (scope `documents:create` + `documents:read`; `entry_id` валидируется `[A-Za-z0-9_-]{1,128}`; `read_sidecar` + `read_pixora` с лимитом и ошибкой `FORMAT_CORRUPT`; `remap_and_publish` создаёт новый документ; `source_path`/`source_format`/`disk_state`/`saved_revision` очищаются, `engine.mark_unsaved()`; старая запись удаляется, новая пишется под новым `document_id`; ответ `{document_id, revision:1, recovered:true, recovery_entry_id, warnings:[RECOVERY_JOURNAL_RESTORED], …}`; отсутствие записи/выключенный журнал → `NOT_FOUND`).
    - `recovery_discard` (scope `documents:write`; валидация `entry_id`; удаление `.pixora`/`.json`/`.tmp`; `NOT_FOUND`, если записи нет/журнал выключен; `{discarded:true, entry_id}`).
  - `remap_and_publish` в `ops_files.rs` стал `pub(crate)` для восстановления; `close_document` удаляет запись через `on_saved_or_closed` (в т.ч. при `discard=true`, т.е. явный сброс документа = отказ от восстановления).
- `crates/pixora-desktop`:
  - `controller.rs`: `recovery_entries: Vec<JsonValue>` в `DesktopApp`; `enable_recovery_journal(dir)` (включает журнал приложения и загружает список), `recovery_enabled()`, `recovery_list()` (limit ≤ `min(page_limit,50)`), `recovery_restore(entry_id)` (восстанавливает, делает документ активным, загружает вкладку, poll), `recovery_discard(entry_id)`; `poll()` обновляет кэш записей, если журнал включён; `snapshot.recovery` — массив записей; web endpoints `recovery/list`, `recovery/restore`, `recovery/discard`.
  - `main.rs`: CLI `--recovery-dir <dir>` / env `PIXORA_RECOVERY_DIR` / по умолчанию `<temp>/pixora-desktop/recovery`; журнал включается при старте Desktop.
  - `app.html` + `i18n.rs`: диалог Recovery («Восстановление»; открывается кнопкой **Help** в меню, действие `dialog-recovery`): список записей (title, revision, bytes, source_path) с кнопками Restore/Discard; после Restore вкладка открывается и состояние обновляется, после Discard список перечитывается; пустой журнал показывает локализованное сообщение; ключи `dialog.recovery_title`, `action.restore`, `action.discard` (ru/en).

### 1.4. Производительность (B10, B16)

- **B10 — `compose_viewport` (`crates/pixora-desktop/src/canvas.rs`):** для каждого видимого тайла один раз предвычисляются отображения экранных колонок/строк в локальные координаты тайла (nearest-neighbor), пиксели читаются напрямую из RGBA-среза без граничных проверок на пиксель, добавлен быстрый путь source-over для `alpha == 255` (полная замена); полупрозрачные пиксели идут прежним `source_over`.
- **B16 — кэш `tools/list` (`crates/pixora-mcp/src/server.rs`):** страницы каталога кэшируются по `(scope_hash, cursor)` и возвращаются без повторной фильтрации/сериализации схем; невалидные курсоры отклоняются до кэширования.
- **B10/B12 smoke-числа** (`cargo test -p pixora-desktop --test p8_benchmarks -- --ignored --nocapture`, debug-профиль, 20.12.2026):

| Бенчмарк | P8 (median) | P9 (median) | Изменение |
|---|---|---|---|
| `p8_b10_compose_viewport_512_overlays` | 37.8 мс | **29.60 мс** | −22% |
| `p8_b10_pan_render_canvas_256_cached` | 33.2 мс | **28.99 мс** | −13% |
| `p8_b10_zoom_render_canvas_256_cached` | 38.7 мс | **28.59 мс** | −26% |
| `p8_b12_export_preview_png_256` | ~36 мс | **35.99 мс** | без изменений |
| `p8_b12_export_png_artifact_256` | ~41 мс | **40.82 мс** | без изменений |
| `p8_b12_staged_preview_png_256` | ~80 мс | **79.48 мс** | без изменений |

Golden-рендеры (`p8_goldens`, `p8_canvas_scene/overlays/ai_staged`, `p2/p3/p5` golden) совпадают байт-в-байт: оптимизация семантику композиции не изменила. B12 (PNG/превью) не оптимизировался в P9 — остаётся stored-DEFLATE и CPU-кодек.

### 1.5. Приёмка, soak, hardening, security

- **`crates/pixora-app/tests/p9_acceptance.rs` (6):** `s01_create_draw_history_save_reopen_matches` (рисование, слои, undo/redo, save, close, reopen: совпадение PNG-превью до/после, чистая история, `isModified=false`), `s02_ai_task_many_ops_one_revision_one_undo_with_staged_preview` (60 `draw_pixel` + слой/прямоугольник/кадр/тег в MCP-транзакции: читатель видит base-ревизию, владелец — staged-превью, commit даёт одну ревизию и одну undo-запись с `origin.kind=mcp`/`agent`/`task_id`, один undo отменяет всё), `s06_saved_state_tracks_edit_undo_selection_and_saved_revision` (edit→modified, undo→clean, selection-only не меняет modified, повторный цикл), `s22_transaction_isolation_reader_owner_and_foreign_preview` (изоляция читателя/владельца, `TRANSACTION_NOT_OWNER` для чужого `transaction_id`), `s25_history_pagination_branching_explicit_redo_and_stale_cursor` (пагинация, ветвление, `redo(entry_id)` по direct-child, `CONFLICT` на устаревший курсор), `s26_frame_deletion_updates_tags_undo_restores_and_last_frame_is_protected` (сужение тега, Undo, удаление тега, `LAST_FRAME`).
- **`crates/pixora-app/tests/p9_soak.rs` (1):** 350 детерминированных шагов (SplitMix64) `draw_pixel`/`undo`/`redo` на 16×16 против эталонной модели пикселей и стеков undo/redo; периодические полные сверки 256 пикселей и `can_undo`/`can_redo`; финальные undo-all → все прозрачны, redo-all → совпадение с финальной моделью; save/close/reopen с совпадением preview PNG. Политика soak: `max_entries=2000`, `checkpoint_every=10_000`, увеличенные бюджеты истории.
- **`crates/pixora-mcp/tests/p9_hardening.rs` (1):** кэш `tools/list` (страница 50 инструментов artist-профиля, повторные запросы и cursor-страница 9 инструментов байт-идентичны, битые/чужие курсоры → `-32602` без порчи кэша, следующий валидный запрос снова идентичен).
- **`crates/pixora-mcp/tests/p9_attached.rs` (1):** реальный процесс `pixora-mcp --attach <discovery.json>` против mock AppHost: `server/discover`, `create_document`/`get_document_info`/`begin_transaction`/`draw_pixel`/`commit_transaction`; проверка переданных `token`, `principal.kind="mcp"`, `principal.id="mcp_artist"`, scopes (есть `documents:create`, нет `lease:revoke`), `origin.agent` (clientInfo), `origin.correlation_id` (`mcp:…`), `transaction_id` в params; ошибки discovery: не-loopback адрес, отсутствующий файл, чужой протокол.
- **`crates/pixora-desktop/tests/p9_attached_rpc.rs` (1):** discovery-файл (протокол, id, loopback endpoint, токен, pid), неверный токен → `UNAUTHORIZED` + закрытие, handshake `now`, `create_document`/`draw_pixel` через RPC меняют общий `PixoraApp` (Desktop видит документ, ревизию и пиксели в preview), spoofing `kind="ui"` → `PERMISSION_DENIED`, escalation `lease:revoke` → `PERMISSION_DENIED`, malformed-запрос → `INVALID_ARGUMENT`, `snapshot.mcp_attach` содержит instance_id/attach_command и не содержит ни attached-, ни UI-токена, `drop(WebServer)` удаляет discovery-файл.
- **`crates/pixora-app/tests/p9_recovery.rs` (2):** `recovery_journal_snapshots_restores_discards_and_cleans_up` (запись `<doc>.pixora`+`.json` после commit, sidecar-поля, очистка при save, запись после edit и очистка при undo к сохранённому, рестарт AppHost с тем же каталогом, `../../etc/passwd` → `INVALID_ARGUMENT`, отсутствующая запись → `NOT_FOUND`, restore → новый unsaved-документ с `saved_revision=null`, пикселем и пустой историей, новая запись под новым id, save очищает, discard удаляет, close(discard) очищает) и `recovery_list_is_empty_when_journal_disabled` (выключенный журнал: пустой список, restore/discard → `NOT_FOUND`).
- **`crates/pixora-desktop/tests/p9_recovery_ui.rs` (1):** рисование пикселя → запись в snapshot/recovery-list; рестарт Desktop на том же каталоге → запись видна; `recovery/restore` открывает активную unsaved-вкладку с восстановленным пикселем на Canvas (PNG-декодирование), старой записи нет, есть новая под новым doc id; `recovery/discard` очищает список; повторный restore удалённой записи → `NOT_FOUND`.
- **Обновлённые тесты:** `pixora-mcp/tests/p4_stdio.rs` (CLI-контракт: `--attach auto`/`--instance default` без опубликованных экземпляров → явные ошибки discovery, `--attach` + `--headless` / `--workspace` → конфликт, пустой `--attach` → ошибка, help содержит `--attach`).
- **Матрица S01–S28:** [`P9_ACCEPTANCE_MATRIX.md`](P9_ACCEPTANCE_MATRIX.md) — 28/28 сценариев с конкретными тестами/наборами; security- и soak-наборы P2–P8 остались зелёными.

### 1.6. Поставка, скрипты, документация

- `scripts/package.ps1` (Windows) и `scripts/package.sh` (POSIX): release-сборка `cargo build --release --locked -p pixora-desktop -p pixora-mcp`, проверка совпадения версий бинарей, бандл `dist/pixora-<version>-<os>-<arch>/` с `pixora-desktop(.exe)`, `pixora-mcp(.exe)`, `README.md`, `P8_USER_GUIDE.md`, `P9_RELEASE_GUIDE.md`, `P9_CORE_REPORT.md`, `IADR-0010…md`, smoke-проверка `--version` упакованных бинарей и `SHA256SUMS.txt` (хэши всех файлов бандла, кроме самого файла).
- Документы P9: `P9_PLAN.md`, `P9_CORE_REPORT.md` (этот отчёт), `P9_ACCEPTANCE_MATRIX.md`, `P9_RELEASE_GUIDE.md`, `adr/IADR-0010-p9-integration-hardening-release.md`; обновлены `P8_USER_GUIDE.md`, `Documentation/Implementation/README.md`, корневой `README.md`.

### 1.7. Archtests

- `pixora-archtests`: **11/11** (без изменения числа тестов; уточнено исключение для `pixora-mcp`: `std::net` — `http.rs` + `attached.rs`, `std::fs` — только `attached.rs`).

---

## 2. Закрытие задач P9-01…P9-08

| Задача | Содержание | Результат |
|---|---|---|
| **P9-01** | Attached AppHost RPC и `pixora-mcp --attach` | `attached_rpc.rs`, `web.rs`, `controller.rs`, `main.rs`, `app.html`; `attached.rs`, `server.rs` (`ApiBackend`, `tools_list_cache`), `main.rs`; `p9_attached_rpc.rs` (1), `p9_attached.rs` (1), `p4_stdio.rs`, ручной E2E; archtest-исключения |
| **P9-02** | Crash-recovery journal | `HistoryEngine::mark_unsaved()`, `pixora-app/src/recovery.rs` + хуки, операции `recovery_*` в `OPERATIONS`/capabilities; `controller.rs` кэш/web endpoints/snapshot `recovery`, CLI `--recovery-dir`/`PIXORA_RECOVERY_DIR`, SPA-диалог + i18n; `p9_recovery.rs` (2), `p9_recovery_ui.rs` (1) |
| **P9-03** | Приёмка S01–S28 | `p9_acceptance.rs` (6: S01, S02, S06, S22, S25, S26), `P9_ACCEPTANCE_MATRIX.md` (28/28) |
| **P9-04** | Hardening, soak, security | `p9_soak.rs` (1), `p9_hardening.rs` (1), attached security-тесты, ручной E2E Desktop+MCP (§6.4); наборы P4/P7/P8 зелёные |
| **P9-05** | Производительность | `compose_viewport` (B10), `tools_list_cache` (B16), повторный прогон `p8_benchmarks` (§1.4) |
| **P9-06** | Поставка и руководства | `scripts/package.ps1`, `scripts/package.sh`, `P9_RELEASE_GUIDE.md`, обновлённый `P8_USER_GUIDE.md`, релизный бандл (§6.3) |
| **P9-07** | Документация P9 | `P9_PLAN.md`, `P9_CORE_REPORT.md`, `IADR-0010`, `P9_ACCEPTANCE_MATRIX.md`, `P9_RELEASE_GUIDE.md`, `Implementation/README.md`, корневой `README.md` |
| **P9-08** | Финальные проверки | fmt, clippy `-D warnings`, `cargo test --workspace --all-targets --locked`, `cargo doc --workspace --no-deps --locked`, `scripts/check.ps1` зелёные; packaging smoke пройден (§6.1–6.3) |

---

## 3. Карта созданных/изменённых файлов P9

```
crates/pixora-desktop/src/attached_rpc.rs      # NEW: loopback JSON-lines AppHost RPC, discovery-файл, токен, principal-фильтр, AttachedHost
crates/pixora-desktop/src/web.rs               # bind_with_options/bind_loopback_with_attached, attached_info, constant_time_eq pub(crate)
crates/pixora-desktop/src/controller.rs        # mcp_attach snapshot, recovery_* методы/кэш/web endpoints/snapshot.recovery
crates/pixora-desktop/src/main.rs              # CLI --no-mcp-attach, --recovery-dir, PIXORA_RECOVERY_DIR, вторая строка stdout, журнал по умолчанию
crates/pixora-desktop/src/canvas.rs            # B10: предвычисление nearest-neighbor колонок/строк на тайл, быстрый путь alpha=255
crates/pixora-desktop/src/app.html             # Settings: Attached AppHost; Recovery-диалог (кнопка Help) со списком и Restore/Discard
crates/pixora-desktop/src/i18n.rs              # dialog.recovery_title / action.restore / action.discard (ru/en)
crates/pixora-desktop/tests/p9_attached_rpc.rs # NEW: attached RPC security/state/discovery/cleanup (1)
crates/pixora-desktop/tests/p9_recovery_ui.rs  # NEW: Desktop recovery UI restore/discard/render (1)
crates/pixora-mcp/src/attached.rs              # NEW: discovery resolution, AttachedClient, handshake, сериализация CallOptions, ATTACHED_UNAVAILABLE
crates/pixora-mcp/src/server.rs                # ApiBackend Local(Box)/Attached(Box), attached_with_*, is_attached, tools_list_cache (B16)
crates/pixora-mcp/src/main.rs                  # CLI --attach/--instance, конфликты с --headless/--workspace, PreparedBackend, лог attached/instance_id
crates/pixora-mcp/src/lib.rs                   # экспорт attached::{AttachedClient, AttachedInstance, ATTACH_PROTOCOL, INSTANCE_DIR_ENV} и модуля attached
crates/pixora-mcp/tests/p4_stdio.rs            # обновлён CLI-контракт attach/discovery-ошибок
crates/pixora-mcp/tests/p9_attached.rs         # NEW: реальный процесс pixora-mcp --attach против mock AppHost (1)
crates/pixora-mcp/tests/p9_hardening.rs        # NEW: кэш tools/list, курсоры (1)
crates/pixora-app/src/recovery.rs              # NEW: журнал (snapshot+sidecar, atomic), list/restore/discard, cleanup, хуки
crates/pixora-app/src/app.rs                   # поле recovery, enable/disable/recovery_journal_dir, dispatch recovery_*, хуки after_mutation
crates/pixora-app/src/ops_document.rs          # dispatch recovery_*, OPERATIONS, on_saved_or_closed в close_document
crates/pixora-app/src/ops_files.rs             # remap_and_publish pub(crate), on_saved_or_closed после save, recovery::on_saved_or_closed
crates/pixora-app/src/ops_transactions.rs      # after_mutation после undo/redo
crates/pixora-app/tests/p9_acceptance.rs       # NEW: S01, S02, S06, S22, S25, S26 (6)
crates/pixora-app/tests/p9_recovery.rs         # NEW: journal lifecycle/restart/restore/discard/validation (2)
crates/pixora-app/tests/p9_soak.rs             # NEW: 350 шагов draw/undo/redo vs модель + save/reopen (1)
crates/pixora-core/src/history/engine.rs       # HistoryEngine::mark_unsaved()
crates/pixora-archtests/tests/dependency_rules.rs # исключения std::net/std::fs для pixora-mcp/src/attached.rs
scripts/package.ps1                            # NEW: Windows release-бандл + smoke + SHA256SUMS
scripts/package.sh                             # NEW: POSIX release-бандл + smoke + SHA256SUMS

Documentation/Implementation/P9_PLAN.md
Documentation/Implementation/P9_CORE_REPORT.md
Documentation/Implementation/P9_ACCEPTANCE_MATRIX.md
Documentation/Implementation/P9_RELEASE_GUIDE.md
Documentation/Implementation/adr/IADR-0010-p9-integration-hardening-release.md
Documentation/Implementation/P8_USER_GUIDE.md   # обновлён (attached MCP, recovery, CLI, ограничения)
Documentation/Implementation/README.md          # статус P9 + IADR-0010
README.md                                        # статус 1.0, P9-разделы, ограничения
```

---

## 4. Контракты P9

### 4.1. Attached AppHost RPC

- **Discovery-файл** (каталог `<temp>/pixora-desktop/instances`, override `PIXORA_DESKTOP_INSTANCE_DIR`):
  `{protocol:"pixora-attach/1", instance_id:"desktop-<pid>-<8hex>", app:"pixora-desktop", version, pid, addr:"127.0.0.1:<port>", token:"<64hex>", created_at_ms}`.
- **Запрос:** `{id, token, action:"now"|"execute", operation?, params?, options?}`; `options = {principal:{id,kind:"mcp",display_name?,scopes:[…]}, transaction_id?, expected_revision?, idempotency_key?, context_id?, timeout_ms?, origin:{agent?,task_id?,correlation_id?}}`.
- **Ответ:** `{id, ok:true, result:<API-envelope>|null, server_time_ms}` или `{id, ok:false, error:{code, message}}` (коды транспорта: `UNAUTHORIZED`, `INVALID_REQUEST`, `INVALID_ARGUMENT`, `LINE_TOO_LONG`, `PERMISSION_DENIED`).
- **Ошибки/лимиты:** только loopback bind; токен constant-time; principal только `mcp`, `lease:revoke` запрещён; строка запроса ≤16 МиБ, ответа ≤64 МиБ; таймауты 60 с; при обрыве `pixora-mcp` возвращает `ATTACHED_UNAVAILABLE` (`retryable:true`).
- **UI-снимок:** `snapshot.mcp_attach = {enabled, protocol, instance_id, endpoint, attach_command}`; токен в UI/логах отсутствует.

### 4.2. Recovery journal

- **Файлы:** `<dir>/<entry_id>.pixora` (снимок без preview/thumbnail, с EXTN) + `<dir>/<entry_id>.json` (sidecar: `entry_id`, `document_id`, `title`, `revision`, `modified_at_ms`, `created_at_ms`, `source_path?`, `format:"pixora"`, `bytes`).
- **Триггеры:** запись — успешный commit/undo/redo при `is_modified()`; удаление — save/close/discard или undo к сохранённому baseline; ошибки I/O не ломают редактирование.
- **Операции API:** `recovery_list {limit?}` → `{entries:[…]}`; `recovery_restore {entry_id}` → `{document_id, revision:1, recovered:true, recovery_entry_id, warnings:[…]}` (новая unsaved-вкладка, свежая история, без привязки к файлу; исходный файл не перезаписывается); `recovery_discard {entry_id}` → `{discarded:true, entry_id}`; невалидный id → `INVALID_ARGUMENT` (`[A-Za-z0-9_-]{1,128}`), отсутствующая запись/выключенный журнал → `NOT_FOUND`.
- **Web-endpoints Desktop:** `recovery/list`, `recovery/restore`, `recovery/discard`; `snapshot.recovery` — массив записей; UI: кнопка Help в меню открывает диалог Recovery («Восстановление»).

### 4.3. CLI и окружение

| Команда | Новое в P9 |
|---|---|
| `pixora-desktop` | `--no-mcp-attach`, `--recovery-dir <dir>`; env `PIXORA_RECOVERY_DIR`, `PIXORA_DESKTOP_INSTANCE_DIR`; stdout: URL + строка `Pixora Desktop MCP attach: pixora-mcp --attach <instance_id>` |
| `pixora-mcp` | `--attach <instance-id\|auto\|discovery.json>` / `--instance <...>`; конфликт с `--headless`/`--workspace`; env `PIXORA_DESKTOP_INSTANCE_DIR`; `server_started` с `attached=true`/`instance_id` |

---

## 5. Отклонения и остаточные ограничения

1. **Attached RPC — loopback TCP JSON-lines, не named pipe/UDS.** Кроссплатформенность без внешних крейтов и `unsafe`; безопасность — loopback-only bind + per-run токен + discovery-файл. Семантика общего AppHost (state, lease, события, restart MCP без потери транзакций) сохранена. Токен лежит в пользовательском temp-каталоге; stale-файл после аварийного завершения безвреден (`auto` пропускает недоступные экземпляры).
2. **Recovery journal — один последний снимок на документ, без WAL/поколений и троттлинга.** Достаточно для восстановления последнего незакоммиченного в файл состояния; на больших документах и частых коммитах запись снимка добавляет задержку; каталог журнала принадлежит одному AppHost; восстановленный документ не наследует исходный `source_path`.
3. **Нет реального LZ77/fixed-Huffman DEFLATE-кодера:** `.pixora`/PNG остаются на stored-блоках (файлы крупнее; оптимизация размера B2/B13 — post-1.0); PNG без 16-bit/Adam7; GIF только экспорт.
4. **Нативное GPU-окно/OWL-тулкит и автоматизированный браузерный E2E:** Desktop — in-process контроллер + loopback web-shell; UI-часть проверяется handler/TCP/CLI/SPA-контрактом, golden Canvas и ручным E2E Desktop+MCP; браузерный smoke не автоматизирован.
5. **Нет подписи и ОС-инсталлятора:** поставляется переносимый unsigned-бандл со скриптами сборки и `SHA256SUMS.txt`.
6. **Нет централизованного rate limit для нескольких attached MCP-клиентов:** действуют per-instance лимиты адаптера и API-политика; RPC-эндпоинт ограничен локальным контуром и токеном.
7. **Ограничения P6/P7 сохраняются:** legacy MCP `2025-11-25` выключен; Streamable HTTP — request-scoped SSE, однопоточный; фоновые Tasks для файловых экспортов не создаются; условные подтверждения по аргументам; документы/история/артефакты in-memory (переносится только `.pixora` и recovery journal); импорт/экспорт синхронные; ASE tilemap-слои ограничены; `export_png(indexed)` при неточном композите → `UNSUPPORTED_COLOR_MODE`.
8. **Оптимизации B1–B17:** в P9 выполнены B10 (композитор Canvas) и B16 (`tools/list`); остальные пункты списка из `18_PERFORMANCE_ARCHITECTURE.md` либо уже были закрыты в P1–P8, либо относятся к пост-1.0 (реальный DEFLATE, параллельная/потоковая сборка форматов, `GroupTileCache`, PNG/превью-оптимизации и т.п.).
9. **Мелкие ограничения P8 сохраняются:** эвристика инкрементального reducer по `dirty`; минимальная виртуализация списков; штатные IME/drag-and-drop браузера.

---

## 6. Проверки и результаты

### 6.1. Обязательные проверки (20.12.2026)

| Проверка | Результат |
|---|---|
| `cargo fmt --all -- --check` | ✅ без расхождений |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | ✅ без предупреждений |
| `cargo test --workspace --all-targets --locked` | ✅ **432 passed, 0 failed, 9 ignored** (61 test-бинарь/сьют; до P9 — 419/0/9; +13 новых P9-тестов) |
| `pixora-archtests` | ✅ **11/11** |
| `cargo doc --workspace --no-deps --locked` | ✅ без ошибок |
| `scripts/check.ps1` | ✅ **All checks passed** |

Новые P9-тесты: `p9_acceptance` 6, `p9_recovery` 2, `p9_soak` 1, `p9_attached` 1, `p9_hardening` 1, `p9_attached_rpc` 1, `p9_recovery_ui` 1 — всего 13; ignored (9) — ручные бенчмарки P1–P8, включая `p8_benchmarks`.

### 6.2. Бенчмарки (ignored, ручной прогон)

- `cargo test -p pixora-desktop --test p8_benchmarks -- --ignored --nocapture`: 6 замеров B10/B12 пройдены; числа — в §1.4.
- `cargo test -p pixora-mcp --test p7_benchmarks -- --ignored --nocapture` и остальные ignored-бенчмарки P1–P8 остались рабочими (код каталога/транспорта не ломался; B16-кэш не меняет формат ответов).

### 6.3. Packaging smoke

```powershell
.\scripts\package.ps1
```

- Release-сборка `pixora-desktop`/`pixora-mcp` (`--locked`) прошла; версии бинарей совпали (`0.1.0`).
- Бандл: `dist/pixora-0.1.0-windows-amd64/` — `pixora-desktop.exe`, `pixora-mcp.exe`, `README.md`, `P8_USER_GUIDE.md`, `P9_RELEASE_GUIDE.md`, `P9_CORE_REPORT.md`, `IADR-0010-p9-integration-hardening-release.md`, `SHA256SUMS.txt`.
- Smoke упакованных бинарей: `pixora-desktop --version` → `pixora-desktop 0.1.0`, `pixora-mcp --version` → `pixora-mcp 0.1.0`; `SHA256SUMS.txt` сгенерирован для всех файлов бандла.

### 6.4. Ручной E2E attached-режима (реальные процессы)

Сценарий: `pixora-desktop --workspace <ws> --port 0 --token <ui> --log-level error` + `pixora-mcp --transport stdio --attach auto --profile artist --log-level error` (изолированные `PIXORA_DESKTOP_INSTANCE_DIR`/workspace в temp).

1. Desktop напечатал URL и строку `Pixora Desktop MCP attach: pixora-mcp --attach desktop-<pid>-<hex>`; MCP подключился к `auto`, `server/discover` → `pixora-mcp` / `2026-07-28`.
2. Агент: `create_document` (16×16 RGBA) → документ появился в Desktop; `begin_transaction` → `draw_pixel` в транзакции.
3. Desktop `/api/state` видит lease `holder.kind="mcp"` с тем же `transaction_id` и `title="Attached E2E"`; команда `tool.pencil` disabled с причиной `WRITE_LEASE_HELD`.
4. Takeover через Desktop `/api/ai/takeover`: `revoked=true`, lease очищен; commit агента отклонён с `LEASE_REVOKED` (`isError=true`).
5. Агент начинает новую транзакцию, рисует и коммитит: `committed=true`, `revision=2`; Desktop после poll видит ту же ревизию и `lease=null`.
6. `snapshot.mcp_attach` содержит `instance_id` и `attach_command`, UI-токен в snapshot отсутствует; `save_document` агента создаёт `attached-e2e.pixora` в workspace root Desktop.
7. MCP завершился с exit 0 после закрытия stdin; Desktop остановлен принудительно (exit 1), discovery-файл удаляется при штатном `Drop` (в тесте `p9_attached_rpc`).

### 6.5. Ограничения среды проверки

- Прогоны выполнялись на Windows (PowerShell) в debug-профиле; POSIX-скрипт `scripts/package.sh` и POSIX-ветки CI не запускались локально (эквивалент проверяется CI-матрицей). `cargo test`/`clippy`/`doc` — без сетевых обращений, все зависимости workspace-локальные.

---

## 7. Ссылки и статус 1.0

- План: [`P9_PLAN.md`](P9_PLAN.md)
- Решения и отклонения: [`adr/IADR-0010-p9-integration-hardening-release.md`](adr/IADR-0010-p9-integration-hardening-release.md)
- Матрица приёмки: [`P9_ACCEPTANCE_MATRIX.md`](P9_ACCEPTANCE_MATRIX.md)
- Руководство по поставке и MCP: [`P9_RELEASE_GUIDE.md`](P9_RELEASE_GUIDE.md)
- Руководство пользователя Desktop: [`P8_USER_GUIDE.md`](P8_USER_GUIDE.md)
- Предыдущие этапы: [`P8_CORE_REPORT.md`](P8_CORE_REPORT.md), [`P7_CORE_REPORT.md`](P7_CORE_REPORT.md), … [`P0_FOUNDATION_REPORT.md`](P0_FOUNDATION_REPORT.md)

**Итог:** этап P9 завершён, все этапы дорожной карты P0–P9 закрыты — **Pixora 1.0** собрана, проверена (432 passed / 0 failed / 9 ignored, archtests 11/11, fmt/clippy/doc/`scripts/check.ps1` зелёные), упакована в переносимый бандл с контрольными суммами и задокументирована. Остаточные ограничения (stored-DEFLATE, unsigned-бандл без инсталлятора, loopback web-shell и отсутствие браузерного E2E, ограничения P6/P7, один снимок recovery-журнала) зафиксированы в §5 и `IADR-0010` и не блокируют релиз 1.0.
