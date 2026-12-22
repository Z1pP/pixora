# Pixora MCP Hardening — Stage 3 (Attached RPC Concurrency & Reliability)

**Дата:** 22.12.2026  
**База:** Stage 2 (`4b333d4`, ветка `feature/stage2-permission-registry-audit`)  
**Область:** Stage 3 нового ТЗ — конкурентность, ограничения ресурсов, таймауты, backpressure и устойчивость attached AppHost RPC (Desktop ↔ `pixora-mcp`).

---

## 1. Цели этапа и критерии приёмки

| # | Критерий приёмки | Реализация | Проверка |
|---|---|---|---|
| 1 | Сервер attached RPC обслуживает несколько соединений и параллельные/пайплайновые запросы без гонок и потери обновлений | Ограниченный пул воркеров (`DEFAULT_WORKER_THREADS = 8`), асинхронная диспетчеризация каждого запроса с `Arc<Mutex<TcpStream>>` на соединение (строки ответов не перемешиваются), общий `Mutex<DesktopApp>` сериализует мутации. Запросы одного соединения могут выполняться конкурентно; клиент сопоставляет ответы по `id`. Конфигурируется через `AttachedHostConfig`/`start_attached_host_with_config` | `p13_rpc_reliability::pipelined_and_parallel_requests_share_state_safely` (6 pipelined-запросов + 4 параллельных соединения × 10 мутаций, итоговая ревизия 41); `stress_and_fault_injection...` |
| 2 | Жёсткие лимиты соединений и in-flight запросов; перегрузка возвращает retryable-ошибку, а не бесконечный рост потоков/очередей | `ConnectionRegistry` с RAII `ConnectionLease` (`DEFAULT_MAX_CONNECTIONS = 32`): лишнее соединение получает немедленный `SERVER_BUSY` (`retryable=true`, `retry_after_ms=25`, `close=true`). Глобальный и per-connection in-flight счётчики через атомарные permits (`DEFAULT_MAX_IN_FLIGHT_REQUESTS = 64`, `DEFAULT_MAX_IN_FLIGHT_PER_CONNECTION = 8`): превышение → `SERVER_BUSY` (`retryable=true`, `retry_after_ms`, соединение остаётся открытым) | `p13_rpc_reliability::in_flight_limits_return_retryable_server_busy` (глобальный лимит, per-connection лимит, повторное использование соединения); `connection_limit_rejects_excess_connections_with_retryable_busy` (лимит соединений, освобождение слота RAII после закрытия peer) |
| 3 | Токен проверяется до попадания запроса в пул (pre-auth), неверная авторизация не расходует воркеры/очередь | В reader-цикле соединения выполняется constant-time `authorize_capability`; неверный токен сразу получает `UNAUTHORIZED` (`close=true`) и соединение закрывается, минуя in-flight лимиты и пул | `in_flight_limits_return_retryable_server_busy`: при полностью занятом in-flight лимите запрос с плохим токеном получает `UNAUTHORIZED`, а не `SERVER_BUSY` |
| 4 | Очередь ограничена по времени; просроченный запрос не выполняется | Дедлайн ожидания в очереди = `options.timeout_ms` (clamp 1 мс…300 с) или `max_queue_wait` (по умолчанию 30 с). Отдельный timer-поток (`monitor_loop`) проактивно извлекает просроченные задания из очереди и отвечает `REQUEST_TIMEOUT` (`retryable=true`, `retry_after_ms=25`); воркер дополнительно проверяет дедлайн перед выполнением | `p13_rpc_reliability::queue_deadline_expires_without_executing_operation` (явный `timeout_ms` и дефолтный лимит при заблокированном Desktop; `get_workspace_state` подтверждает, что документы не созданы); unit `attached_rpc::tests::queue_wait_uses_explicit_timeout_or_default` |
| 5 | Idle/slow peer и медленные чтения ограничены; сервер корректно завершает работу | Idle-таймаут (60 с по умолчанию) с poll-циклом (`READ_POLL_INTERVAL = 50 мс`): простаивающие и медленно присылающие часть строки соединения закрываются; write-таймаут (10 с) на сокете; `AttachedHost::drop` останавливает accept-loop, shutdown-ит активные сокеты, закрывает пул (очередь сбрасывается с освобождением permits), джойнит воркеры/соединения и удаляет discovery-файл | `p13_rpc_reliability::idle_slow_malformed_and_oversized_requests_are_isolated`, `stress_and_fault_injection_keep_server_healthy_and_shutdown_is_graceful` (shutdown < 2 с, discovery удалён, активный peer получает EOF) |
| 6 | Битые запросы и «сломанные» ответы изолированы; гигантский ответ не ломает протокол | Malformed JSON/UTF-8/non-object → `INVALID_REQUEST` только для своего соединения; лимит строки запроса 16 MiB (`LINE_TOO_LONG`); если сериализованный ответ больше `max_response_line_bytes` (64 MiB по умолчанию), отправляется fallback `RESPONSE_TOO_LARGE` с тем же `id` (`retryable=false`) и соединение остаётся пригодным | `p13_rpc_reliability::idle_slow_malformed_and_oversized_requests_are_isolated` (garbage/UTF-8/oversized/fallback + последующий `now`), `stress_and_fault_injection...` (fault threads параллельно с валидной нагрузкой) |
| 7 | Клиент проверяет протокол, соблюдает per-request timeout и корректно переподключается/рвёт соединение | `RequestFailure::{Transport, Timeout, Protocol, Host{code, message, retryable, retry_after_ms, close_connection}}`; проверка `id` ответа (единственное исключение — немедленный `SERVER_BUSY` с `id:null` и `close:true` от лимита соединений); per-request timeout из `options.timeout_ms` (clamp 1 мс…300 с, по умолчанию 60 с); `Transport`/`Timeout`/`Protocol`/`UNAUTHORIZED`/`close:true` drop-ят соединение и дают `ATTACHED_UNAVAILABLE` (`retryable=true`, reasons `connection_lost`/`request_timeout`/`protocol_error`); `SERVER_BUSY`/`REQUEST_TIMEOUT` возвращаются как retryable-envelope с `details.retry_after_ms` и переиспользуют живое соединение | `pixora-mcp` unit `attached::tests` (5): timeout+reconnect, id mismatch, malformed JSON, server close, busy/queue-timeout reuse + close-busy + id-less immediate busy; существующие `p9_attached` (3) |
| 8 | Архитектурные ограничения сохранены | Без новых внешних зависимостей и `unsafe`; `pixora-core`/`pixora-app`/`pixora-mcp`/`pixora-desktop` не приобрели новых связей; `pixora-mcp` остаётся тонким адаптером (`std::net`/`std::fs` только в `attached.rs`/`http.rs`); Desktop не зависит от `pixora-core`/`pixora-mcp`; клиентские unit-тесты не тянут `pixora-testkit` в `pixora-mcp/src` | `pixora-archtests` 12/12; `scripts/check.ps1` |

