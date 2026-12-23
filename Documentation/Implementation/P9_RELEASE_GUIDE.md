# Pixora 1.0 — руководство по поставке, запуску и подключению MCP (P9)

- **Дата:** 20.12.2026
- **Область:** релизный бандл P9 (+ post-1.0 P10: `pixora-desktop-native`), запуск `pixora-desktop`/`pixora-desktop-native` и `pixora-mcp`, подключение MCP (stdio / HTTP / attached), crash-recovery journal, миграция с P8, известные ограничения.
- **Связанные документы:** [`P9_CORE_REPORT.md`](P9_CORE_REPORT.md), [`P9_PLAN.md`](P9_PLAN.md), [`P9_ACCEPTANCE_MATRIX.md`](P9_ACCEPTANCE_MATRIX.md), [`adr/IADR-0010`](adr/IADR-0010-p9-integration-hardening-release.md), [`P8_USER_GUIDE.md`](P8_USER_GUIDE.md), [`P10_PLAN.md`](P10_PLAN.md), [`adr/IADR-0011`](adr/IADR-0011-p10-desktop-app-window.md), [`adr/IADR-0012`](adr/IADR-0012-p10-native-window-adapter.md).

---

## 1. Состав релиза

Релиз поставляется как переносимый **unsigned**-бандл `dist/pixora-<version>-<os>-<arch>/`:

| Файл | Назначение |
|---|---|
| `pixora-desktop` (`pixora-desktop.exe` на Windows) | Desktop UI: in-process `PixoraApp` + loopback web-shell + attached AppHost RPC + crash-recovery journal (+ `--app-window`, P10-01) |
| `pixora-desktop-native` (`pixora-desktop-native.exe` на Windows) | P10-02: нативное окно ОС с системным WebView (WebView2/WKWebView/WebKitGTK) поверх `pixora-desktop` (крейт `pixora-adapter-native`, `wry` + `tao`) |
| `pixora-mcp` (`pixora-mcp.exe` на Windows) | MCP-адаптер (протокол `2026-07-28`, 68 инструментов): stdio/HTTP headless или attached к Desktop |
| `README.md` | обзор проекта и быстрый старт |
| `P8_USER_GUIDE.md` | краткое руководство пользователя Desktop UI (актуально для 1.0 / P10, см. §5) |
| `P9_RELEASE_GUIDE.md` | этот документ |
| `P9_CORE_REPORT.md` | отчёт этапа P9: контракты, проверки, отклонения |
| `IADR-0010-p9-integration-hardening-release.md` | инженерные решения P9 |
| `P10_PLAN.md`, `IADR-0011-p10-desktop-app-window.md`, `IADR-0012-p10-native-window-adapter.md` | план и решения P10 (app-mode окно, нативное окно `pixora-desktop-native`) |
| `PRODUCT_READINESS_ASSESSMENT.md`, `STAGE12_RELEASE_READINESS_REPORT.md`, `STAGE13_FORMATS_REPORT.md`, `STAGE13_FORMATS_SPEC.md`, `STAGE14_RELEASE_E2E_REPORT.md`, `STAGE14_RELEASE_E2E_SPEC.md`, `STAGE15_RELEASE_PIPELINE_REPORT.md`, `STAGE15_RELEASE_PIPELINE_SPEC.md` | оценка готовности продукта и отчёты post-1.0 этапов Stage 12–15 |
| `SHA256SUMS.txt` | SHA-256 всех файлов бандла |

Ядро, приложение, MCP-адаптер и `pixora-desktop` собираются без внешних крейтов; внешние зависимости (`tao`, `wry`) изолированы в `pixora-adapter-native` (нативное окно, P10-02) и требуют доступа к crates.io/кэшу. `#![forbid(unsafe_code)]` сохранён во всех собственных крейтах, включая `pixora-adapter-native`. Целевая ОС/архитектура определяются при сборке (`windows-amd64` и т.п.); бандл не содержит ОС-инсталлятора и не подписан (см. §7).

### 1.1. Сборка бандла

```powershell
# Windows PowerShell (из корня репозитория)
.\scripts\package.ps1
# опционально: -OutputDir dist -SkipBuild
```

```sh
# POSIX shell
./scripts/package.sh        # опционально: ./scripts/package.sh dist
```

Скрипты выполняют `cargo build --release --locked -p pixora-desktop -p pixora-adapter-native -p pixora-mcp`, проверяют совпадение версий трёх бинарей, копируют бинари и документы в `dist/pixora-<version>-<os>-<arch>/`, создают архив (`zip` на Windows, `tar.gz` на Unix) и `SHA256SUMS.txt`; CI workflow `.github/workflows/release.yml` запускает упаковку на Ubuntu/Windows/macOS и загружает `dist/` артефактами. Делают smoke-проверку `--version` упакованных бинарей и записывают `SHA256SUMS.txt`. На Linux для сборки `pixora-adapter-native` нужны `libwebkit2gtk-4.1-dev`, `libgtk-3-dev`, `libsoup-3.0-dev`, `libjavascriptcoregtk-4.1-dev`, `pkg-config` (см. `.github/workflows/ci.yml`).

### 1.2. Проверка контрольных сумм

```powershell
# Windows PowerShell
Get-Content .\SHA256SUMS.txt | ForEach-Object {
    $hash, $name = $_ -split '\s+', 2
    if ((Get-FileHash -Algorithm SHA256 -Path $name).Hash.ToLower() -ne $hash) { throw "Checksum mismatch: $name" }
}
"Checksums OK"
```

