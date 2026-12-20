# Pixora Desktop — краткое руководство пользователя (актуально для 1.0 / P10)

## Запуск

**Нативное окно ОС (рекомендуется, P10-02):** `pixora-desktop-native` открывает ту же SPA в отдельном нативном окне с системным WebView (WebView2 на Windows, WKWebView на macOS, WebKitGTK на Linux) — без браузерных вкладок и адресной строки:

```powershell
cargo run -p pixora-adapter-native -- --workspace C:\path\to\art --port 0
# или готовый бинарь из бандла:
.\pixora-desktop-native.exe --workspace C:\path\to\art --port 0
```

В stdout печатаются URL вида `http://127.0.0.1:<port>/#token=<токен>`, строка attach для MCP и `Pixora Desktop native window: Pixora Desktop`. Закрытие окна останавливает встроенный сервер и удаляет discovery-файл attached RPC. Параметры: `--workspace <dir>`, `--bind <127.0.0.1|[::1]>`, `--port <0..65535>`, `--token <≥16 символов>`, `--no-mcp-attach`, `--recovery-dir <dir>`, `--version`, `--help`.

**Веб-вариант / app-mode окно (P10-01):** `pixora-desktop` поднимает только loopback web-shell и печатает URL; с флагом `--app-window` он открывает UI в отдельном окне установленного Chromium (Edge/Chrome/Chromium, `--app` + выделенный профиль):

```powershell
cargo run -p pixora-desktop -- --workspace C:\path\to\art
cargo run -p pixora-desktop -- --port 0 --log-level warn --app-window
```

Веб-вариант: откройте напечатанный URL в браузере. Токен передаётся в fragment (`#token=...`) и отправляется в заголовке `X-Pixora-Token` только на loopback API; сервер слушает только `127.0.0.1`/`[::1]`.

Вторая строка stdout (когда включён attached AppHost RPC, по умолчанию) — готовая команда для MCP-агента: `Pixora Desktop MCP attach: pixora-mcp --attach <instance_id>`. Через неё MCP-клиент подключается к этому запущенному Desktop и работает с теми же документами, lease, событиями и staged-предпросмотром (подробности — в [`P9_RELEASE_GUIDE.md`](P9_RELEASE_GUIDE.md) §3.3).

Параметры CLI: `--workspace <dir>` (writable workspace root, по умолчанию текущий каталог), `--bind <127.0.0.1|[::1]>`, `--port <0..65535>` (0 — свободный порт), `--token <≥16 символов>`, `--log-level warn|info|error`, `--no-mcp-attach` (отключить attached AppHost RPC), `--recovery-dir <dir>` (каталог журнала восстановления; по умолчанию `PIXORA_RECOVERY_DIR` или `<temp>/pixora-desktop/recovery`), `--app-window` (открыть UI в отдельном окне приложения через установленный Edge/Chrome/Chromium в режиме `--app` с выделенным профилем; браузер можно задать через `PIXORA_DESKTOP_BROWSER`, каталог профиля — через `PIXORA_DESKTOP_APP_PROFILE_DIR`), `--version`, `--help`.

Пример запуска в отдельном окне:

```powershell
cargo run -p pixora-desktop -- --workspace C:\path\to\art --port 0 --app-window
```

В режиме `--app-window` после строк URL и attach печатается `Pixora Desktop app window: launched via <браузер>`; если Chromium не найден, выводится предупреждение в stderr, а сервер продолжает работать — откройте напечатанный URL вручную. Окно приложения закрывается независимо от сервера; сервер останавливается по `Ctrl+C`.

По умолчанию CLI включает crash-recovery journal: при каждом изменении документа в каталоге журнала лежит снимок, который переживает аварийное завершение Desktop.

## Интерфейс

> Интерфейс обновлён в post-1.0 UX refresh: собственные SVG-иконки, панель масштаба на холсте, подсказки и бейджи горячих клавиш, обновлённые стартовый экран, панели и диалоги. Кнопка с клавиатурой в верхней панели или клавиша `?` открывает окно со всеми горячими клавишами.

