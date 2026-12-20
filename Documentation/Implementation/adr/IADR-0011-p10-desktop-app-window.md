# IADR-0011 — Решения P10: app-mode окно Desktop и оценка перехода к нативному окну

- **Статус:** Accepted (20.12.2026)
- **Этап:** P10 — Desktop App Window (post-1.0)
- **Основание:** [`P9_CORE_REPORT.md`](../P9_CORE_REPORT.md) §5, [`IADR-0009`](IADR-0009-p8-desktop-ui-decisions.md), [`IADR-0010`](IADR-0010-p9-integration-hardening-release.md), `Documentation/Architecture/17_UI_ARCHITECTURE.md`
- **Связанные решения:** `IADR-0009` (Desktop UI как in-process контроллер + loopback web-shell), `IADR-0010` (остаточные ограничения 1.0, включая отсутствие нативного окна)
- **Обновление (20.12.2026):** решение §2.2 об отложенной реализации нативного окна пересмотрено — вариант B (WebView2/`wry` поверх текущей SPA) реализован в [`IADR-0012`](IADR-0012-p10-native-window-adapter.md) (отдельный крейт `pixora-adapter-native`, бинарь `pixora-desktop-native`); `--app-window` остаётся как лёгкая альтернатива/fallback.

## 1. Контекст

Pixora 1.0 поставляет `pixora-desktop.exe` — нативный Rust-процесс, который поднимает loopback web-shell со встроенной SPA и печатает URL с токеном. Пользователь открывает UI в браузере: это работает офлайн и без внешних зависимостей, но выглядит как вкладка браузера, а не как отдельное приложение. Владелец проекта попросил приблизить Desktop к отдельному окну.

Ограничения проекта, действующие на момент решения:

- нулевые внешние зависимости (никаких crates.io-крейтов) во всех workspace-крейтах;
- `#![forbid(unsafe_code)]` во всех крейтах;
- `pixora-desktop` зависит только от `pixora-app` + `pixora-observability` (dev — `pixora-testkit`), в `src` запрещены `pixora-core`/`pixora-mcp`/`std::process::Command` (archtest);
- loopback-only сеть и токен в fragment URL.

## 2. Решения

### 2.1. P10-01: app-mode окно через установленный Chromium (`--app-window`)

- **Модуль:** `crates/pixora-desktop/src/app_window.rs` — единственное место в `pixora-desktop`, где разрешён `std::process::Command`. Archtest `desktop_sources_use_application_api_only` обновлён: `process::Command`, `process::{`, `Command::new` запрещены во всех файлах `src`, кроме `app_window.rs`; `pixora_core`/`pixora_mcp`/`pixora_testkit` запрещены по-прежнему везде.
- **Механизм:** модуль определяет установленный Chromium-браузер и запускает его с аргументами:
  `--app=<loopback-url>`, `--user-data-dir=<profile>`, `--no-first-run`, `--no-default-browser-check`, `--window-size=1440,900`.
  URL берётся из `WebServer::url()` (loopback-адрес + токен в fragment); браузер получает его напрямую, минуя печать/копирование пользователем.
- **Поиск браузера:** приоритет Edge → Chrome → Chromium. Windows: `%ProgramFiles(x86)%`, `%ProgramFiles%`, `%LocalAppData%` (`msedge.exe`, `chrome.exe`, Chromium); macOS: `~/Applications` и `/Applications`; Linux: поиск в `PATH` (`microsoft-edge`, `microsoft-edge-stable`, `google-chrome`, `google-chrome-stable`, `chromium`, `chromium-browser`).
- **Override:** `PIXORA_DESKTOP_BROWSER` задаёт явный исполняемый файл и является авторитетным (несуществующий путь не подменяется автоопределением — выводится предупреждение); `PIXORA_DESKTOP_APP_PROFILE_DIR` задаёт каталог выделенного профиля (по умолчанию `<temp>/pixora-desktop/app-profile`). Каталог профиля создаётся только после успешного выбора браузера.
- **CLI:** флаг `--app-window` (без значения; значение → exit 2). Поведение по умолчанию не меняется: без флага exe печатает URL и строку attach, браузер не запускается (важно для CI/тестов/headless-окружений). С флагом после строк URL/attach печатается `Pixora Desktop app window: launched via <browser>`; при недоступности браузера/ошибке запуска выводится предупреждение в stderr `pixora-desktop: app window unavailable (...); open the URL above in a browser`, сервер продолжает работать.
- **Запуск дочернего процесса:** `Stdio::null()` для stdin/stdout/stderr (браузер не наследует пайпы родителя), на Windows `CREATE_NO_WINDOW` (0x0800_0000) через безопасный `std::os::windows::process::CommandExt::creation_flags`, дочерний процесс переиспользуется фоновым потоком `pixora-app-window` (`child.wait()`), сервер не блокируется. Выделенный `--user-data-dir` изолирует окно приложения от основного профиля браузера пользователя (отдельная сессия, без конфликтов с уже открытым браузером).
- **Тесты:** unit-тесты в `app_window.rs` (аргументы `--app=`/`--user-data-dir=`/`--window-size=1440,900`, состав `Command`, приоритет кандидатов, авторитетность override, формат кандидатов платформы); интеграционные `crates/pixora-desktop/tests/p10_app_window.rs` (help/ошибка `--app-window=1`; fallback при несуществующем `PIXORA_DESKTOP_BROWSER` с предупреждением и работающим `HTTP 200`; запуск с безвредным `where.exe`/`/bin/true` — строка `launched via`, создание каталога профиля, `HTTP 200`). Реальный браузер в автотестах не открывается.