```sh
# POSIX shell
sha256sum -c SHA256SUMS.txt
```

---

## 2. Запуск Desktop UI (`pixora-desktop` / `pixora-desktop-native`)

Нативное окно ОС (P10-02, рекомендуется): `pixora-desktop-native` открывает ту же SPA в отдельном нативном окне с системным WebView (WebView2 на Windows, WKWebView на macOS, WebKitGTK на Linux); сервер, attached RPC и recovery journal работают как у `pixora-desktop`, закрытие окна останавливает сервер и очищает discovery-файл.

```powershell
.\pixora-desktop-native.exe --workspace C:\art\pixora --port 0
```

Флаги: `--workspace <dir>`, `--bind <127.0.0.1|[::1]>`, `--port <0..65535>`, `--token <≥16>`, `--no-mcp-attach`, `--recovery-dir <dir>`, `--allow-multiple`, `--smoke`, `--version`, `--help`. `--smoke` открывает окно, ждёт загрузку SPA и завершается кодом 0/2 (для CI). WebView data directory: `<temp>/pixora-desktop/webview-data` или `PIXORA_DESKTOP_WEBVIEW_DATA_DIR`. По умолчанию работает single-instance lock (второй запуск печатает `Pixora Desktop is already running.` и выходит с кодом 0; каталог lock-файла — `<temp>/pixora-desktop` или `PIXORA_DESKTOP_SINGLE_INSTANCE_DIR`; `--allow-multiple` отключает lock). В stdout печатаются URL, строка attach и `Pixora Desktop native window: Pixora Desktop`. Подробности и ограничения — [`IADR-0012`](adr/IADR-0012-p10-native-window-adapter.md).

Веб-вариант / app-mode окно (`pixora-desktop`):

```powershell
.\pixora-desktop.exe --workspace C:\art\pixora --port 0 --log-level warn
# или отдельное окно установленного Chromium (Edge/Chrome) без вкладок и адресной строки:
.\pixora-desktop.exe --workspace C:\art\pixora --port 0 --app-window
```

Или из исходников: `cargo run -p pixora-adapter-native -- --workspace .\workspace --port 0` (нативное окно) / `cargo run -p pixora-desktop -- --workspace .\workspace --port 0` (веб-вариант).

В stdout печатаются две строки:

```
Pixora Desktop UI: http://127.0.0.1:<port>/#token=<ui-токен>
Pixora Desktop MCP attach: pixora-mcp --attach desktop-<pid>-<8hex>
```

Первая строка — URL для браузера: токен передаётся в `#token=...` fragment и отправляется только в заголовке `X-Pixora-Token` на loopback `/api/*`; сервер слушает только `127.0.0.1`/`[::1]`. Вторая строка печатается, когда включён attached AppHost RPC (по умолчанию) и содержит команду подключения MCP-агента к этому экземпляру Desktop.

| Параметр / переменная | Значение |
|---|---|
| `--workspace <dir>` | Writable workspace root (по умолчанию — текущий каталог); файлы открываются/сохраняются только внутри root |
| `--bind <127.0.0.1\|[::1]>` | Loopback-адрес web-shell (по умолчанию `127.0.0.1`); не-loopback отклоняется |
| `--port <0..65535>` | TCP-порт web-shell (0 — свободный порт, по умолчанию 0) |
| `--token <≥16 символов>` | Переопределить UI-токен (по умолчанию генерируется 64-hex) |
| `--log-level warn\|info\|error` | Уровень диагностических логов (stderr; по умолчанию `warn`) |
| `--no-mcp-attach` | Отключить attached AppHost RPC (тогда вторая строка stdout не печатается) |
| `--recovery-dir <dir>` | Каталог crash-recovery journal (по умолчанию `PIXORA_RECOVERY_DIR` или `<temp>/pixora-desktop/recovery`) |
| `--app-window` | Открыть UI в отдельном окне приложения: установленный Chromium (Edge/Chrome/Chromium) запускается в режиме `--app=<loopback-url>` с выделенным профилем (P10-01, см. [`IADR-0011`](adr/IADR-0011-p10-desktop-app-window.md)); без Chromium — предупреждение и обычный URL |
| `PIXORA_RECOVERY_DIR` | Переменная окружения — каталог recovery journal, если `--recovery-dir` не задан |
| `PIXORA_DESKTOP_INSTANCE_DIR` | Переменная окружения — каталог discovery-файлов attached-экземпляров (по умолчанию `<temp>/pixora-desktop/instances`) |
| `PIXORA_DESKTOP_BROWSER` | Переменная окружения — явный путь к исполняемому файлу Chromium для `--app-window` (авторитетный override) |
| `PIXORA_DESKTOP_APP_PROFILE_DIR` | Переменная окружения — каталог выделенного профиля app-окна (по умолчанию `<temp>/pixora-desktop/app-profile`) |
| `--version`, `--help` | Версия / справка (exit 0); ошибки аргументов — exit 2 |

При первом запуске CLI recovery journal включён по умолчанию; каталог создаётся автоматически. Подробности — §4 и [`P8_USER_GUIDE.md`](P8_USER_GUIDE.md).

---

## 3. Подключение MCP (`pixora-mcp`)

