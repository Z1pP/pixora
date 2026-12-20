# IADR-0010 — Решения P9: attached AppHost RPC, crash-recovery journal, hardening и поставка

- **Статус:** Accepted (20.12.2026)
- **Этап:** P9 — Integration · Hardening · Release
- **Основание:** `Documentation/Architecture/21_DEVELOPMENT_ROADMAP.md` (§P9), `01_SYSTEM_DESIGN.md`, `12_APPLICATION_API.md`, `13_MCP_ARCHITECTURE.md`, `16_MCP_SECURITY.md`, `19_TESTING_ARCHITECTURE.md`
- **Связанные решения:** [IADR-0008](IADR-0008-p7-full-mcp-decisions.md) (MCP/attached-ограничения), [IADR-0009](IADR-0009-p8-desktop-ui-decisions.md) (Desktop UI, `include_staged`, ограничения P8)

## 1. Контекст

После P8 оставались ключевые разрывы интеграции и надёжности:
- `pixora-mcp` работал только с собственным headless `PixoraApp`; `--attach`/`--instance` возвращали ошибку, а Desktop не публиковал AppHost endpoint. Связка Desktop ↔ MCP была возможна только через файл.
- Recovery-журнал на диске отсутствовал (`recovery_entries` всегда пуст).
- P9 требует приёмку S01–S28, hardening/soak/security, оптимизации B1–B17, упаковку и релизные руководства.

Ограничения сохраняются: нулевые внешние зависимости, `#![forbid(unsafe_code)]`, `pixora-core` без зависимостей и сетевых API, `pixora-app` без `std::net`, `pixora-mcp` без `pixora-core`/`std::fs` (кроме разрешённых transport-модулей), `pixora-desktop` только `pixora-app` + `pixora-observability` (dev — `pixora-testkit`), без `pixora-core`/`pixora-mcp`/`std::process::Command` в `src`.

## 2. Решения

### 2.1. Attached AppHost: loopback JSON-lines RPC + discovery-файл