### 2.2. Нативное окно ОС: оценка вариантов (реализация отложена)

| Вариант | Что даёт | Зависимости / `unsafe` | Объём и риски | Вывод |
|---|---|---|---|---|
| **A. App-mode Chromium** (реализовано в P10-01) | Отдельное окно без вкладок/адресной строки, выделенный профиль, изоляция от браузера пользователя | 0 внешних крейтов, 0 `unsafe`; нужен установленный Edge/Chrome/Chromium | ~300 строк + тесты; нет управления жизненным циклом окна и своей иконки | **Выбрано сейчас**: быстрый результат без нарушения ограничений |
| **B. WebView2/`wry` поверх текущей SPA** | Нативное окно ОС со встроенным webview (WebView2 на Windows, WKWebView на macOS, WebKitGTK на Linux), переиспользует всю SPA и loopback-сервер | Внешние крейты (`wry`/`tao`); `unsafe` внутри зависимостей и, возможно, в `pixora-desktop`; системные пакеты `webkit2gtk` на Linux CI | Средний: хост-окно + поток сервера + обработка закрытия; сохраняет `pixora-core`/`pixora-app`/`pixora-mcp` без изменений; размер бинаря растёт | **Рекомендуемый кандидат** при пересмотре правил зависимостей/`unsafe` |
| **C. Полностью нативный GPU-UI** (`winit` + `wgpu`/`softbuffer` + свой UI-слой) | Максимальный контроль, нет web-рендерера | Внешние крейты + `unsafe` | Очень большой: переписывание Canvas/панелей/диалогов/тем/i18n; дублирование логики с SPA | Не рекомендуется в обозримой перспективе |
| **D. Прямой Win32/WebView2 COM FFI без крейтов** | Нативное окно без внешних зависимостей | `unsafe` + Windows-only + ручной COM/WebView2Loader | Высокая стоимость поддержки и риск ошибок; не кроссплатформенно | Не рекомендуется |

**Решение:** в P10-01 ограничения не пересматриваются — реализуется вариант A. Переход к нативному окну (вариант B как первый кандидат) требует отдельного явного решения владельца проекта о снятии хотя бы одного из ограничений:
- разрешить внешние крейты (сеть/вендоринг, обновление lock-файла, рост бандла, системные зависимости на Linux), и/или
- разрешить `unsafe` в `pixora-desktop` (или выделить отдельный launcher-крейт вне `forbid(unsafe_code)`).

До такого решения `--app-window` остаётся поддерживаемым путём для отдельного окна, а вариант B описан в `P10_PLAN.md` (P10-02) как готовый к оценке/спайку.

## 3. Последствия и ограничения

- Пользователь получает отдельное окно приложения командой `pixora-desktop --app-window` (или `PIXORA_DESKTOP_BROWSER` для явного выбора браузера); без флага поведение 1.0 не меняется.
- App-mode окно — всё ещё рендерер Chromium: без установленного Edge/Chrome/Chromium работает только fallback на URL; собственной иконки/заголовка окна, безрамочного режима и единого экземпляра приложения нет.
- Закрытие окна приложения не завершает сервер (`pixora-desktop` продолжает работать до `Ctrl+C`); сервер и браузер живут независимыми процессами. Выделенный профиль хранится в `<temp>/pixora-desktop/app-profile` и не очищается автоматически.
- Archtest-исключение для `app_window.rs` узкое: только запуск локального браузера с loopback URL; файловый I/O документов, сеть и доступ к ядру в модуле отсутствуют.
- Остаточные ограничения 1.0 (stored DEFLATE, отсутствие нативного окна, unsigned-бандл, ограничения P6/P7, один снимок recovery) сохраняются; см. [`P9_CORE_REPORT.md`](../P9_CORE_REPORT.md) §5.

## 4. Ссылки

- План: [`P10_PLAN.md`](../P10_PLAN.md)
- Предыдущие решения: [`IADR-0009`](IADR-0009-p8-desktop-ui-decisions.md), [`IADR-0010`](IADR-0010-p9-integration-hardening-release.md)
- Пост-1.0 направления: [`P9_CORE_REPORT.md`](../P9_CORE_REPORT.md) §5, [`20_EXTENSIBILITY.md`](../../Architecture/20_EXTENSIBILITY.md)
