# План этапа P9 — Integration · Hardening · Release

- **Дата:** 20.12.2026
- **Статус:** завершён (задачи P9-01…P9-08 закрыты; отчёт — [`P9_CORE_REPORT.md`](P9_CORE_REPORT.md))
- **Основание:** [`../Architecture/21_DEVELOPMENT_ROADMAP.md`](../Architecture/21_DEVELOPMENT_ROADMAP.md) (§P9), `01_SYSTEM_DESIGN.md`, `12_APPLICATION_API.md`, `13_MCP_ARCHITECTURE.md`, `16_MCP_SECURITY.md`, `17_UI_ARCHITECTURE.md`, `19_TESTING_ARCHITECTURE.md` (§8–9), `18_PERFORMANCE_ARCHITECTURE.md`
- **Предусловие:** P8 завершён (см. [`P8_CORE_REPORT.md`](P8_CORE_REPORT.md))
- **Итог:** фактические контракты, отклонения и остаточные ограничения — в [`P9_CORE_REPORT.md`](P9_CORE_REPORT.md) и [`IADR-0010`](adr/IADR-0010-p9-integration-hardening-release.md); матрица приёмки S01–S28 — [`P9_ACCEPTANCE_MATRIX.md`](P9_ACCEPTANCE_MATRIX.md); руководство по поставке/MCP-подключению — [`P9_RELEASE_GUIDE.md`](P9_RELEASE_GUIDE.md).

---

## 1. Цель и границы этапа

**Цель:** интегрировать Desktop UI и MCP в один живой AppHost (attached-режим), закрыть ключевые ограничения P7/P8 (встроенный MCP endpoint, recovery journal), зафиксировать приёмку S01–S28, выполнить hardening/soak/security-проверки, оптимизации B10/B16, собрать переносимый релизный бандл и синхронизировать документацию с фактической реализацией.

**Входит в P9:**

- **Attached AppHost RPC (Desktop ↔ MCP):** loopback-only JSON-lines TCP endpoint в `pixora-desktop`, discovery-файл с per-run токеном, `pixora-mcp --attach <instance-id|auto|discovery.json>` / `--instance` с абстракцией backend `Local(PixoraApp) | Attached(AttachedClient)`; общий `PixoraApp` для UI и MCP (lease/события/AI Activity/takeover видны обеим сторонам); principal только `mcp`, запрет `lease:revoke`, constant-time токен; настройки UI показывают instance id/команду подключения.
- **Crash-recovery journal:** `PixoraApp::enable_recovery_journal(dir)`; атомарный `.pixora`-снимок + JSON sidecar на каждый изменённый commit/undo/redo; очистка при save/close/undo к сохранённому; операции `recovery_list`/`recovery_restore`/`recovery_discard`; восстановление в новую unsaved-вкладку (`mark_unsaved`, свежая история); диалог Recovery в SPA с Restore/Discard; CLI `--recovery-dir` / `PIXORA_RECOVERY_DIR` (по умолчанию `<temp>/pixora-desktop/recovery`).
- **Приёмка S01–S28:** матрица покрытия всех 28 сценариев (новые e2e-тесты + существующие P3–P8 наборы), новые `p9_acceptance.rs` (S01, S02, S06, S22, S25, S26), `p9_recovery.rs`, `p9_attached.rs`, `p9_attached_rpc.rs`, `p9_recovery_ui.rs`.
- **Hardening/soak/security:** детерминированный soak истории (350 случайных draw/undo/redo против эталонной модели + save/reopen), кэш сериализованных страниц `tools/list` (B16), проверки attached RPC (токен, spoofing principal, escalation `lease:revoke`, malformed, discovery validation), сохранение всех security-наборов P4/P7; attached E2E (реальные процессы Desktop+MCP, staging, takeover, `LEASE_REVOKED`, commit, save).
- **Производительность:** оптимизация `compose_viewport` (предвычисление колонок/строк nearest-neighbor на тайл, быстрый путь opaque source-over) — ускорение B10 ~22–25% в debug; B16-кэш `tools/list`; фиксация smoke-чисел B10/B12 (P8-бенчмарк) и остаточных ограничений (stored DEFLATE).
- **Поставка:** `scripts/package.ps1` и `scripts/package.sh` — release-сборка `pixora-desktop`/`pixora-mcp`, переносимый бандл с README/руководствами/отчётом/IADR и `SHA256SUMS.txt`, smoke-проверка `--version`; release notes, migration notes, известные ограничения, инструкция по MCP-подключению (stdio/HTTP/attached).

