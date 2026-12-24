# Оценка готовности продукта Pixora

- **Дата оценки:** 24.12.2026
- **База:** `main` после релиза `v1.1.0` (`047317c`), PR #18 (`09a70dc`), PR #19 (`b57c2b9`), docs-коммитов `99a30b3`/`89b3fa6` и Readiness Round 2 (`READINESS_ROUND_2_REPORT.md`)
- **Обновление 1.1.0:** Creative Studio UI, UX Polish (18 исправлений), версия `1.1.0`, README с реальными скриншотами; GitHub Release `v1.1.0` опубликован с Windows-, Linux- и macOS-архивами, unsigned-установщиками (NSIS `.exe`, `.deb`, `.dmg`), `release-archives.sha256` и release notes; тег `v1.1.0` указывает на `047317c`.
- **Post-1.1.0:** accessibility-режим (`large_targets`, `high_contrast`, `prefers-contrast`/`prefers-reduced-motion`), разделение SPA на встроенные ассеты, интерактивный native E2E (`--smoke`), debug-пороги B10/B12 в CI, publish-job и установщики/updater (NSIS/dmg/deb + `update.ps1`/`update.sh`).
- **Readiness Round 2:** CSP и security-заголовки web-shell; общий rate limit attached RPC (600/10 с по умолчанию, `RATE_LIMITED`); recovery journal с историей до 5 ревизий на документ + восстановление/удаление ревизий в UI; автосохранение документов с путём на диске (`autosave_enabled`, 60 с по умолчанию); импорт анимированного GIF (interlaced/transparency/disposal/лимиты); дефолтные токены WCAG AA; `app-ui.js` разделён на `app-actions`/`app-menus`/`app-panels` (8 модулей) + `scripts/check-ui.mjs`; release-бюджеты B10/B12 в CI.
- **Метод:** аудит кода, тестов, бенчмарков, упаковки и документации; локальный прогон `scripts/check.ps1` (fmt, UI lint, clippy `-D warnings`, workspace tests, doc), `p22_browser_smoke` (реальный Edge/Chrome headless, включая accessibility), `p8_benchmarks` debug и release (6/6 PASS каждый), `pixora-desktop-native --smoke` (WebView2 `ok`, CI Windows/Linux Xvfb/macOS), упаковка и проверка бандлов/установщиков. Это внутренняя оценка команды реализации; внешние пользовательские исследования/бета-тесты не проводились.

## 1. Итоговый вердикт

**Pixora 1.1.0 — зрелый Release Candidate, готовый к локальному использованию и early-adopter распространению; для публичного GA остаются внешние блокеры: подпись кода/нотаризация, фоновое (silent) автообновление и гигиена GitHub-аккаунта (ротация токена, подтверждение email).**

- **Ядро, Application API, MCP и AI-контур:** **9.2/10** — 559 тестов, archtests 12/12, GIF import, recovery history, стабильные контракты, 68 MCP-инструментов.
- **Desktop UI и UX:** **9.5/10** — Creative Studio, WCAG AA контраст по умолчанию, accessibility-режим `large_targets`/`high_contrast`/`prefers-*`, 8 SPA-модулей + JS-линтер, реальные скриншоты.
- **Форматы файлов:** **9.2/10** — `.pixora`, PNG (16-bit/Adam7 import), ASE, GIF export и **import** (анимированный, interlaced, disposal/transparency, лимиты), спрайт-листы, JSON, палитры; PNG writer остаётся 8-bit/filter 0.
- **Дистрибуция и релиз-инженерия:** **8.2/10** — Windows/Linux/macOS архивы + unsigned-установщики NSIS/dmg/deb + portable updater + `release-archives.sha256` в GitHub Release; release workflow собирает 3 ОС и публикует ассеты; без подписи кода и silent auto-update.
- **Безопасность:** **9.0/10** — loopback-only, CSP/security-заголовки, capability-токены, общий rate limit attached RPC, audit, path-jail, `forbid(unsafe_code)`; нужны подпись бинарей и ротация токена/подтверждение email.
- **Качество и производительность:** **9.1/10** — browser E2E + интерактивный native smoke на 3 ОС, debug+release пороги B10/B12 в CI, UI-линтер; остаются CPU-синхронная компрессия и фоновые задачи экспорта.

**Итоговая оценка:** **9.2/10** — локальное использование **9.5/10**, публичный GA **8.5/10**. Буквальные **10/10** недостижимы без подписи кода/нотаризации, silent auto-update и подтверждения email/ротации токена (внешние действия).

## 2. Матрица готовности