Поддерживаются три режима. Во всех режимах каталог 68 инструментов, профили `viewer` (19 read-only), `artist`/`editor` (68; `artist` — legacy-алиас `editor`), `exporter` (24 read+export) и `admin` (68, полный MCP-capability; пока с editor-scopes), флаг `--read-only` сужает профиль до read-only; `lease:revoke` агенту не выдаётся. Сервер поддерживает два MCP-рукопожатия: современный `2026-07-28` (`server/discover`, `_meta` с `protocolVersion` в каждом запросе) и классический `initialize` (ревизии `2025-11-25`…`2024-10-07`, запросы без `_meta`) — стандартные клиенты вроде OpenCode/OpenChamber по умолчанию используют `initialize` и подключаются автоматически без дополнительных флагов. В legacy-режиме ответы имеют классическую форму (без `resultType`/`ttlMs`/`cacheScope`), `tools/list`/`resources/list` возвращают полный каталог одной страницей, `notifications/progress` не отправляются (OpenCode диспетчеризует их асинхронно и логирует `unknown token` после финального ответа), а деструктивные инструменты вместо MRTR `input_required` сначала возвращают `NEEDS_CONFIRMATION` и выполняются после явного `confirm=true`. Если Desktop недоступен, `resources/list` не падает, а возвращает статический ресурс `pixora://workspace/documents` (ошибка `ATTACHED_UNAVAILABLE` будет при `resources/read`). В modern-режиме `requestState` погашается одноразово при `accept`: повторное использование того же токена отклоняется с `CONFIRMATION_STATE_INVALID`/`replayed_state`, а `decline`/`cancel` nonce не расходуют. Единый реестр разрешений (`pixora-app/src/operations.rs`, 121 операция) задаёт scopes/read-only/destructive/confirmation для API и MCP-каталога; `get_audit_log` требует `audit:read` (только UI/system, MCP- и attached-профилям не выдаётся), а события безопасности адаптера (scope denial, решения подтверждений, rate limit) пишутся в аудит AppHost.

### 3.1. Headless stdio (встроенный in-memory AppHost)

```powershell
.\pixora-mcp.exe --transport stdio --headless --profile artist --workspace C:\art\pixora
```

- Каждый запрос/ответ — одна строка JSON-RPC 2.0 (stdout — только протокол, структурированные JSON-логи — в stderr, по умолчанию уровень `info`).
- `server/discover` можно отправлять без `_meta`; остальные modern-запросы — с `params._meta["io.modelcontextprotocol/protocolVersion"] = "2026-07-28"` (и при необходимости `clientInfo`, `clientCapabilities`, `progressToken`).
- Стандартные MCP-клиенты (OpenCode/OpenChamber, Claude Desktop и др.) подключаются через `initialize` (`protocolVersion` до `2025-11-25`): запросы без `_meta`, `tools/list` возвращает все 68 инструментов одной страницей с классическими полями результата (без `resultType`/`ttlMs`/`cacheScope`), `resources/*` и `prompts/*` используют классический формат. В legacy-режиме destructive-инструменты требуют явного `confirm=true` (без него возвращается `NEEDS_CONFIRMATION` с подсказкой); MRTR `input_required` используется только modern-клиентами `2026-07-28`; `notifications/progress` в legacy-режиме не отправляются. Флаг `--legacy-compat` не требуется.
- `--workspace <dir>` настраивает writable workspace root для файловых операций; без флага файловые операции без root недоступны.
- EOF на stdin → штатное завершение (exit 0).

### 3.2. Headless loopback Streamable HTTP

```powershell
$env:PIXORA_MCP_TOKEN = "0123456789abcdef0123456789abcdef0123456789"   # ≥32 символов, только env
.\pixora-mcp.exe --transport http --bind 127.0.0.1 --port 8765 --headless --profile artist
```

- Только `POST /mcp`; JSON-ответ или request-scoped SSE (`Accept: application/json, text/event-stream`).
- Bearer-токен берётся только из `PIXORA_MCP_TOKEN` (не из argv/query), кроме `server/discover` без токена; `Host`/`Origin` — только loopback (или явный allowlist конфигурации), без CORS.
- Один HTTP-запрос обслуживается синхронно (однопоточный сервер); долгоживущие SSE-потоки и параллельные соединения не поддерживаются.
- Лимиты/ошибки: `429` + `Retry-After` при rate limit, `413` при превышении тела, `401/403/405/415/431` — см. [`P7_CORE_REPORT.md`](P7_CORE_REPORT.md).

### 3.3. Attached к запущенному Desktop (общий AppHost)

```powershell
# Desktop уже запущен и напечатал вторую строку stdout:
.\pixora-mcp.exe --transport stdio --attach auto --profile artist
# или по instance id / пути к discovery-файлу:
.\pixora-mcp.exe --attach desktop-12345-a1b2c3d4
.\pixora-mcp.exe --attach C:\Users\<user>\AppData\Local\Temp\pixora-desktop\instances\desktop-12345-a1b2c3d4.json
```