**Не входит / остаётся ограничением (зафиксировано в `P9_CORE_REPORT.md` §5 и IADR-0010):**

- нативное GPU-окно/OWL-тулкит (Desktop остаётся in-process контроллером + loopback web-shell; браузерный E2E smoke не автоматизирован);
- подписанные ОС-инсталляторы/код-подпись (в zero-dependency dev-окружении поставляется переносимый unsigned-бандл; политика подписи — на стороне релизного пайплайна);
- legacy-слой MCP `2025-11-25`, долгоживущие HTTP SSE и параллельные соединения, фоновые file-export Tasks — ограничения P7 сохраняются;
- реальный LZ77/fixed-Huffman DEFLATE-кодер (`.pixora`/PNG остаются stored-DEFLATE; оптимизация размера B2/B13 — post-1.0);
- централизованный rate limit между несколькими attached MCP-клиентами (лимитеры остаются per-instance адаптера + API-политика).

---

## 2. Задачи

### P9-01. Attached AppHost RPC и `pixora-mcp --attach`

- `crates/pixora-desktop/src/attached_rpc.rs`: `AttachedHost` (accept loop, nonblocking poll, cleanup discovery file on drop), discovery JSON (`pixora-attach/1`: instance_id, app, version, pid, loopback addr, token, created_at_ms) в `<temp>/pixora-desktop/instances` или `PIXORA_DESKTOP_INSTANCE_DIR`; loopback TCP JSON-lines `{id, token, action:"now"|"execute", operation, params, options}`; principal только `mcp`, запрет `lease:revoke`, лимит строки 16 МиБ, таймауты 60 с, constant-time токен.
- `WebServer::bind_with_options`/`bind_loopback_with_attached` + `attached_info()`; `DesktopApp::set_mcp_attach_info` → snapshot `mcp_attach {enabled, protocol, instance_id, endpoint, attach_command}` (без токена).
- `crates/pixora-mcp/src/attached.rs`: `AttachedClient`/`AttachedInstance`, discovery resolution (`auto`/`latest`, id, path), handshake `now`, сериализация `CallOptions`, `execute`, loopback-only проверка, ошибка `ATTACHED_UNAVAILABLE` при обрыве; CLI `--attach`/`--instance`, конфликты с `--headless`/`--workspace`, лог `server_started` с `attached=true`/`instance_id` без токена.
- `McpServer` backend abstraction (`ApiBackend::Local | Attached`), `attached_with_logger`/`attached_with_secret_and_logger`, `is_attached`; archtest: `std::net`/`std::fs` разрешены в `pixora-mcp/src/attached.rs` (плюс `std::net` в `http.rs`), остальные запреты сохранены.
- Desktop CLI: attached RPC включён по умолчанию (`--no-mcp-attach` отключает), вторая строка stdout `Pixora Desktop MCP attach: pixora-mcp --attach <instance_id>`; SPA Settings показывает Attached AppHost instance id/endpoint/команду.

### P9-02. Crash-recovery journal

- `pixora-core`: `HistoryEngine::mark_unsaved()` — сброс saved-baseline (entry_id/state_hash = None, lost=true).
- `crates/pixora-app/src/recovery.rs`: sidecar/snapshot имена `<doc_id>.json`/`<doc_id>.pixora`, атомарная запись temp+rename, hooks `after_mutation` (commit/undo/redo) и `on_saved_or_closed` (save/close/discard/clean undo), `recovery_list` (limit, сортировка по modified_at), `recovery_restore` (чтение/валидация entry_id, `read_pixora`, `remap_and_publish`, очистка source-привязки, `mark_unsaved`, новая запись под новым doc id), `recovery_discard`, очистка `.tmp`; регистрация операций в dispatch/capabilities.
- Hooks в `run_auto_mutation`/`commit_transaction_internal`/`undo_redo`/`save_document_internal`/`close_document`; `PixoraApp::enable_recovery_journal`/`recovery_journal_dir`/`disable_recovery_journal`.
- Desktop: `DesktopApp::enable_recovery_journal`/`recovery_enabled`/`recovery_list`/`recovery_restore`/`recovery_discard`, кэш записей в snapshot (`recovery`), web endpoints `recovery/list|restore|discard`, SPA-диалог Recovery (список с Restore/Discard), CLI `--recovery-dir`/`PIXORA_RECOVERY_DIR`.