---

## 2. Изменения по файлам

- `crates/pixora-desktop/src/attached_rpc.rs`:
  - новые публичные константы лимитов (`DEFAULT_MAX_CONNECTIONS`, `DEFAULT_WORKER_THREADS`, `DEFAULT_MAX_IN_FLIGHT_REQUESTS`, `DEFAULT_MAX_IN_FLIGHT_PER_CONNECTION`, `DEFAULT_IDLE_TIMEOUT_MS`, `DEFAULT_WRITE_TIMEOUT_MS`, `DEFAULT_MAX_QUEUE_WAIT_MS`, `DEFAULT_MAX_RESPONSE_LINE_BYTES`), `AttachedHostConfig` (`Default`, нормализация) и `start_attached_host_with_config`; `start_attached_host`/`WebServer` используют конфигурацию по умолчанию;
  - `ConnectionRegistry`/`ConnectionLease` (RAII, shutdown всех активных сокетов при остановке), atomic permits для глобального и per-connection in-flight, bounded `VecDeque`-очередь с `Condvar`, пул воркеров + timer-поток просроченных заданий, per-connection reader с pre-auth токена и poll-циклом idle-таймаута, `read_request_line` (16 MiB limit), writer mutex, `transport_error_json` с `retryable`/`retry_after_ms`/`close`, fallback `RESPONSE_TOO_LARGE`;
  - `AttachedHost::drop` — graceful shutdown с join accept/connection/worker/monitor потоков и reap завершённых connection-handle'ов в accept-loop;
  - unit-тесты: нормализация лимитов, выбор queue deadline.
- `crates/pixora-mcp/src/attached.rs`:
  - `RequestFailure` с `Timeout`/`Protocol`/расширенным `Host` (`retryable`, `retry_after_ms`, `close_connection`), `request_timeout` из `options.timeout_ms`, проверка `id` ответа, разбор `retryable`/`retry_after_ms`/`close`, проброс `SERVER_BUSY`/`REQUEST_TIMEOUT` как retryable-envelope с `details.retry_after_ms` без разрыва здорового соединения, новые reasons `request_timeout`/`protocol_error`/`server_busy`/`queue_timeout` и подсказки; `now_ms`/audit больше не рвут соединение из-за non-closing busy-ответов; audit-forwarding timeout 5 с;
  - unit-тесты (`attached::tests`, 5): mock TCP AppHost, timeout/drop/reconnect, id mismatch, malformed JSON, обрыв сервера, busy/timeout reuse соединения, `close:true`, немедленный id-less busy.
