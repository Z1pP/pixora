# Pixora MCP Hardening — Stage 1 (Attached RPC Security)

**Дата:** 22.12.2026  
**База:** post-1.0 P10 (`c456d6a`), ветка `feature/pixora-authoring-workflow`  
**Область:** Stage 1 нового ТЗ — безопасность attached RPC, capability-профили и одноразовые подтверждения destructive-операций.

---

## 1. Цели этапа и критерии приёмки

| # | Критерий приёмки | Реализация | Проверка |
|---|---|---|---|
| 1 | Discovery attached RPC недоступен другим пользователям ОС | `pixora-platform`: приватный каталог `0700` и файл `0600` + проверка uid на Unix; на Windows — owner-only protected DACL (один FullControl ACE для SID владельца), проверка владельца и запрет ADS; запись атомарная (`temp` + `rename`); symlink/reparse points отклоняются | `pixora-platform` unit (4): round-trip/замена, отказ небезопасным правам, oversize, symlink; `pixora-desktop` `p9_attached_rpc` (private dir/file) |
| 2 | Клиент не доверяет небезопасному discovery-файлу | `attached.rs` проверяет приватность родительского каталога и файла до чтения, отклоняет неизвестные профили/невалидные токены/не-loopback адрес | `pixora-mcp` `p9_attached`: отказ файлу с правами по умолчанию (`not private`) |
| 3 | Профили имеют отдельные capability-токены; клиент не может повысить права | Desktop публикует `tokens` для `viewer`, `editor`, `exporter`, `admin` (4 уникальных 64-hex токена; поле `token` = `editor` для совместимости). Сервер в `attached_rpc.rs` выводит `principal.id = mcp_<profile>` и scopes из токена; `kind="mcp"` обязателен; клиентские scopes могут только сужать grant; неизвестный/лишний scope и `lease:revoke` → `PERMISSION_DENIED`; токены сравниваются constant-time | `pixora-desktop` `p9_attached_rpc::attached_capability_profiles_cannot_escalate_scopes`: viewer читает, но не пишет (ни с forged scopes, ни без них); exporter не может запросить write; admin пишет; попытка `lease:revoke`/расширения отклоняется |
| 4 | `pixora-mcp` выбирает токен по `--profile` и сохраняет совместимость | `Profile::{Viewer, Editor, Exporter, Admin}` + legacy-алиас `Artist` → `editor`; `AttachedClient::connect_with_profile` / `lazy_with_profile`; CLI передаёт `config.profile.capability_name()` | `pixora-mcp` unit `config::tests`; `p9_attached::attached_cli_selects_profile_capability_token_and_rejects_insecure_discovery` (viewer-процесс шлёт только viewer-токен и scopes `documents:read`); существующие reconnect-тесты |
| 5 | Токены не утекают в логи, ошибки, UI и `Debug` | `AttachedInfo` и `AttachedInstance` реализуют redacted `Debug` (`token`/`profile_tokens` → `"<redacted>"`); `to_ui_json` не содержит токенов; `server_started` логирует только `instance_id`/флаги без секретов | Ревью кода + существующие CLI/логирование тесты; `AttachedInfo::to_ui_json`/`server_started` assertions |
| 6 | Подтверждение destructive-операции нельзя воспроизвести | `ConfirmationReplayGuard` в `pixora-mcp/src/confirm.rs`: проверяет подпись/привязку/TTL, погашает nonce только при `Accepted`, хранит до `expires_at`, очищает истёкшие записи; повтор → `CONFIRMATION_STATE_INVALID` с `details.reason="replayed_state"`; `decline`/`cancel` nonce не расходуют (можно переспросить до TTL) | `pixora-mcp` unit `nonce_is_single_use_and_expired_entries_are_pruned`; `p4_security::confirmation_request_state_is_single_use` (accept → replay отклонён, состояние не меняется; новый challenge работает) |
| 7 | Архитектурные ограничения сохранены | `pixora-platform` — Infrastructure, zero external deps, `#![forbid(unsafe_code)]`, без зависимостей от других крейтов; Desktop/MCP не получили `unsafe`/внешних зависимостей; `pixora-mcp` по-прежнему без `std::fs` вне `attached.rs` | `pixora-archtests` **12/12**; `scripts/check.ps1` |

---

## 2. Изменения по файлам

- `crates/pixora-platform/` (новый workspace-крейт):
  - `ensure_private_dir`, `verify_private_dir`, `verify_private_file`, `read_private_file`, `write_private_file_atomic`, `remove_private_file`;
  - Unix: `PermissionsExt`, uid проверяется по `/proc/self` или `id -u`; `OpenOptionsExt::mode(0o600)`, сверка dev/ino открытого файла;
  - Windows: SID через `whoami /user /fo csv /nh` (кэшируется), DACL через `icacls /inheritance:r /grant:r *<sid>:F` (каталог `(OI)(CI)F`), верификация через `icacls /save` (UTF-16LE dump, protected DACL, только `A;;FA;;;<sid>`), владелец через `cmd /u /d /c dir /q` (UTF-16LE), запрет ADS, reparse points.