### P9-03. Приёмка S01–S28

- `crates/pixora-app/tests/p9_acceptance.rs`: S01 (draw/layers/undo/redo/save/reopen — совпадение рендера, чистая история), S02 (60+ операций в AI-транзакции, staged preview, одна ревизия/одна Undo AI-запись с `origin.kind=mcp`/`task_id`, один undo отменяет всё), S06 (savedState/edit/undo/selection-only/saved_revision), S22 (изоляция читатель/владелец/чужой `TRANSACTION_NOT_OWNER`/commit), S25 (пагинация истории, ветвление, явный redo по direct-child id, устаревший курсор → `CONFLICT`), S26 (удаление кадра сужает тег, Undo восстанавливает, `LAST_FRAME`).
- `Documentation/Implementation/P9_ACCEPTANCE_MATRIX.md`: таблица S01–S28 → конкретные тесты/наборы (новые P9 + P2–P8), статус покрытия.

### P9-04. Hardening, soak, security

- `crates/pixora-app/tests/p9_soak.rs`: 350 детерминированных шагов draw/undo/redo против эталонной модели (пиксели, история, состояния can_undo/can_redo), финальный undo-all/redo-all и save/reopen.
- `crates/pixora-mcp/tests/p9_hardening.rs`: кэш `tools/list` (идентичные страницы и cursor-страницы, отклонение битых курсоров, отсутствие порчи кэша).
- `crates/pixora-mcp/tests/p9_attached.rs`: discovery validation (loopback, отсутствие файла, протокол), реальный процесс `pixora-mcp --attach <discovery.json>` с mock AppHost, проверка principal/scopes/origin/transaction_id и всех forwarded-операций.
- `crates/pixora-desktop/tests/p9_attached_rpc.rs`: discovery-файл, handshake `now`, общий state Desktop UI после attached-изменений, запрет UI-spoofing/`lease:revoke`, удаление discovery при drop, отсутствие токена в snapshot.
- `crates/pixora-desktop/tests/p9_recovery_ui.rs` + `pixora-app/tests/p9_recovery.rs`: journal write/list/restore/discard, очистка при save/undo/close, рестарт AppHost, невалидные id (`../`), восстановление пикселей и unsaved-состояния.
- Ручной E2E (реальные процессы `pixora-desktop` + `pixora-mcp --attach auto`): создание документа, staging, баннер lease/`WRITE_LEASE_HELD` в UI, takeover через web API, `LEASE_REVOKED` для агента, новый commit, shared revision, save в workspace root.

### P9-05. Производительность

- `compose_viewport`: предвычисление nearest-neighbor колонок/строк на тайл, прямой доступ к RGBA без повторных проверок границ, быстрый путь source-over для alpha=255; golden-пиксели не изменились.
- `McpServer::tools_list_cache`: кэш страниц `tools/list` по `(scope_hash, cursor)`.
- Повторный прогон `p8_benchmarks -- --ignored --nocapture` для фиксации B10/B12 после оптимизации.

### P9-06. Поставка и руководства

- `scripts/package.ps1`, `scripts/package.sh`: `cargo build --release --locked -p pixora-desktop -p pixora-mcp`, сборка `dist/pixora-<version>-<os>-<arch>/` с бинарями, README, P8_USER_GUIDE, P9_RELEASE_GUIDE, P9_CORE_REPORT, IADR-0010, `SHA256SUMS.txt`, smoke-проверка `--version`.
- `P9_RELEASE_GUIDE.md`: запуск/поставка, MCP-подключение (headless stdio, HTTP, attached Desktop, discovery/токен), recovery, migration notes (совместимость `.pixora`/API/MCP), известные ограничения.
- Обновить `P8_USER_GUIDE.md` (attached MCP, recovery, новые CLI-флаги).

### P9-07. Документация P9

- `P9_PLAN.md`, `P9_CORE_REPORT.md`, `adr/IADR-0010-p9-integration-hardening-release.md`, `P9_ACCEPTANCE_MATRIX.md`, `P9_RELEASE_GUIDE.md`; обновления `Documentation/Implementation/README.md` и корневого `README.md`.