- **Меню:** New, Open, Save, Save as…, Export…, Undo, Redo, Settings, Help (recovery), а также кнопка «Горячие клавиши» (`?`). Команды недоступны, если мешает AI-lease, нет документа или нечего отменять.
- **Панель масштаба на холсте:** `−` / `+` (шаг масштаба), процент, «Вписать» (`Ctrl+0`), `100%`, переключатели «Сетка» и «Onion skin»; подсказка внизу холста напоминает про ЛКМ, СКМ/Alt и колесо. Колесо мыши масштабирует вокруг курсора, `Ctrl+ +/−` — вокруг центра, средняя кнопка или `Alt`+drag — панорамирование.
- **Вкладки документов:** переключение, индикатор несохранённых изменений (●/✓), признак AI-lease; закрытие изменённого документа спрашивает подтверждение.
- **Стартовый экран:** создать документ, открыть файл из workspace root, открыть настройки.
- **Холст (Canvas View):**
  - левая кнопка — текущий инструмент; средняя кнопка или `Alt`+drag — панорамирование;
  - колесо мыши — зум вокруг курсора; инструмент «Масштаб» (`Z`) — зум по клику;
  - сетка, рамка выделения, предпросмотр фигуры, курсор кисти и рамка AI staged отображаются оверлеями;
  - отмена активного жеста — `Esc` (изменения жеста откатываются).
- **Инструменты (слева сверху):** `B` карандаш, `E` ластик, `I` пипетка, `G` заливка, `L` линия, `U` прямоугольник, `Shift+U` залитый прямоугольник, `O` эллипс, `Shift+O` залитый эллипс, `M` выделение, `V` перемещение, `Z` масштаб. Tool Options: размер кисти, непрозрачность, режим чернил (normal/copy), форма кисти (square/circle/pixel), операция выделения (replace/add/subtract/intersect), режим Move (auto/pixels/cel), tolerance, contiguous, sample merged.
- **Слои:** выбор активного слоя, создание слоя/группы, переименование, видимость, блокировка, непрозрачность/режим наложения/clipping (Properties), перемещение, удаление с подтверждением.
- **Палитра:** FG/BG-свотчи, swap (`⇄`), выбор цвета как FG (Shift+клик — BG), добавление/изменение/удаление записи, создание палитры для кадра (для indexed-документов выбор записи задаёт `palette_index`).
- **Таймлайн:** выбор кадра, создание/дублирование/удаление (с подтверждением)/длительность кадра, теги (создание/удаление), cel-сетка (клик по ячейке выбирает слой и кадр), playback: play/pause/stop/шаг, скорость, режим (once/loop/loop_tag/all_frames), onion skin (кадры до/после, тип merge/red_blue_tint, позиция behind/in_front — в настройках).
- **Properties:** имя/видимость/блокировка/clipping слоя, opacity/blend, длительность кадра, выделение (clear/invert/delete content с подтверждением).
- **Status Bar:** координаты курсора, zoom %, активный слой, кадр, ревизия и сохранён/изменён, состояние lease (свободно / AI редактирует / ваш жест), задачи.
- **AI Activity:** баннер активной AI-транзакции с меткой, кнопками «Забрать управление» (takeover: отзывает lease, незакоммиченные изменения AI теряются после подтверждения) и «Предпросмотр AI» (staged preview). Ниже — задачи и их статус, недавние действия AI (Undo AI доступен только для верхней записи, созданной AI) и ошибки.

## Горячие клавиши

| Комбинация | Действие |
|---|---|
| `Ctrl+N` / `Ctrl+O` / `Ctrl+S` / `Ctrl+Shift+S` / `Ctrl+E` | новый / открыть / сохранить / сохранить как / экспорт |
| `Ctrl+Z` / `Ctrl+Y` (или `Ctrl+Shift+Z`) | отменить / повторить |
| `Delete` / `Backspace` | удалить содержимое выделения (с подтверждением) |
| `Space` | play/pause |
| `,` / `.` | шаг на кадр назад / вперёд |
| `Esc` | отмена жеста или закрытие диалога |