- `--attach <ref>` (алиас `--instance <ref>`): `auto`/`latest` — новейший доступный опубликованный экземпляр Desktop (недоступные/устаревшие discovery-файлы пропускаются; кандидаты опрашиваются параллельно с коротким loopback-таймаутом; вызов возвращается по первому успешному handshake, общий дедлайн опроса 1.5 с — зависший stale-порт не блокирует MCP-запрос), instance id (ищется в каталоге discovery-файлов), путь к discovery JSON.
- **Ленивое подключение и автопереподключение:** `--attach` больше не завершает процесс `pixora-mcp`, если Desktop ещё не запущен или уже перезапустился. Сервер стартует (в `server_started` `attached=true`, `attach_reference`, `attached_connected`), `server/discover`/`tools/list` работают, а вызов инструмента при недоступном Desktop возвращает структурированную ошибку `ATTACHED_UNAVAILABLE` (`retryable=true`, `details.reason="desktop_unavailable"`, `details.hint`, `details.discovery_dir`, `details.attach_reference`). Как только Desktop появляется (или перезапускается с новым instance id/портом/токеном), следующий же вызов инструмента в режиме `--attach auto` сам находит и подключает новый экземпляр; `--attach <path>` перечитывает свой discovery-файл, явный instance id не подменяется другим экземпляром.
- **Обрыв/таймаут/ошибка протокола во время вызова:** если соединение с Desktop потеряно уже после отправки операции, не пришёл ответ за `options.timeout_ms` (или 60 с по умолчанию) либо получен некорректный ответ/несовпадающий `id`, вызов возвращает `ATTACHED_UNAVAILABLE` (`retryable=true`, `details.reason="connection_lost"|"request_timeout"|"protocol_error"`) с предупреждением, что операция могла выполниться или нет; соединение закрывается, следующий вызов переподключается автоматически. После перезапуска Desktop открытые документы/транзакции предыдущего процесса теряются (общее состояние живёт в Desktop); сохранённые файлы открываются заново через `open_document`/`get_workspace_state`.
- **Backpressure и очередь:** если Desktop временно перегружен, вызов возвращает retryable-envelope `SERVER_BUSY` (лимит in-flight/соединений) или `REQUEST_TIMEOUT` (истёк `timeout_ms`/`max_queue_wait` в очереди; операция не выполнялась) с `details.reason="server_busy"|"queue_timeout"` и `details.retry_after_ms`; здоровое соединение при этом не рвётся (кроме `SERVER_BUSY` с `close:true` от лимита соединений — тогда следующий вызов переподключится). `timeout_ms` ограничивает ожидание в очереди и клиентское ожидание ответа (clamp 1 мс…300 с), но не отменяет уже запущенную операцию.
- В attached-режиме MCP не создаёт собственный `PixoraApp`: все вызовы инструментов (`create_document`, `begin_transaction`, `draw_pixel`, `commit_transaction`, `save_document`, …) уходят в общий `PixoraApp` Desktop. UI и агент видят одни и те же документы, lease, события, staged preview, takeover и задачи; `save_document` пишет в workspace root, настроенный в Desktop.
- `--workspace` и `--headless` нельзя комбинировать с `--attach`/`--instance` (workspace roots и recovery journal принадлежат Desktop) — CLI возвращает ошибку.
- Адрес RPC и capability-токены профилей (`viewer`, `editor`, `exporter`, `admin`; поле `token` = `editor` для совместимости) находятся только в discovery-файле (`<temp>/pixora-desktop/instances/desktop-<pid>-<8hex>.json`, протокол `pixora-attach/1`), который Desktop создаёт при старте и удаляет при штатном завершении. Каталог discovery и файл приватны текущему пользователю: Unix `0700`/`0600` с проверкой uid, Windows — защищённый (protected) DACL и проверка владельца (текущий SID; для elevated-процессов допускается `BUILTIN\Administrators`/`S-1-5-32-544`; FullControl только для SID пользователя и стандартных системных ACE Windows `SYSTEM`/`BUILTIN\Administrators`, прочие принципалы и inherited ACE отклоняются); запись атомарная (temp+rename), симлинки/reparse points и файлы с недостаточно строгими правами отклоняются. `pixora-mcp` выбирает токен по `--profile` (`artist` → `editor`) и отклоняет небезопасный discovery-файл до подключения. В логах `server_started` фиксируются `attached=true` и `instance_id` без токена. UI Settings показывает `Attached AppHost: <instance_id> · pixora-mcp --attach <instance_id> · <endpoint>` без токена; токены также redacted в `Debug`-выводе.
- RPC слушает только loopback (`127.0.0.1:<ephemeral>`) и сравнивает capability-токен constant-time. Токен авторитетен для scopes и identity: сервер сам выводит principal `mcp_<profile>` и scopes профиля, клиент может только сузить набор scopes (попытка расширить, запросить неизвестный scope или `lease:revoke` → `PERMISSION_DENIED` с закрытием соединения), `kind="mcp"` обязателен (spoofing `ui`/`system` → `PERMISSION_DENIED`). Действие `audit` принимает только события категорий `authorization`/`confirmation`/`policy` по белому списку полей (длины, hex SHA-256 digest, origin); principal события всегда берётся из capability-токена. Токен проверяется в reader-цикле до пула (pre-auth): `UNAUTHORIZED` не расходует воркеры/in-flight лимиты.
- **Лимиты attached RPC по умолчанию:** до 32 активных соединений (лишнее получает немедленный `SERVER_BUSY` и закрывается; слот освобождается RAII при закрытии peer'а), 8 воркеров, 64 in-flight запросов глобально и 8 на соединение (превышение → `SERVER_BUSY`, `retryable:true`, `retry_after_ms=25`), idle 60 с (простаивающие/медленные peer'ы закрываются), write timeout 10 с, `max_queue_wait` 30 с (или `options.timeout_ms`, clamp 1 мс…300 с; timer-поток отвечает `REQUEST_TIMEOUT` без выполнения операции), лимит строки запроса 16 МиБ (`LINE_TOO_LONG`), лимит сериализованного ответа 64 МиБ (fallback `RESPONSE_TOO_LARGE` с тем же `id`, соединение остаётся открытым). Запросы с одного соединения могут пайплайниться и выполняться асинхронно — ответы сопоставляются по `id`. Лимиты конфигурируются через `AttachedHostConfig`/`start_attached_host_with_config` (CLI-флагов пока нет). При штатном завершении `AttachedHost::drop` закрывает активные сокеты, сбрасывает очередь, джойнит воркеры/соединения и удаляет discovery-файл.
- При обрыве соединения/остановке Desktop вызовы возвращают API-ошибку `ATTACHED_UNAVAILABLE` (`retryable=true`) вместо падения процесса; в режиме `--attach auto` клиент автоматически переподключается на следующем вызове (в том числе к перезапущенному Desktop). Состояние (документы, транзакции, idempotency) живёт в Desktop, поэтому перезапуск процесса `pixora-mcp` между `begin_transaction` и `commit_transaction` не теряет транзакцию — достаточно снова подключиться (`--attach auto`).
- Чтобы отключить attached RPC на стороне Desktop, запустите `pixora-desktop --no-mcp-attach`.