- **Desktop публикует локальный AppHost RPC endpoint** (`crates/pixora-desktop/src/attached_rpc.rs`) на `127.0.0.1:0` (только loopback). Формат — newline-delimited JSON поверх TCP; соединение обрабатывает отдельный поток на клиента, accept-loop неблокирующий с проверкой `AtomicBool` остановки и join при `Drop`.
- **Discovery-файл:** `<temp>/pixora-desktop/instances/<instance_id>.json` (override `PIXORA_DESKTOP_INSTANCE_DIR`), атомарная запись temp+rename, удаление при `Drop`. Поля: `protocol:"pixora-attach/1"`, `instance_id:"desktop-<pid>-<8hex>"`, `app`, `version`, `pid`, `addr`, `token` (отдельный 64-hex per-run токен, не совпадающий с web-токеном), `created_at_ms`. Удалённый при аварийном завершении файл безвреден: `auto` перебирает кандидатов и пропускает недоступные.
- **Протокол запроса:** `{id, token, action:"now"|"execute", operation?, params?, options?}`. `options` повторяет `CallOptions`: `principal{id,kind,display_name,scopes}`, `transaction_id`, `expected_revision`, `idempotency_key`, `context_id`, `origin{agent,task_id,correlation_id}`, `timeout_ms`. Ответ: `{id, ok:true, result:<API envelope>, server_time_ms}` либо `{id, ok:false, error:{code,message}}`.
- **Безопасность RPC:** токен обязателен на каждый запрос, сравнение constant-time; принимается только `principal.kind == "mcp"` (`ui`/`system` → `PERMISSION_DENIED` с закрытием соединения); scope `lease:revoke` запрещён; ID principal ограничен; лимит строки запроса 16 МиБ; таймауты сокета 60 с; discovery-файл принимается только с loopback-адресом и токеном ≥32 символов; токен никогда не возвращается в UI-snapshot/логах (в `mcp_attach` только `instance_id`, `endpoint`, `attach_command`).
- **Интеграция с Desktop:** `WebServer::bind_with_options(..., enable_attach, instance_dir)` / `bind_loopback_with_attached(...)` поднимает `AttachedHost` над тем же `Arc<Mutex<DesktopApp>>`, что и web-shell; `DesktopApp::set_mcp_attach_info` кладёт безопасные метаданные в snapshot (`mcp_attach`). CLI `pixora-desktop` включает attached RPC по умолчанию (`--no-mcp-attach` отключает) и печатает вторую строку stdout `Pixora Desktop MCP attach: pixora-mcp --attach <instance_id>`.
- **MCP-клиент attached-режима** (`crates/pixora-mcp/src/attached.rs`): `AttachedClient::connect(reference)` поддерживает `auto`/`latest` (новейший опубликованный экземпляр), путь к discovery JSON, instance id или имя файла в каталоге; проверяет loopback; делает handshake `now` (валидация токена + часы хоста); `now_ms()` и `execute()` сериализуют `CallOptions`; при обрыве возвращает API-envelope с `code:"ATTACHED_UNAVAILABLE"`, `retryable:true` (stateless переподключение нового процесса MCP работает, потому что состояние/транзакции живут в Desktop AppHost). `McpServer` получил backend `ApiBackend::Local(PixoraApp) | Attached(AttachedClient)`; `new`/`with_secret*` остались локальными, добавлены `attached_with_logger`/`attached_with_secret_and_logger`/`is_attached`; `app()`/`app_mut()` для attached паникуют (локального приложения нет).
- **CLI MCP:** `--attach <instance>` и алиас `--instance <instance>`; комбинации с `--workspace` и `--headless` отклоняются (workspace roots принадлежат Desktop); в `server_started` логируются `attached=true` и `instance_id` без токена. P4-тест CLI обновлён под новую семантику.
- **Archtest-исключения:** `std::net` разрешён в `pixora-mcp/src/http.rs` и `pixora-mcp/src/attached.rs`; `std::fs` — только в `attached.rs` (чтение discovery-файла); запреты `pixora_core`/`pixora_desktop`/`pixora_cli`/`pixora_testkit`/`std::process::Command` и границы зависимостей крейтов сохранены. Для `pixora-desktop/src` по-прежнему запрещены `pixora_core`, `pixora_mcp`, `pixora_testkit`, `std::process::Command`.

### 2.2. Crash-recovery journal в `pixora-app`