Во время AI-транзакции (`lease holder.kind = mcp/system`) инструменты, undo/redo, сохранение и изменение документа блокируются с сообщением `WRITE_LEASE_HELD`; zoom/pan, playback и панели остаются доступны. После commit/rollback/takeover редактирование разблокируется автоматически.

## Диалоги

- **New document** — размер, цветовой режим (rgba/indexed/grayscale), имя.
- **Open** — File Browser по workspace roots (папки/файлы `.pixora`, `.png`, `.ase`, палитры, `.json`), добавление нового root по пути; выход за root запрещён.
- **Save as…** — относительный путь внутри root, подтверждение перезаписи.
- **Export…** — PNG / GIF / Sprite Sheet + JSON / JSON metadata / ASE, путь (пусто — артефакт), overwrite, scale, раскладка листа/колонки/padding/data_format, loop/max colors, pretty/include_cels; кнопка Preview строит превью выбранного варианта.
- **Settings** — тема (dark/light/system), язык (ru/en), масштаб UI (0.75–2.0), высокий контраст, уменьшение анимаций, сетка, onion skin (вкл/кадры до/после/тип/позиция), подтверждения, workspace roots; профиль MCP и политика подтверждений отображаются справочно; блок **Attached AppHost** показывает `instance_id`, endpoint и команду `pixora-mcp --attach <instance_id>` (без токена) либо `disabled`, если RPC отключён флагом `--no-mcp-attach`.
- **Recovery** («Восстановление»; открывается кнопкой **Help** в меню) — список записей crash-recovery journal: название, ревизия, размер и исходный путь сохранённого файла (если был). Кнопка **Restore** открывает восстановленный документ новой **несохранённой** вкладкой (свежая история, без привязки к исходному файлу; исходный файл на диске не перезаписывается — сохраните документ через Save as…/Save). Кнопка **Discard** удаляет запись без восстановления. Если журнал пуст, показывается сообщение «Recovery journal is empty: nothing to restore.». Запись автоматически удаляется после сохранения или закрытия изменённого документа (а также при откате undo к сохранённому состоянию).

## Ограничения текущей версии

- Desktop UI работает как in-process контроллер + локальный loopback web-shell. Доступны три способа показа: браузер по URL (`pixora-desktop`), app-mode окно установленного Chromium (`pixora-desktop --app-window`) и нативное окно ОС `pixora-desktop-native` с системным WebView (WebView2 на Windows — входит в Windows 10/11 с Edge; WKWebView на macOS; WebKitGTK на Linux). Собственного GPU-UI (вариант C `IADR-0011`) нет — контент рендерит WebView. `pixora-desktop-native.exe` — console-subsystem бинарь: при запуске из Проводника может появиться окно консоли; Linux/macOS-рантайм нативного окна локально не проверялся (Windows-прогон + CI-сборка). Автоматизированный браузерный E2E smoke не реализован (проверяются Rust-тесты handler/TCP/CLI/SPA-контракта, golden Canvas и ручной E2E Desktop+MCP).
- Для агента используйте `pixora-mcp --transport stdio --attach <instance_id|auto>` (общий AppHost с Desktop) либо автономный `pixora-mcp --transport stdio --headless` / `--transport http` (встроенный headless AppHost). Легаси-протокол MCP `2025-11-25`, долгоживущие HTTP SSE и фоновые задачи файлового экспорта не поддерживаются.
- Холст и PNG-кодирование — CPU-реализация (stored DEFLATE без реального LZ77/fixed-Huffman); на больших холстах и в debug-сборке возможны задержки, файлы крупнее оптимальных. PNG без 16-bit/Adam7, GIF только экспорт.
- Релизный бандл (`scripts/package.ps1` / `scripts/package.sh`) переносимый и **unsigned** (без ОС-инсталлятора и подписи); проверяйте `SHA256SUMS.txt`.
- Recovery journal хранит только последний снимок на документ (без WAL/нескольких поколений и троттлинга); каталог журнала должен принадлежать одному запущенному экземпляру Desktop.
- Кастомные IME/drag-and-drop и полноценная виртуализация списков не реализованы (см. `P9_CORE_REPORT.md` §5 и `P8_CORE_REPORT.md` §5).
