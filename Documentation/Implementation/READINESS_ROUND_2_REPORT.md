# Readiness Round 2 — доведение внутренних показателей готовности

- **Дата:** 24.12.2026
- **База:** `main` после PR #19 (`b57c2b9`) и docs-коммита `89b3fa6`
- **Цель:** закрыть максимум внутренних пробелов из оценки готовности 8.9/10 (security, reliability, formats, accessibility, performance, maintainability/QA) без внешних сертификатов и действий владельца аккаунта.

## 1. Что сделано

### 1.1 Security: заголовки web-shell и общий rate limit attached RPC

- `web.rs`: все ответы loopback-сервера получили `Content-Security-Policy` (`default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'`), `X-Frame-Options: DENY`, `Referrer-Policy: no-referrer`, `Cross-Origin-Opener-Policy: same-origin`, `Cross-Origin-Resource-Policy: same-origin`, `Permissions-Policy: camera=(), microphone=(), geolocation=()`. CSP не разрешает inline-скрипты (SPA уже разделена на same-origin `app-*.js`) и внешние запросы; inline style-атрибуты разрешены, т.к. шаблоны панелей/диалогов их используют. Проверено тестом `p8_dialogs_web` и реальным browser E2E `p22_browser_smoke`.
- `attached_rpc.rs`: добавлен общий fixed-window rate limiter для всех attached-соединений (`AttachedHostConfig { rate_limit_requests, rate_limit_window }`, по умолчанию **600 запросов / 10 с**; нормализация к минимуму 1/1 мс). Превышение возвращает retryable `RATE_LIMITED` с `retry_after_ms`, не закрывая соединение; проверка выполняется после аутентификации и до занятия in-flight/worker слота. Unit-тест нормализации + интеграционный тест `shared_rate_limit_applies_across_connections_and_recovers` (`p13_rpc_reliability`, теперь 7 тестов).

### 1.2 Reliability: многоснимковая история recovery journal и автосохранение

- `pixora-app/src/recovery.rs`: перед заменой текущего снимка предыдущая ревизия архивируется в `<journal>/history/<entry_id>/<revision>.pixora` + `.json`; на документ хранится до **5** последних исторических ревизий (старые обрезаются, осиротевшие файлы и `.tmp` чистятся). `recovery_list` возвращает поле `history` (новые ревизии первыми), `recovery_restore`/`recovery_discard` принимают необязательный `revision` (валидируется как положительное целое; `0`/отрицательное → `INVALID_ARGUMENT`, отсутствующая ревизия → `NOT_FOUND`); `save_document`/`close_document`/`discard` очищают и текущий снимок, и всю историю. `recovery_restore` возвращает `recovery_revision`.
- Recovery dialog в SPA показывает исторические ревизии с кнопками восстановления/удаления; `DesktopApp::recovery_restore`/`recovery_discard` и web-endpoints `recovery/restore`/`recovery/discard` пробрасывают `revision`.
- `DesktopApp::autosave_now()` + периодическая проверка в `poll()`: настройки `autosave_enabled` (по умолчанию **true**) и `autosave_interval_secs` (**5..=3600**, по умолчанию **60 с**); автосохранение записывает только изменённые документы, уже имеющие путь на диске (`save_document_in_root` с `overwrite=true` + remembered root), пропускает несохранённые документы и безопасно игнорирует ошибки (документ остаётся modified/recovery). Настройки доступны в Settings → Canvas & animation, i18n ru/en. Тесты: `recovery_journal_keeps_bounded_history_and_restores_archived_revisions` (`pixora-app/tests/p9_recovery.rs`, 3 теста), `autosave_writes_modified_saved_documents_on_interval_and_skips_unsaved` (`p23_ui_redesign`, 3 теста), проверка настроек в `p8_shell`.

### 1.3 Formats: импорт анимированного GIF

- `pixora-core/src/formats/gif.rs`: `parse_gif_with_limits(bytes, max_pixels, max_frames)` (старый `parse_gif` сохранён как обёртка) — добавлена поддержка **interlaced**-кадров (4 прохода 0/8, 4/8, 2/4, 1/2), проверки размеров кадра/кадра-лимита, лимит `max_pixels`/`max_frames`, ошибки `LIMIT_EXCEEDED`/`FORMAT_CORRUPT`; композитинг `DecodedGif::frame_rgba` уже поддерживал transparency, frame rect и disposal 0–3. Unit-тест `interlaced_gif_rows_are_reordered`.
- `pixora-app/src/ops_files.rs`: `gif_to_model` создаёт анимированный RGBA8 `ModelIr`: каждый композированный кадр GIF → отдельный кадр Pixora (слой `GIF Layer`, cel на кадр), задержка centiseconds → ms (0 → 100 ms + предупреждение `GIF_FRAME_DELAY_DEFAULT`), в metadata.extensions пишутся `gif {frame_count,width,height,loop_count?}`; проверяются лимиты `max_canvas_side`/`max_canvas_pixels`/`max_frames`/`max_gif_frames`. `open_document` авто-детектит GIF по сигнатуре и принимает явный `format:"gif"`; битый/пустой GIF → `FORMAT_CORRUPT`. MCP-каталог `open_document` обновлён (enum форматов + описание).
- Тесты: `crates/pixora-app/tests/p24_gif_import.rs` (3 теста: animated frames/durations/pixels + explicit format, diff frames/transparency/disposal 2/zero-delay warning, frame limit/corrupt inputs); `p6_files` обновлён под поддержку GIF.