### 3.4. OpenCode / OpenChamber

Пример `~/.config/opencode/opencode.json`:

```json
{
  "mcp": {
    "servers": {
      "pixora": {
        "type": "local",
        "command": [
          "C:\\Users\\<user>\\.local\\bin\\pixora-mcp\\pixora-mcp.exe",
          "--transport=stdio",
          "--attach=auto",
          "--profile=artist",
          "--log-level=warn"
        ],
        "timeout": 120000,
        "disabled": false
      }
    }
  }
}
```

- `"timeout": 120000` поднимает клиентский лимит OpenCode на MCP-запрос (по умолчанию 5000 мс): тяжёлые `apply_operations`, `get_document_preview` и `export_*` не обрываются по таймауту. Без него агент может получить таймаут и уйти в локальную генерацию.
- OpenCode/OpenChamber используют legacy `initialize`; успешное подключение видно в `~/.local/share/opencode/log/opencode.log` как `mcp connected server=pixora tools=59`. Ошибок `mcp transport error`/`failed to list MCP resources` быть не должно: legacy-ответы не сопровождаются progress-уведомлениями, а `resources/list` терпим к недоступному Desktop.
- Если Desktop не запущен, `pixora-mcp --attach auto` остаётся живым и возвращает `ATTACHED_UNAVAILABLE`; агент должен запустить `pixora-desktop-native.exe --workspace <workspace-root> --port 0` в фоне (или попросить пользователя открыть Pixora Desktop) и повторить тот же вызов.
- Чтобы агент авторил спрайты именно через Pixora, добавьте в глобальный `~/.config/opencode/AGENTS.md` или `AGENTS.md` проекта правило: рисовать пиксель-арт только инструментами `pixora` MCP (`tools.pixora.*`), не писать Python/Pillow/SVG/ImageMagick-генераторы и не воспроизводить локально отрендеренные пиксели в Pixora; батчить правки через `apply_operations` (до 2000 операций за план, лимит 120 mutations/мин); при `ATTACHED_UNAVAILABLE` запускать/открывать Desktop и повторять вызов, а не откатываться на Python. MCP `instructions` и промпты `create_pixel_art_character`/`create_game_asset`/`animate_character` содержат те же требования.
- **AI Context resources/prompts (Stage 6):** ресурс `pixora://documents/{document_id}/context` (алиас `pixora://document/current/context`) с query `detail`/`token_budget`/`sections`, шаблон `pixora://documents/{document_id}/context{?detail,token_budget,sections}`; промпты `plan_and_apply_edit` и `review_visual_changes`; всего 9 шаблонов ресурсов и 8 промптов (каталог инструментов по-прежнему 68).
- **Stage 15 release pipeline:** `pixora-desktop-native --smoke` (загрузка SPA в системном WebView, exit 0/2) запускается в CI на Windows, Linux (Xvfb/WebKitGTK env) и macOS; WebView data directory вынесен в `<temp>/pixora-desktop/webview-data` (`PIXORA_DESKTOP_WEBVIEW_DATA_DIR`), `<exe>.WebView2` рядом с бинарём не создаётся; `.github/workflows/release.yml` собирает бандл на трёх ОС и загружает `dist/` артефактами; `scripts/package.ps1`/`package.sh` создают zip/tar.gz архивы.
- **Stage 14 release readiness:** версия workspace/бинарей/бандла `1.0.0`; добавлен автоматизированный browser smoke E2E (`p22_browser_smoke`, headless Chromium через dependency-free CDP/WebSocket: SPA-диалог, рисование, canvas-пиксели, save, PNG export); `dist/pixora-1.0.0-windows-amd64` пересобран, checksums и HTTP-smoke release-бинаря проверены; в бандл включены отчёты Stage 12/13/14.
- **Stage 13 форматы:** PNG reader поддерживает 16-bit (конвертация в 8-bit с округлением, tRNS по исходной глубине) и Adam7 interlace; GIF export получил `dither` (`none`/`floyd_steinberg`/`bayer`) и `optimize_frames` (diff-кадры с disposal 1, fallback при стираниях). MCP-схема `export_gif` и docs 14/11 обновлены; SPA Export содержит Dither/Optimize frames. GA-блокер форматов закрыт.
- **Stage 12 release readiness:** `pixora-desktop-native` получил single-instance lock (std `File::try_lock`, stale-safe, `--allow-multiple`, `PIXORA_DESKTOP_SINGLE_INSTANCE_DIR`); упаковочные скрипты включают `PRODUCT_READINESS_ASSESSMENT.md` (вердикт RC/Beta ~7.7/10, 4 GA-блокера на момент Stage 12 (блокер форматов закрыт в Stage 13; осталось 3: пересборка бандла, браузерный/WebView E2E и native runtime Linux/macOS, подпись/инсталлятор)).
- **Stage 11 Canvas View Phase B:** web-shell `/api/canvas_raw` и `/api/canvas` выполняют `compose_viewport` и PNG-кодирование в Phase B без `Mutex<DesktopApp>` (Phase A — view patch/тайлы/кэш, Phase C — `canvas_renders`/meta); вытесненные запросы `(target, document_id)` не компонуются или отбрасываются (`superseded:true`, SPA `apiFrame` → `null`). `get_render_tiles`/`TileCache` остаются в Phase A.
- **Stage 10 UI preview Phase B:** web-shell `document/export_preview` и `ai/staged_preview` рендерят PNG в Phase B без `Mutex<DesktopApp>` (Phase A/C — короткие lock-секции), вытесненные запросы `(kind, document_id)` отменяются/отбрасываются (`superseded:true`, audit `CANCELLED`, артефакт не создаётся), staged preview проверяет AI lease; SPA игнорирует устаревшие ответы. `canvas_raw` синхронен.
- **Stage 9 DEFLATE:** `zlib_compress` пишет реальный детерминированный DEFLATE (LZ77 + fixed/dynamic Huffman, stored fallback); `.pixora`/PNG/ASE/preview сжимаются (golden `.pixora` 20 936→2 188 Б и 8 727→2 087 Б; B2 128×128 full 284 087→3 493 Б), формат v1.0 и чтение старых stored-файлов сохранены; preview 256×256 помещается в byte-budget без downscale.
- **Stage 8 live-уведомления AI Context:** событие `EditingContextChanged` (editing context/FG/BG/tool sessions, безопасный `reason`), `DocumentLeaseChanged(renewed)`, адресные MCP `resources/updated` по lease/save/open/context-событиям, `DocumentOpened → resources/list_changed`; промпты/инструменты не менялись (68 tools).
- **Stage 7 hardening (AI Context):** сквозные E2E-тесты через MCP stdio/HTTP, in-memory protocol и attached Desktop RPC (plan → guarded apply → visual diff/inspect → undo/redo), fault matrix (lease/takeover, чужие/просроченные транзакции, `REVISION_CONFLICT`, `resync_required`, malformed query/plan/guard), двухфазная `Send`-изоляция и ручной smoke-benchmark 128×128. Каталог/API не менялись (68 инструментов); матрица — [`STAGE7_AI_CONTEXT_ACCEPTANCE_MATRIX.md`](STAGE7_AI_CONTEXT_ACCEPTANCE_MATRIX.md).
- **Post-1.0 расширения каталога (68 инструментов):** `plan_operations` (dry-run планировщик операций, Stage 5); плюс `get_document_context`, `get_document_changes`, `get_image_diff`, `inspect_region` (AI Context API, Stage 4); плюс `draw_pixels` (пакет `pixels`/`runs`, до 65536 записей, одна правка cel и один `PixelContentDelta`), `import_image` (PNG из workspace root в существующий слой/кадр, `mode=replace|overlay`; JPEG/WebP/GIF предварительно конвертируются в PNG), `outline_region` (точная внешняя обводка существующего cel толщиной 1..8 px, `connectivity=4|8`, без перезаписи существующих пикселей), `transform_region` (перенос/копирование/отражение/поворот на 0/90/180/270° прямоугольного участка внутри или между слоями/кадрами, `erase_source` для истинного переноса), а также доступные в `apply_operations` операции `flip_layer`, `flip_frame`, `rotate_layer`, `rotate_frame`, `replace_color`, `copy_region`, `duplicate_layer`. Повторные пиксельные правки одного cel внутри одной транзакции схлопываются в одну `PixelSession`, поэтому staging-байты считаются по актуальному буферу, а не суммируются с каждой draw-операцией. Новые инструменты и операции входят в `tools/list`/`apply_operations` и покрыты parity/тестами.