- **Включение:** `PixoraApp::enable_recovery_journal(dir)` (создаёт каталог, чистит `.tmp`, сохраняет `Option<RecoveryJournal>`); `recovery_journal_dir()`, `disable_recovery_journal()`. В `DesktopApp::from_app` журнал по умолчанию выключен (embedded/tests), `DesktopApp::enable_recovery_journal(dir)` включает и загружает записи; CLI `pixora-desktop` включает по умолчанию в `<temp>/pixora-desktop/recovery` (`--recovery-dir` / `PIXORA_RECOVERY_DIR` переопределяют).
- **Файлы записи:** `<entry_id>.pixora` (снимок `write_pixora` без preview/thumbnail, с EXTN) и `<entry_id>.json` (sidecar: `entry_id`, `document_id`, `title`, `revision`, `modified_at_ms`, `created_at_ms`, `source_path?`, `format:"pixora"`, `bytes`). Запись атомарная: temp-файл + rename (с fallback remove+rename на Windows).
- **Хуки:** после успешного commit в `run_auto_mutation`/`commit_transaction_internal` (не `no_change`) и после `undo`/`redo` вызывается `recovery::after_mutation`: если документ `is_modified()`, пишется/обновляется снимок; если нет (undo к сохранённому) — запись удаляется. `save_document_internal` и `close_document` (включая `discard` и `save=true`) вызывают `on_saved_or_closed` и удаляют запись. Ошибки журнала не ломают редактирование (best-effort).
- **Операции API:** `recovery_list` (scope `documents:read`, `limit` 1..=max_page_size, сортировка по `modified_at_ms` убыв., только валидные sidecar+snapshot), `recovery_restore` (scope `documents:create`+`read`; проверка `entry_id` `[A-Za-z0-9_-]{1,128}`; `read_pixora`; `remap_and_publish` в новый документ; очистка `source_path`/`source_format`/`disk_state`/`saved_revision`; `HistoryEngine::mark_unsaved()`; удаление старой записи; новая запись под новым `document_id`; результат `{document_id, revision:1, recovered:true, recovery_entry_id, warnings:[RECOVERY_JOURNAL_RESTORED], ...}`), `recovery_discard` (scope `documents:write`; удаление файлов, `NOT_FOUND` если нет). `HistoryEngine::mark_unsaved()` — новый публичный метод ядра (сохраняет текущее состояние, сбрасывает saved-baseline, `lost:true`).
- **UI:** `DesktopApp` кэширует записи (`recovery` в snapshot) и обновляет их при `enable_recovery_journal`, `poll` (если журнал включён), `recovery_list`/`recovery_restore`/`recovery_discard`; web endpoints `recovery/list`, `recovery/restore`, `recovery/discard`; SPA-диалог Recovery показывает список (title/rev/bytes/source) с кнопками Restore/Discard или локализованное сообщение о пустом журнале.
- **Ограничения:** журнал хранит только последний снимок на документ (без WAL/нескольких поколений); восстановленный документ не привязан к исходному файлу (сохраняется через Save As); одновременная работа двух процессов с одним journal-каталогом не поддерживается (каталог принадлежит одному AppHost).

### 2.3. Производительность и hardening

- **B10:** `compose_viewport` предвычисляет для каждого видимого тайла отображение screen-колонок/строк в локальные координаты (nearest-neighbor) один раз на тайл, читает RGBA напрямую и использует быстрый путь source-over для alpha=255; семантика/blending сохранены (golden PNG совпадают). В debug-профиле compose 512×512 с оверлеями ускорился ~22% (37.8→29.6 мс), cached pan/zoom `render_canvas` 256 — ~13–26%.
- **B16:** `McpServer` кэширует результат `tools/list` по ключу `(scope_hash, cursor)`; повторные запросы возвращают идентичные страницы без повторной сериализации схем; ошибки курсора не кэшируются.
- **Soak/acceptance:** добавлены детерминированный soak истории (350 шагов draw/undo/redo против эталонной модели + save/reopen), e2e-тесты S01/S02/S06/S22/S25/S26, recovery/attached тесты; матрица S01–S28 (`P9_ACCEPTANCE_MATRIX.md`) связывает каждый сценарий с конкретными тестами.
- **Остаточные ограничения производительности:** `.pixora`/PNG по-прежнему используют stored-DEFLATE-блоки (реальный LZ77/fixed-Huffman кодер не реализован в P9 — задача post-1.0); CPU-компоновка/PNG в debug-профиле остаются десятками мс на кадр; `tools/list` кэш локален для экземпляра сервера.

### 2.4. Поставка, миграции и документация