| Направление | Оценка | Что подтверждено | Основные пробелы |
|---|---|---|---|
| Ядро (модель, пиксели, цвет, история, рендер, анимация, инструменты) | 9.2 | CoW-тайлы 64×64, 19 blend-режимов, undo/redo/checkpoint’ы, linked cels, playback, 12 инструментов, golden’ы рендера | Очень большие документы и многопоточная композиция не оптимизированы |
| Application API | 9.2 | 126+ операций, единый реестр разрешений/подтверждений, lease/TTL, идемпотентность, two-phase Phase A/B/C, audit, GIF import, recovery history | In-memory документы/история/артефакты/аудит между перезапусками (переносится `.pixora` + recovery journal/autosave) |
| MCP-адаптер и AI Context | 9.2 | 68 инструментов, stdio + Streamable HTTP, attached RPC, MRTR/подтверждения, rate limit, resources/prompts, context/delta/diff/inspect, `plan_operations`, live-уведомления, E2E/fault-matrix | Нет live-событий для `tool_pointer`/playback/view; фоновые Tasks только для `apply_operations` |
| Форматы файлов | 9.2 | `.pixora` v1.0, реальный DEFLATE, PNG 8/16-bit + Adam7 reader, ASE, GIF export + import (animated/interlaced/disposal/transparency), спрайт-листы, JSON, палитры | PNG writer 8-bit/filter 0/non-interlaced; нет 16-bit/Adam7 writer и адаптивных фильтров; импорт GIF без сохранения исходных палитр; синхронная компрессия |
| Desktop UI (`pixora-desktop` + native) | 9.5 | 8 встроенных JS-модулей + CSS + shell, `check-ui.mjs`, ru/en, темы, WCAG AA контраст по умолчанию, `high_contrast`/`large_targets`/`reduce_motion`/`prefers-*`, Canvas View LRU, панели/таймлайн/AI Activity, диалоги, loopback web-shell с CSP/заголовками, `--app-window`, нативное окно (WebView2/WKWebView/WebKitGTK), Phase B preview/canvas, single-instance, browser E2E + интерактивный native `--smoke` на 3 ОС | Без сборщика/минификации JS; эвристика инкрементального reducer по `dirty`; минимальная виртуализация списков; фоновых задач экспорта с прогрессом/отменой нет |
| Производительность | 8.8 | B10/B12 debug- и release-бюджеты в CI (release 100–200 мс; локально 1.3–13.1 мс), двухфазный preview/Canvas View без удержания общего lock, детерминированный DEFLATE, лимиты кэшей | Пороговые значения намеренно свободные; CPU-композитор и PNG-кодирование без параллелизма/стриминга; `get_render_tiles`/`TileCache` в Phase A под lock |
| Безопасность | 9.0 | Loopback-only bind/Host/Origin, CSP (`script-src 'self'`, `object-src 'none'`, `frame-ancestors 'none'`), X-Frame-Options/Referrer-Policy/COOP/CORP/Permissions-Policy, per-run токен, capability-профили, constant-time, общий rate limit attached RPC (600/10 с, `RATE_LIMITED`), path-jail/симлинки, атомарная запись, лимиты, redaction/audit, prompt-injection тесты, `#![forbid(unsafe_code)]` | Нет подписи бинарей/установщиков; нужна ротация засвеченного GitHub PAT и подтверждение email; attached RPC — loopback TCP JSON-lines (не named pipe/UDS) |
| Надёжность/восстановление | 9.0 | Crash-recovery journal: последний снимок + до 5 архивных ревизий на документ, восстановление/удаление ревизий (API + Recovery UI); автосохранение документов с путём на диске (`autosave_enabled`, 5..=3600 с, по умолчанию 60 с); восстановление повреждённых `.pixora`, идемпотентность, graceful shutdown, single-instance lock | История ограничена 5 ревизиями; нет полноценного WAL/поколений и троттлинга journal-записей; дискового Artifact Store нет |
| Тестирование и CI | 9.4 | **559 passed, 0 failed, 10 ignored** (workspace), archtests **12/12**, golden PNG/Canvas/onion, `scripts/check.ps1` (fmt + UI lint + clippy + tests + doc), `p22_browser_smoke` (CSP, split-SPA, accessibility), интерактивный native `--smoke` на Windows/Linux Xvfb/macOS (CI #110), debug+release пороги B10/B12 на Ubuntu, recovery/GIF/rate-limit/autosave тесты; Windows/Ubuntu CI зелёные | macOS runner периодически ставит jobs в очередь/отменяет без runner’а (инфраструктура GitHub); browser smoke требует установленный Chromium (иначе skip) |
| Дистрибуция и релиз | 8.2 | GitHub Release `v1.1.0`: Windows/Linux/macOS архивы, NSIS `.exe`, `.deb`, `.dmg`, `release-archives.sha256` (6 файлов), release notes; `package.ps1`/`package.sh` + `update.ps1`/`update.sh`; release workflow: 3 ОС, NSIS, publish-job для тегов | Артефакты и установщики **unsigned**; portable updater по ручному запуску (нет silent in-app auto-update); нет AppImage/pkg; post-1.1.0 правки в `main` не входят в тег `v1.1.0` |
| Документация | 9.2 | README с реальными скриншотами, release notes, отчёты Stage 10–15/UI/UX, `POST_1_1_0_READINESS_REPORT.md`, `READINESS_ROUND_2_REPORT.md`, актуальные ограничения | Оценка готовности внутренняя, без внешних UX-исследований |
| Сопровождаемость | 9.3 | Чистые границы крейтов; SPA разделена на 8 модулей + CSS + HTML-оболочку; `APP_SCRIPTS`/`APP_JS`; dependency-free JS/CSS/manifest линтер `scripts/check-ui.mjs` в CI | Нет сборщика/минификации JS; `app-panels.js` остаётся крупнейшим модулем (~75 КБ) |

## 3. Что уже закрыто после 1.0

- **Stages 1–15:** MCP hardening, реальный DEFLATE, Phase B preview/canvas, single-instance, форматы (PNG 16-bit/Adam7 reader, GIF dither/diff), browser smoke E2E, CI-упаковка и native window smoke.
- **1.1.0:** Creative Studio UI redesign, UX polish, версия `1.1.0`, README со скриншотами, Windows/Linux/macOS архивы и GitHub Release `v1.1.0`.
- **Post-1.1.0:** accessibility-режим, разделение SPA, интерактивный native E2E, debug-пороги B10/B12, unsigned-установщики NSIS/dmg/deb, portable updater и publish-job.
- **Readiness Round 2:** CSP/security-заголовки, общий rate limit attached RPC, recovery history (5 ревизий) + autosave, GIF import, WCAG AA контраст по умолчанию, 8 SPA-модулей + JS-линтер, release-пороги B10/B12.

## 4. Блокеры для публичного GA (P0)

1. **Подпись кода и нотаризация.** Нужны сертификаты (Windows Authenticode/EV, Apple Developer ID + notarization, Linux signing); установщики и архивы пока **unsigned**.
2. **Фоновое/тихое автообновление внутри приложения.** Portable updater `update.ps1`/`update.sh` требует ручного запуска; для silent self-update нужны подписанные артефакты, канал обновлений и политика отката.
3. **Гигиена аккаунта GitHub:** ротировать ранее попавший в вывод PAT (значение не воспроизводится) и подтвердить email (из-за неподтверждённой почты `git push` тега отклоняется 403; тег создан через API).

## 5. Рекомендуемые следующие шаги (P1)

- PNG-writer 16-bit/Adam7 и адаптивные PNG-фильтры (Sub/Up/Average/Paeth), параллельная/потоковая компрессия.
- Фоновые задачи `export_*`/`save_document`/`open_document` с прогрессом/отменой; live-события AI Context для `tool_pointer`/playback/view-intent.
- `.pkg`/AppImage, дисковый Artifact Store, полноценный WAL/поколения recovery journal с троттлингом.
- Дальнейшее дробление `app-panels.js` и опциональный offline-совместимый сборщик/минификатор SPA.

## 6. Вывод для принятия решения

- **Можно ли использовать Pixora сейчас локально?** Да: цикл «создать → рисовать/анимировать → GIF/PNG/ASE/.pixora → AI-агент через MCP → preview/diff/plan → guarded commit/undo → сохранить» покрыт тестами и приёмкой; Desktop UI и нативное окно работают на Windows (локально) и в CI Windows/Linux/macOS; доступны WCAG AA-темы, autosave, восстановление нескольких ревизий и импорт GIF.
- **Можно ли публиковать как GA-продукт сегодня?** Почти: релиз `v1.1.0` опубликован для Windows, Linux и macOS с установщиками и контрольными суммами; для GA не хватает подписи кода/нотаризации, silent auto-update и подтверждения email/ротации токена.
- **Что даст наибольший прирост готовности?** (1) сертификаты и подпись/нотаризация, (2) подписанный канал автообновления, (3) ротация токена и подтверждение email; после этого оценка достижимо приблизится к 10/10.