Типовой сценарий совместной работы:

1. Запустить `pixora-desktop --workspace <dir>` и открыть URL в браузере.
2. В конфигурации MCP-клиента указать команду `pixora-mcp --transport stdio --attach auto --profile artist` (или конкретный instance id).
3. Агент создаёт документ и транзакцию — в UI появляется вкладка, баннер AI lease, инструменты блокируются с `WRITE_LEASE_HELD`; кнопка «Предпросмотр AI» показывает staged-состояние.
4. Пользователь может нажать «Забрать управление» (takeover): lease отзывается, агент получает `LEASE_REVOKED` на commit/staging; после этого агент может начать новую транзакцию и закоммитить изменения в тот же документ.
5. `save_document` агента сохраняет `.pixora` в workspace root Desktop; изменения видны обеим сторонам.

---

## 4. Crash-recovery journal

- **Каталог:** `--recovery-dir <dir>` → `PIXORA_RECOVERY_DIR` → `<temp>/pixora-desktop/recovery` (по умолчанию в CLI Desktop). Каталог создаётся при старте; при запуске удаляются недочитанные `*.tmp`.
- **Когда пишется:** после каждого успешного commit (включая `apply_operations`/AI-транзакции), `undo` и `redo`, если документ изменён относительно сохранённого состояния (`is_modified=true`). Для каждого документа пишутся два файла: `<doc_id>.pixora` (снимок без preview/thumbnail, с EXTN) и `<doc_id>.json` (sidecar: `entry_id`, `document_id`, `title`, `revision`, `modified_at_ms`, `created_at_ms`, `source_path?`, `format`, `bytes`). Запись атомарная (temp+rename); ошибки журнала не ломают редактирование.
- **Когда очищается:** при `save_document`/`save_document_as` (включая `close_document(save=true)`), при закрытии/сбросе документа (`close_document`, в т.ч. `discard=true`) и при `undo`, возвращающем документ к сохранённому состоянию (clean baseline) — запись удаляется.
- **Восстановление после сбоя:** при следующем запуске Desktop с тем же каталогом журнал обнаруживает записи; в UI нажмите кнопку **Help** в меню (действие `dialog-recovery`) — откроется диалог **Recovery** («Восстановление»). Диалог показывает список записей (название, ревизия, размер, исходный путь) с кнопками **Restore** и **Discard**, либо сообщение о пустом журнале.
  - **Restore** создаёт **новую несохранённую** вкладку (`isModified=true`, свежая пустая история, без привязки к исходному файлу; исходный файл на диске не перезаписывается) и заменяет старую запись журнала новой, привязанной к новому `document_id`. Сохранить восстановленный документ можно через Save as…/Save.
  - **Discard** удаляет запись без восстановления.