- **Скрипты поставки:** `scripts/package.ps1` и `scripts/package.sh` собирают release-бинари `pixora-desktop` и `pixora-mcp` (`--locked`), формируют `dist/pixora-<version>-<os>-<arch>/` с бинарями, `README.md`, `P8_USER_GUIDE.md`, `P9_RELEASE_GUIDE.md`, `P9_CORE_REPORT.md`, `IADR-0010...`, `SHA256SUMS.txt`, проверяют `--version` упакованных бинарей. Бандл переносимый, **unsigned** (подпись/ОС-инсталлятор — политика внешнего релизного пайплайна; в окружении без внешних зависимостей не реализуется).
- **Руководства:** `P9_RELEASE_GUIDE.md` (запуск, MCP stdio/HTTP/attached, recovery, migration notes, известные ограничения, packaging), обновлённый `P8_USER_GUIDE.md`.
- **Migration notes:** формат `.pixora` (documentFormat 1) и контракт Application API/MCP `2026-07-28` не менялись; новые операции `recovery_*` и параметр `include_staged` (P8) добавочные; MCP-каталог 59 инструментов и docs-as-code неизменны; `--attach`/`--instance` теперь валидный режим вместо ошибки; `--headless` + `--attach` и `--workspace` + `--attach` отклоняются. Откат на P8-бинарь не сможет использовать journal/attached-протокол (добавочные файлы/эндпоинты), сохранённые документы совместимы.

## 3. Отклонения от архитектуры/плана

1. **Attached RPC реализован как loopback TCP JSON-lines, а не named pipe/UDS.** Причина: кроссплатформенность без внешних крейтов и `unsafe`; безопасность обеспечивается loopback-only bind + per-run токен + discovery-файл. Семантика attached AppHost (общий state, restart MCP без потери транзакций) сохранена.
2. **Recovery journal — снимок на документ, а не WAL поколений.** Достаточно для восстановления последнего незакоммиченного в файл состояния после сбоя; WAL/несколько поколений не реализованы.
3. **Реальный DEFLATE-кодер (LZ77/fixed/dynamic Huffman) не внедрён:** сохранены stored-блоки, чтобы не менять golden-байты `.pixora`/PNG и детерминизм; оптимизация размера файлов B2/B13 остаётся post-1.0.
4. **Нативное окно/браузерный E2E остаются ограничениями P8:** Desktop UI — loopback web-shell; ручной E2E Desktop+MCP выполнен, автоматизированный браузерный smoke — нет.
5. **Централизованный rate limit для attached MCP** не добавлялся: сохраняются per-instance лимиты адаптера и API-политика; RPC-эндпоинт ограничен локальным доверенным контуром и токеном.
6. **Подпись/инсталлятор ОС** не реализованы; поставляется переносимый unsigned-бандл со скриптами сборки и checksums.

## 4. Последствия и ограничения

- Desktop и MCP теперь могут работать на одном AppHost: документы, lease, события, staged preview, takeover и задачи синхронизированы; UI settings показывает команду `pixora-mcp --attach <instance_id>`. Discovery-файл содержит токен в пользовательском temp-каталоге и удаляется при штатном завершении Desktop; при аварийном завершении остаётся безвредный stale-файл, пропускаемый `auto`-обнаружением.
- Recovery journal включён в CLI Desktop по умолчанию; для больших документов частая запись снимков может добавлять задержку к коммитам (в P9 нет троттлинга/инкрементальных снимков).
- Ограничения P6/P7 (stored DEFLATE, PNG без 16-bit/Adam7, GIF только экспорт, legacy MCP выключен, долгоживущие SSE, синхронные file-экспорт/импорт) сохраняются.
- Матрица приёмки S01–S28 и отчёт P9 фиксируют, какие сценарии покрыты новыми e2e-тестами, а какие — существующими наборами P2–P8.

## 5. Ссылки

- План и отчёт: [`P9_PLAN.md`](../P9_PLAN.md), [`P9_CORE_REPORT.md`](../P9_CORE_REPORT.md)
- Матрица приёмки: [`P9_ACCEPTANCE_MATRIX.md`](../P9_ACCEPTANCE_MATRIX.md)
- Руководство по поставке/MCP: [`P9_RELEASE_GUIDE.md`](../P9_RELEASE_GUIDE.md)
- Предыдущие решения: [`IADR-0008`](IADR-0008-p7-full-mcp-decisions.md), [`IADR-0009`](IADR-0009-p8-desktop-ui-decisions.md)