### 1.4 Accessibility: контраст WCAG AA по умолчанию

- Тёмная тема: `--text-muted` `#687184` (3.32:1) → `#9099AD` (≥4.5:1 на панелях/ховере); `--accent-fg` белый на `#9875F5` (3.39:1) → тёмный `#0E0A1A` (5.75:1 на accent, 7.29:1 на hover, 4.54:1 на pressed).
- Светлая тема: `--text-muted` `#7C8597` (3.49–3.71:1) → `#5F687A` (4.91–5.60:1); accent-градация `#6C4ADF`/`#7652E8`/`#5E3DCB` с белым текстом (5.07–6.99:1 вместо hover 3.86:1).
- AI Assistant button переведён на тёмный текст `#0E0A1A` на осветлённом градиенте (≥4.5:1 во всех состояниях). `high_contrast` и `prefers-contrast: more` сохранены для дополнительного усиления; `large_targets` и `prefers-reduced-motion` без изменений.

### 1.5 Maintainability/QA: дробление SPA и JS-линтер

- `app-ui.js` (~131 КБ) разделён на три модуля по ответственности: `app-actions.js` (core UI actions), `app-menus.js` (menu bar/context menus/command palette), `app-panels.js` (rendering panels/timeline/inspector/AI/status/toasts). Итого SPA состоит из 8 classic-скриптов (`app-i18n`, `app-core`, `app-canvas`, `app-actions`, `app-menus`, `app-panels`, `app-dialogs`, `app-main`), `app.css` и HTML-оболочки (~23 КБ), без сборщика/внешних запросов; `web.rs` `APP_SCRIPTS`/`APP_JS` и `app.html` синхронизированы.
- Новый dependency-free `scripts/check-ui.mjs` (Node built-ins): проверяет ссылки shell на `/app.css` и `/app-*.js`, отсутствие inline `<style>`/`<script>` и remote URL, совпадение порядка и состава скриптов с `web.rs APP_SCRIPTS`, синтаксис каждого JS через `node:vm.Script`, запрет `eval`/`new Function`, баланс скобок CSS и отсутствие `@import`/remote `url()`. Запускается в `scripts/check.ps1`, `scripts/check.sh` и CI-шаге `UI assets lint` на всех ОС.

### 1.6 Performance/QA: release-пороги B10/B12

- `p8_benchmarks` теперь использует два набора бюджетов медианы: debug (500/300/300/400/400/600 мс) и **release** (150/100/100/150/150/200 мс); печатает профиль (`debug`/`release`) и `PASS/FAIL`. В CI добавлен шаг `cargo test --release --locked -p pixora-desktop --test p8_benchmarks -- --ignored --nocapture` на Ubuntu.
- Локальные замеры: debug медианы 21.1–77.4 мс, release медианы 1.29–13.10 мс (release-бюджеты с запасом ~15–20×).

## 2. Проверки

- `scripts/check.ps1` — **All checks passed** (`cargo fmt --check`, `node scripts/check-ui.mjs`, `cargo clippy -D warnings`, workspace tests, `cargo doc`).
- Workspace tests — **559 passed, 0 failed, 10 ignored** (было 552; +7 новых тестов: p13 rate limit, p9 recovery history, p24 GIF import ×3, core GIF interlace, p23 autosave).
- `p8_benchmarks` — 6/6 PASS в debug и 6/6 PASS в release.
- `p22_browser_smoke` — passed (реальный headless браузер: split-SPA модули, CSP, Accessibility-настройки).
- `node scripts/check-ui.mjs` — `UI assets OK: 8 scripts (...), app.css (...), shell ...`.
- `bash -n scripts/package.sh`, `bash -n scripts/update.sh` — OK.

## 3. Что остаётся для буквальных 10/10 (внешние / инфраструктурные)

1. **Подпись кода и нотаризация** (Windows Authenticode/EV, Apple Developer ID + notarization, Linux signing) — нужны сертификаты/аккаунты; установщики и архивы остаются unsigned.
2. **Фоновое/тихое автообновление внутри приложения** — portable updater `update.ps1`/`update.sh` обновляет бандл по ручному запуску; для silent self-update нужны подписанные артефакты, канал обновлений и политика отката.
3. **Гигиена GitHub-аккаунта** — ротация ранее засвеченного PAT и подтверждение email (без этого `git push` тегов отклоняется 403).
4. **Остаточные P1-пробелы (не блокируют локальное использование):** PNG-writer 16-bit/Adam7 и адаптивные PNG-фильтры; параллельная/потоковая компрессия; фоновые задачи экспорта/сохранения с прогрессом/отменой; live-события `tool_pointer`/playback/view-intent; `.pkg`/AppImage; дисковый Artifact Store; macOS runner GitHub Actions периодически ставит jobs в очередь.