- **API/web:** операции Application API `recovery_list`, `recovery_restore`, `recovery_discard`; web-endpoints Desktop `recovery/list`, `recovery/restore`, `recovery/discard`; snapshot содержит поле `recovery` со списком записей.
- **Ограничения:** хранится только последний снимок на документ (без WAL и нескольких поколений); throttling/инкрементальных снимков нет — на больших документах и частых коммитах запись снимка добавляет задержку; каталог журнала должен принадлежать одному запущенному AppHost; восстановленный документ не наследует исходный путь файла.

---

## 5. Изменения для пользователей Desktop UI относительно P8

- Кнопка **Help** в меню теперь открывает диалог **Recovery** («Восстановление») со списком записей и действиями Restore/Discard (ранее журнал всегда был пуст).
- В **Settings** отображается блок Attached AppHost: `instance_id`, endpoint и готовая команда `pixora-mcp --attach <instance_id>` (без токена).
- В stdout Desktop печатается вторая строка `Pixora Desktop MCP attach: pixora-mcp --attach <instance_id>`; в браузере и в API токен attached RPC не показывается.
- Новые CLI-флаги Desktop: `--no-mcp-attach`, `--recovery-dir`; переменные окружения `PIXORA_RECOVERY_DIR`, `PIXORA_DESKTOP_INSTANCE_DIR`.
- Остальное поведение UI (инструменты, панели, горячие клавиши, темы, ru/en) не изменилось; актуальное описание — в [`P8_USER_GUIDE.md`](P8_USER_GUIDE.md).

---

## 6. Migration notes (P8 → P9)

| Область | Совместимость / изменения |
|---|---|
| Формат `.pixora` | Без изменений (`documentFormat 1`, chunked, CRC32C, TOC/footer); zlib-чанки сжимаются реальным DEFLATE (LZ77 + fixed/dynamic Huffman, Stage 9). Файлы, сохранённые P8/P9 (включая старые stored-блоки), открываются, новые файлы читаются прежними inflate-декодерами. |
| Application API | Контракт и `api_version: "1.0"` без ломающих изменений. Добавлены операции `recovery_list`, `recovery_restore`, `recovery_discard` (перечислены в `get_capabilities.operations`); прочие операции/ошибки не менялись. `HistoryEngine::mark_unsaved()` — новое публичное API ядра для восстановленных документов. |
| MCP | Протокол `2026-07-28`, каталог 68 инструментов; схемы и docs-as-code синхронизированы с `14_MCP_TOOLS_SPECIFICATION.md`. `server/discover`/`tools/*` совместимы с P8. |
| CLI `pixora-mcp` | `--attach <instance-id\|auto\|discovery.json>` и `--instance <...>` теперь валидный режим (ранее безусловная ошибка). Комбинации `--attach` с `--headless` или `--workspace` отклоняются. В `server_started` в attached-режиме добавляются поля `attached=true`, `instance_id`. Остальные флаги без изменений. |
| CLI `pixora-desktop` | Добавлены `--no-mcp-attach` и `--recovery-dir`. Attached RPC и recovery journal включены по умолчанию; в stdout добавляется вторая строка с командой attach. |
| Файлы/каталоги в temp | Появляются `<temp>/pixora-desktop/instances/*.json` (каталог/файл приватны текущему пользователю: `0700`/`0600` или owner-only DACL; удаляются при штатном выходе) и `<temp>/pixora-desktop/recovery/*.{pixora,json}` (персистентно, пока документ не сохранён/закрыт/удалён). Старые discovery-файлы с широкими правами новый `pixora-mcp` игнорирует; новый Desktop при старте ужесточает ACL каталога `instances` и публикует приватные файлы с `tokens`. |
| Откат на P8-бинарь | Сохранённые документы и MCP-клиенты продолжат работать; journal-файлы и discovery-файлы P8-бинарь игнорирует. Учтите, что P8 `pixora-mcp --attach` вернёт ошибку, а P8 Desktop не имеет recovery/attached-функций. |
| Несовместимые изменения | Нет ломающих изменений формата `.pixora`/MCP-каталога и провода `pixora-attach/1`. В ответы attached RPC добавлены только опциональные поля `error.retryable`, `error.retry_after_ms`, `close` и transport-коды `SERVER_BUSY`/`REQUEST_TIMEOUT`/`RESPONSE_TOO_LARGE` (старые клиенты их игнорируют; новый клиент выводит `retryable` из кода, если поля нет). `get_audit_log` теперь требует scope `audit:read` (выдан UI/system; MCP- и attached-capability профили его не получают); `get_capabilities.operations` дополнен post-1.0 операциями (`draw_pixels`, `import_image`, `outline_region`, `transform_region` и др.). |