### P9-08. Финальные проверки

- `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --all-targets --locked`, `cargo doc --workspace --no-deps --locked`, `scripts/check.ps1`; ручные прогоны ignored-бенчмарков и packaging smoke.

---

## 3. DoD P9 (фактическое закрытие)

1. **Attached MCP ↔ Desktop:** реальный процесс `pixora-mcp --attach auto` работает с запущенным `pixora-desktop`, делит документы/lease/события; takeover UI → `LEASE_REVOKED`; discovery-файл и токен защищены; закрыто (`p9_attached`, `p9_attached_rpc`, ручной E2E).
2. **Recovery journal:** снимки на commit/undo/redo, очистка при save/close/clean-undo, список/восстановление/удаление, восстановление после рестарта AppHost в unsaved-вкладку, UI-диалог; закрыто (`p9_recovery`, `p9_recovery_ui`).
3. **Приёмка S01–S28:** матрица покрытия заполнена, новые e2e S01/S02/S06/S22/S25/S26 зелёные; остальные сценарии покрыты существующими наборами P2–P8 (см. матрицу).
4. **Soak/security/hardening:** детерминированный soak 350 шагов зелёный; кэш `tools/list` и attached-защиты протестированы; security-наборы P4/P7/P8 зелёные.
5. **Производительность:** B10 compose/pan/zoom ускорены ~22–25% в debug; B16-кэш добавлен; числа зафиксированы в отчёте §6; остаточные ограничения (stored DEFLATE) задокументированы.
6. **Поставка:** release-бандл собирается скриптом, содержит бинари/документы/checksums и проходит smoke `--version`.
7. **Документация:** план, отчёт, IADR-0010, матрица, release guide, обновлённые README и P8 user guide.
8. **Проверки:** fmt/clippy/tests/docs/`scripts/check.ps1` зелёные; archtests 11/11.

---

## 4. Риски и меры

| Риск | Влияние | Мера |
|---|---|---|
| Impersonation UI principal через attached RPC | Обход lease/takeover | RPC принимает только `kind="mcp"`, `lease:revoke` запрещён, токен constant-time, loopback bind; тесты spoofing/escalation |
| Утечка токена attached/web | Доступ к локальному API | Токены только в discovery-файле/URL fragment; `mcp_attach` snapshot и логи без токена; тесты отсутствия токена в ответах |
| Повреждённый/поддельный recovery entry | Path traversal/чтение чужих файлов | `entry_id` только `[A-Za-z0-9_-]`, файлы строго в journal-каталоге, `.tmp` очистка, `read_pixora` валидация; тест `../../etc/passwd` |
| Разрастание журнала/замедление commits | Диск/латентность | Снимок только для modified-документов; удаление при save/close/clean-undo; 16×16 soak и recovery-тесты; для больших документов — оптимизация в P9+ |
| Расхождение B10 из-за оптимизации композитора | Визуальные регрессии | Golden PNG `p8_canvas_*` и `p8_canvas.rs` проверяют точные пиксели; оптимизация только предвычисление/эквивалентный fast-path |
| Неполная приёмка S01–S28 | Скрытые дефекты | Матрица с явным маппингом на конкретные тесты + новые e2e для ключевых сценариев; ручной E2E Desktop+MCP |
| Release-бандл без подписи | Доверие ОС | Явно задокументировано как переносимый unsigned dev/release bundle; подпись/инсталлятор — политика внешнего релизного пайплайна |

---

## 5. Ссылки

- Отчёт: [`P9_CORE_REPORT.md`](P9_CORE_REPORT.md)
- Решения: [`adr/IADR-0010-p9-integration-hardening-release.md`](adr/IADR-0010-p9-integration-hardening-release.md)
- Матрица приёмки: [`P9_ACCEPTANCE_MATRIX.md`](P9_ACCEPTANCE_MATRIX.md)
- Руководство по поставке и MCP: [`P9_RELEASE_GUIDE.md`](P9_RELEASE_GUIDE.md)
- Предыдущий этап: [`P8_CORE_REPORT.md`](P8_CORE_REPORT.md), [`IADR-0009`](adr/IADR-0009-p8-desktop-ui-decisions.md)