- `crates/pixora-desktop/src/attached_rpc.rs`:
  - discovery пишется через `ensure_private_dir` + `write_private_file_atomic`, удаляется через `remove_private_file`;
  - `ATTACHED_PROFILES = ["viewer", "editor", "exporter", "admin"]`, `AttachedCapability`, `authorize_capability`, переписанный `parse_principal` (серверные scopes/principal), redacted `Debug` для `AttachedInfo`.
- `crates/pixora-mcp/src/attached.rs`:
  - чтение приватного discovery (`verify_private_dir` + `read_private_file`), разбор `tokens`, `AttachedInstance::token_for_profile`, `normalize_capability_profile`, `connect_with_profile` / `lazy_with_profile`, redacted `Debug`.
- `crates/pixora-mcp/src/config.rs`: профили `Viewer`, `Artist`, `Editor`, `Exporter`, `Admin`, `capability_name()`, scopes, unit-тесты.
- `crates/pixora-mcp/src/confirm.rs` + `src/server.rs`: `ConfirmationReplayGuard::verify_and_consume`/`prune_expired`; `handle_confirmation` погашает nonce только для `Accepted`, ошибка replay; закрытие/истечение TTL возвращают свежий `requestState`.
- `crates/pixora-mcp/src/main.rs` + `crates/pixora-desktop/src/state.rs`: CLI/настройки и подсказки для новых профилей.
- Тесты: `crates/pixora-platform/src/lib.rs`, `crates/pixora-desktop/tests/p9_attached_rpc.rs`, `crates/pixora-mcp/tests/p9_attached.rs`, `crates/pixora-mcp/tests/p4_security.rs`, `crates/pixora-archtests/tests/dependency_rules.rs`.
- Документация: `README.md`, `Documentation/Implementation/P9_RELEASE_GUIDE.md`, `Documentation/Architecture/16_MCP_SECURITY.md`, этот отчёт.

---

## 3. Проверки

Выполнено из корня репозитория:

```powershell
cargo test --workspace --all-targets --offline
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\check.ps1
```

Результат:

- `scripts/check.ps1` — **All checks passed** (`cargo fmt --check`, `cargo clippy -D warnings`, все тесты, `cargo doc`);
- `cargo test --workspace --all-targets --offline` — **469 passed, 0 failed, 9 ignored**;
- `pixora-platform` unit — **4**;
- `pixora-desktop` `p9_attached_rpc` — **2**;
- `pixora-mcp` `p9_attached` — **3**, `p4_security` — **5**;
- `pixora-archtests` — **12/12**.

---

## 4. Совместимость и миграция

- Discovery формат `pixora-attach/1` остаётся совместимым: поле `token` сохранено и равно токену `editor`; добавлено поле `tokens`.
- Desktop при старте вызывает `ensure_private_dir` для каталога discovery, поэтому уже существующий каталог `instances` с широкими правами ужесточается; старые discovery-файлы с широкими правами новый `pixora-mcp` отклоняет/пропускает (в `--attach auto` они игнорируются до появления нового приватного файла).
- `--profile artist` продолжает работать как legacy-алиас `editor`; новый канонический профиль — `editor`.
- `--attach auto` и автопереподключение после перезапуска Desktop сохранены.

---

## 5. Остаточные ограничения Stage 1

- Транспорт остаётся loopback TCP JSON-lines (не named pipe/UDS с ACL); защита канала строится на capability-токенах и приватном per-user discovery-файле.
- Токены хранятся в приватном discovery-файле текущего пользователя (не в защищённом хранилище ОС); на Windows строгость обеспечивается защищённым DACL и проверкой владельца.
- Профиль `admin` пока использует editor-scopes; отдельных административных RPC-операций нет.
- Nonce подтверждения — монотонный счётчик в пределах per-instance секрета (одноразовость обеспечивается `ConfirmationReplayGuard` до истечения TTL); при рестарте адаптера секрет и история nonce сбрасываются, старые токены становятся недействительными.
- Windows-проверки ACL/владельца зависят от системных `whoami`, `icacls`, `cmd`; на Unix используется `std::os::unix` и `/proc/self`/`id -u`.
- Централизованного rate limit между несколькими attached-клиентами по-прежнему нет.

---

## 6. Следующие этапы (вне этого отчёта)

- Stage 2: единый реестр разрешений инструментов/операций и аудит.
- Stage 3: конкурентность и надёжность RPC (параллельные запросы, таймауты, отмена, лимиты).
- Stage 4+: AI Context API.