- `crates/pixora-desktop/tests/p13_rpc_reliability.rs` (новый, 6 тестов): pipelining/параллельные запросы, in-flight `SERVER_BUSY`, лимит соединений и освобождение слота, queue deadline без выполнения, idle/slow/malformed/oversized fallback, stress + fault injection + graceful shutdown.
- `crates/pixora-desktop/src/lib.rs`, `crates/pixora-mcp/src/lib.rs`, `crates/pixora-desktop/src/attached_rpc.rs` (doc-комментарии): описание надёжности и лимитов.
- Документация: `README.md`, `Documentation/Architecture/16_MCP_SECURITY.md` (§9.4, §11), `Documentation/Implementation/P9_RELEASE_GUIDE.md` (§3.3, §6, §7), `Documentation/Implementation/README.md`, этот отчёт.

---

## 3. Проверки

```powershell
cargo test --workspace --all-targets --offline
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\check.ps1
```

Результат:

- `scripts/check.ps1` — **All checks passed** (`fmt`, `clippy -D warnings`, все тесты, `cargo doc`);
- `cargo test --workspace --all-targets --offline` — **493 passed, 0 failed, 9 ignored**;
- новые проверки: `pixora-desktop` `p13_rpc_reliability` — **6**, `pixora-desktop` unit `attached_rpc::tests` — **2**, `pixora-mcp` unit `attached::tests` — **5**;
- `pixora-archtests` — **12/12**;
- `p13_rpc_reliability` и `attached::tests` прогнаны 5 раз подряд без флаков.

---

## 4. Протокол и совместимость

- Запросы `pixora-attach/1` не изменились (`{id, token, action:"execute"|"now"|"audit", ...}`); ответы прежних клиентов совместимы: добавлены только опциональные поля `error.retryable`, `error.retry_after_ms`, `close` (при закрытии соединения) и новые transport-коды `SERVER_BUSY`/`REQUEST_TIMEOUT`/`RESPONSE_TOO_LARGE`.
- Нативные append-only / потеря данных: при `AttachedHost::drop` очередь отбрасывается (ожидающие запросы не выполняются), активные сокеты закрываются, discovery-файл удаляется. Исполняющиеся в этот момент операции воркеров дорабатывают до завершения (join), после чего сервер освобождает ресурсы.
- Клиент обращается к старому серверу без `retryable`/`retry_after_ms`: `retryable` выводится из кода (`SERVER_BUSY`/`REQUEST_TIMEOUT`/`UNAUTHORIZED`), `retry_after_ms` отсутствует, `close` отсутствует; протокол остаётся работоспособным.
- Пайплайновые запросы на одном соединении теперь могут получать ответы не по порядку — клиент обязан сопоставлять ответы по `id` (встроенный `AttachedClient` это делает и проверяет `id`).

---

## 5. Остаточные ограничения Stage 3

- Лимиты attached RPC задаются `AttachedHostConfig`; в CLI/`WebServer` используется конфигурация по умолчанию (флагов CLI для изменения лимитов пока нет).
- `max_queue_wait` ограничивает только ожидание в очереди, а не длительность самой операции; отмена выполняющейся операции в `PixoraApp` не реализована (клиентский timeout рвёт соединение и возвращает `ATTACHED_UNAVAILABLE` с предупреждением «операция могла выполниться или нет»).
- Timer-поток пишет `REQUEST_TIMEOUT` синхронно через writer mutex: медленный/нечитающий peer может задержать обработку других просроченных заданий на время до `write_timeout` (10 с по умолчанию).
- Graceful shutdown ждёт завершения уже исполняющихся воркеров (операция с удерживаемым `DesktopApp`-мьютексом может задержать `Drop`); очередь при этом не выполняется.
- Запись ответа клиенту, закрывшему соединение сразу после запроса, может завершиться ошибкой записи (ожидаемо); повторная попытка остаётся на стороне клиента/агента.
- Rate limit между attached-клиентами остаётся per-instance (как в Stage 2); журнал аудита по-прежнему in-memory (10 000 записей).

---

## 6. Следующие этапы (вне этого отчёта)

- Stage 4+: AI Context API (контекстные пакеты для агентов: документ/слои/выделение/история/палитра/таймлайн в компактном виде с версионированием и лимитами).