---

## 7. Известные ограничения и остаточные отклонения P9

- **Подпись и инсталлятор:** бандл переносимый, **unsigned**; ОС-инсталлятор (MSI/`pkg`/deb) и код-подпись не входят в поставку — это зона внешнего релизного пайплайна. Перед распространением проверяйте `SHA256SUMS.txt`.
- **Desktop UI:** loopback web-shell; UI открывается в браузере (`pixora-desktop`), в отдельном окне установленного Chromium (`pixora-desktop --app-window`, P10-01) или в нативном окне ОС `pixora-desktop-native` (P10-02: WebView2 на Windows, WKWebView на macOS, WebKitGTK на Linux; см. [`IADR-0012`](adr/IADR-0012-p10-native-window-adapter.md)). Собственного GPU-UI нет — контент рендерит системный WebView; release-бинарь `pixora-desktop-native.exe` на Windows собирается как GUI-subsystem (без консольного окна); Linux/macOS-рантайм нативного окна локально не проверялся (Windows-прогон + CI-сборка). Автоматизированный браузерный E2E smoke отсутствует (проверяются handler/TCP/CLI/SPA-контракт, golden Canvas и ручной E2E Desktop+MCP).
- **Attached RPC:** реализован как loopback TCP JSON-lines + приватный per-user discovery-файл с capability-токенами профилей `viewer`/`editor`/`exporter`/`admin` (не named pipe/UDS); на Unix права `0700`/`0600` и uid, на Windows protected DACL (через системные `whoami`/`icacls`/`cmd /u`, PowerShell/.NET fallback для owner SID) с FullControl только для SID пользователя и стандартных системных ACE Windows и проверка владельца/симлинков; токены хранятся в пользовательском temp-каталоге и не попадают в логи/UI. При аварийном завершении Desktop stale discovery-файл остаётся, но `auto` его пропускает. Профиль `admin` пока использует editor-scopes (отдельных административных операций нет); централизованного rate limit между несколькими attached-клиентами нет: действуют per-instance лимиты адаптера и API-политика. Реестр разрешений единый (121 операция), но набор scopes остаётся компактным (`documents:read/create/write`, `export`, `lease:revoke`, `audit:read`); аудит in-memory с лимитом 10 000 записей (без персистентного append-only файла/ротации), attached-аудит adapter-событий best-effort при недоступном Desktop. Лимиты Stage 3 (32 соединения, 8 воркеров, 64/8 in-flight, 60 с idle, 10 с write, 30 с queue wait, 64 МиБ ответ) задаются `AttachedHostConfig` (CLI-флагов нет); `max_queue_wait` не ограничивает длительность самой операции, отмена выполняющейся операции не реализована (клиентский timeout рвёт соединение с предупреждением); graceful shutdown ждёт завершения уже исполняющихся воркеров; timer-поток пишет `REQUEST_TIMEOUT` синхронно и может задержаться на `write_timeout` при нечитающем peer'е.
- **Recovery journal:** один последний снимок на документ, без WAL/поколений и без троттлинга; одновременная работа нескольких AppHost с одним journal-каталогом не поддерживается.
- **Форматы/производительность:** реальный DEFLATE-кодер реализован в Stage 9 (`.pixora`/PNG/ASE/preview сжимаются; единая политика без пользовательского уровня, без параллельной/потоковой компрессии); PNG writer без 16-bit/Adam7 (reader поддерживает; 16-bit импорт конвертируется в 8-bit); GIF только экспорт, `optimize_frames` opt-in с fallback при стираниях, импорт GIF не поддерживается; `compose_viewport` и PNG-кодирование — CPU (в debug-профиле десятки мс на кадр).
- **MCP-ограничения P7 (сохраняются):** modern-функции `2026-07-28` (MRTR `input_required`, `subscriptions/listen`, Tasks extension) доступны только в режиме `server/discover`; классический `initialize` (до `2025-11-25`, используется OpenCode/OpenChamber по умолчанию) поддерживается с классическими формами ответов и fallback `confirm=true` для деструктивных операций; флаг `--legacy-compat 2025-11-25` не нужен и возвращает поясняющую ошибку (рукопожатие выбирается автоматически). Streamable HTTP — request-scoped SSE, однопоточный (без долгоживущих SSE-потоков и параллельных соединений); фоновые Tasks для `open_document`/`save_document`/`export_*` не создаются (только `apply_operations(background=true)`); условные подтверждения проверяются по аргументам; rate limiter локальный для экземпляра адаптера.
- **Файловый слой/документы (P6, сохраняется):** документы/история/артефакты/аудит in-memory между перезапусками (переносится только сохранённый `.pixora`-файл и recovery journal); импорт/экспорт синхронные; ASE tilemap-слои не рендерятся/не экспортируются без `skip_unsupported_layers`; `export_png(indexed)` при неточном композите → `UNSUPPORTED_COLOR_MODE`.
- Полный список отклонений и их обоснование — в [`P9_CORE_REPORT.md`](P9_CORE_REPORT.md) §5 и [`IADR-0010`](adr/IADR-0010-p9-integration-hardening-release.md) §3.
