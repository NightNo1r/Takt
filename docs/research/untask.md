# Можно ли взять Untask за основу

**Рекомендуемый первый шаг** — взять Untask за основу сравнения и выборочного переноса React. Проверить один и тот же пользовательский сценарий в Electron и Tauri на одном Mac. Полный перенос имеет смысл только при измеримом выигрыше, сохранении нужных возможностей и оправданной стоимости оставшейся работы. Если выигрыша нет, вариант с сохранением Electron требует явного согласования изменения базового стека.

На 1 декабря 2026 года исследован публичный снимок `mbenhard/untask` от 11 марта 2026 года, SHA `5564911474759563513307cef9b94f7c595d3631`, версия приложения в манифесте 0.2.1. Ниже зафиксированы результаты чтения кода и метаданных пакетов. Сборку и тесты Untask не запускали. Значения задержек, RAM, размера поставки и стоимости портирования пока неизвестны. [Снимок][tree] · [Манифест][pkg] · [Фиксация зависимостей][lock]

## Соответствие исходному ТЗ

| Область | Что реализовано в Untask | Что потребуется Smart Scheduler |
|---|---|---|
| Стек и упаковка | Electron 40.4.1, Electron Forge, React 19, TypeScript, Vite 5, Tailwind 4, Zustand, Radix, Vercel AI SDK, Zod, Drizzle и нативный Node-модуль better-sqlite3. Forge упаковывает миграции и отдельный Swift helper. README описывает сборку для macOS и отсутствие notarization. [Манифест][pkg] · [Forge][forge] · [README][readme] | Renderer частично переносим в WebKit. Electron main/preload, Node ABI, нативные модули, Forge, подпись и разрешения требуют собственной сборки. Память процессов Chromium и WebKit, время первого ввода и энергопотребление измерить на целевом Mac. |
| Quick Capture | Глобальный shortcut открывает панель поверх окон на активном дисплее. Панель фокусирует однострочный input. Команды для даты, тега и приоритета обрабатываются локально. Enter вызывает одну операцию `createTask`. Escape и новый payload сбрасывают форму. [Окно][win] · [Компонент][quick] · [Грамматика ввода][slash] · [Preload][preload] | Взять сценарии появления и возврата фокуса. Нужны многострочный ввод, долговечный черновик, отмена обработки, повтор после недоступности модели и предпросмотр нескольких действий. Русские даты разрешает домен с заданными часами и зоной. |
| Задачи и списки | Есть ручные задачи, подзадачи, редактирование, клавиатурные операции. Inbox фильтрует по статусу `inbox`, Today — по выставленному флагу `today`. Строка задачи зависит от Zustand, drag-and-drop, анимаций и модели Untask. [Inbox][inbox] · [Today][today] · [Строка][item] | Фильтры Inbox, Today, Upcoming и Overdue рассчитывает Rust по согласованным срокам. Показать следующее напоминание и его состояние. Нельзя скопировать Today и получить выборку по сегодняшней дате. |
| AI | Отдельный чат исполняет типизированные инструменты через сервисы задач. Есть режим подтверждения. По умолчанию выбран `auto`, удаление задачи и переписывание заметки требуют подтверждения. В Ollama читаются модели и признак tools. В адаптере прямого OpenAI задаётся ключ без пользовательского base URL. [Инструменты][tools] · [Политика][gate] · [Ollama discovery][detect] · [OpenAI][openai] | Общий контракт Ollama и OpenAI-compatible/LM Studio, проверка structured output для выбранной модели. Результат — пакет предложений. Rust валидирует его, запрашивает уточнение и коммитит принятый пакет один раз. Вне AI ручные операции должны работать автономно. |
| SQLite, поиск, архивы | БД в userData, WAL и foreign keys, миграции Drizzle. FTS5 для задач, заметок и сообщений, префиксный MATCH, триггеры синхронизации, пересоздание индексов на старте. В архиве с вложениями используется SQLite backup и удаление настроек с ключами. Локальная копия `.db` использует checkpoint и copyFile. [БД][db] · [Схема][schema] · [FTS][fts] · [Резервирование][backup] | Владелец соединения в Rust, собственные миграции и производный индекс. Проверить русские префиксы, е/ё, сбой транзакции, rebuild и время открытия большой базы. Для активной БД использовать согласованный snapshot и проверить восстановленную копию. |
| Напоминания и повторы | У задачи один `reminderOffset`. Планировщик держит таймеры и cooldown в памяти, ставит таймер до 24 ч, сканирует раз в час, пропускает уже прошедшее время. Показывает Electron Notification в момент выполнения callback. На старте таймеры создаются заново. Дата без времени означает 09:00. Повтор задачи рассчитывается при завершении по текстовому правилу. [Планировщик][sched] · [Тесты с mock Notification][sched-test] · [Даты][due] · [Повторы][rec] | Несколько напоминаний на задачу, отдельное повторение до завершения, snooze, устойчивый ID срабатывания, отмена и восстановление. Без процесса таймер Untask не сработает. Сон, перезапуск, DST и доставка ранее поставленного системного запроса требуют отдельной проверки. См. [надёжность уведомлений](notification-reliability.md). |
| Apple | Swift helper запрашивает доступ к Reminders и работает с EKReminder. Node-сервис ведёт mapping, отправляет и получает изменения, следит за EventKit и использует резервный опрос. Интеграция выключена по умолчанию. [EventKit][eventkit] · [Sync][sync] · [Настройки][defaults] | Это пример для будущей интеграции с Apple Reminders. Он не реализует календарные EKEvent или планирование UserNotifications. В MVP SQLite владеет задачей и расписанием, ОС принимает конкретные запросы доставки. Подключать внешний календарь после решения о владельце записей и конфликтах. |
| Приватность и фон | Значения по умолчанию выбирают OpenRouter и AI. Сам выбор провайдера ещё не означает отправку задачи. Чат собирает снимок задач и метаданных заметок. Удалённый адрес Ollama вызывает предупреждение в логе, keep_alive равен 30 мин. При недоступности safeStorage или ошибке шифрования ключ сохраняется открытым в настройках. Включённая проверка версий делает запрос к Cloudflare Worker с запасным GitHub API. [Настройки][defaults] · [Контекст][ctx] · [Ollama][ollama] · [Ключи][keys] · [Проверка версий][updates] | Локальный endpoint по умолчанию, отдельное согласие на удалённый, минимум контекста и управление временем удержания модели. Секреты хранить через Keychain либо запросить повторный ввод. Проверку обновлений и любую сеть проверять отдельно от отправки данных модели. |
| Перспектива | Есть заметки, чат, журнал и редактируемая память ассистента. Тесты клавиатуры и чек-лист покрывают конкретные сценарии, включая возврат фокуса, отмену и повтор после ошибок. [Память][mem] · [Ручная проверка][smoke] | Использовать сценарии как регрессионные примеры. История чата, редактор заметок, долговременная память и внешняя синхронизация увеличивают объём переносимого приложения и не входят в первый срез. |

## Что взять из интерфейса

| Кандидат | Зависимости и граница переноса |
|---|---|
| `src/renderer/components/ui/textarea.tsx`, `ui/Key.tsx` | Принимают React props и используют `cn`, который объединяет clsx и tailwind-merge. Достаточны для многострочного ввода и подсказки сочетания клавиш. Перенести только используемые CSS-переменные темы, проверить контраст и кириллицу в WebKit. [Textarea][textarea] · [Key][key-ui] · [cn][cn] · [Стили][styles] |
| `src/renderer/components/quick-add/TokenPopover.tsx`, `TokenHighlightOverlay.tsx` | Первый принимает массив подсказок и callback, второй импортирует функции парсера slash-команд. Подходят, если в продукте появится именно такой режим ввода. Вручную подключать парсер chrono-node и набор англоязычных статусов ради оформления не требуется. [Popover][token-pop] · [Overlay][overlay] · [Грамматика][slash] |
| `src/renderer/components/settings/SettingsRow.tsx`, `SegmentedControl.tsx` | Малосвязные элементы получают значения и обработчики через props. Подходят для настроек провайдера после проверки клавиатуры, озвучивания выбранного значения и русских подписей. [Строка настроек][row] · [Контрол][control] |
| `QuickAddApp.tsx`, `TodayView.tsx`, `TaskItem.tsx` | Переносить сценарий и внешний вид выборочно. Первый вызывает `window.quickAdd`, второй использует флаг Today и общие store, третий тянет store и сторонние библиотеки. В Tauri контроллер формы работает через узкие команды приложения. [Представление capture][quick] · [Today][today] · [TaskItem][item] |

### Происхождение и условия поставки

* Собственный код Untask опубликован по MIT, copyright 2026 Untask Contributors. При копировании существенных частей сохранить текст лицензии и copyright в поставке, зафиксировать SHA и список исходных файлов. Сам пилот обходится без логотипа, изображений и имени продукта Untask. [Лицензия][lic]
* `components.json` указывает shadcn/ui new-york и Lucide. У shadcn и Radix лицензия MIT. `button.tsx` импортирует Radix Slot и class-variance-authority 0.7.1 (Apache-2.0). У clsx 2.1.1 и tailwind-merge 3.4.1 лицензия MIT. При повторном использовании сохранить notices именно поставляемых компонентов. Для Lucide действует ISC, для перечисленных производных Feather дополнительно действует MIT. [Конфигурация][shad-config] · [Кнопка][button] · [shadcn][shad-lic] · [Radix][radix-lic] · [CVA 0.7.1][cva-meta] · [clsx][clsx-lic] · [tailwind-merge][tw-lic] · [Lucide и Feather][lucide]
* Снимок фиксирует девять семейств Fontsource: Geist, Geist Mono, DM Sans, Fira Code, IBM Plex Sans/Mono, Inter, JetBrains Mono и Manrope. В публичных npm-метаданных **каждой из зафиксированных версий** указана OFL-1.1. Geist происходит из проекта Vercel, Fontsource упаковывает файлы для локальной раздачи. Entrypoint Quick Add загружает только Latin/Latin Extended Geist, ленивые загрузчики остальных семейств тоже берут латинские поднаборы. Для первого среза достаточно системного шрифта macOS. При поставке шрифта приложить copyright и OFL конкретного пакета, проверить поднабор на «Ёж, съешь ещё». [Lockfile][lock] · [Quick Add fonts][fonts-quick] · [Загрузчики][fonts-load] · [Fontsource Geist][fontsource] · [Geist OFL][ofl] · [Пример метаданных зафиксированного пакета][font-meta]
* Редактор тянет BlockNote core/react/ariakit 0.46.2, все три пакета указывают MPL-2.0. Его перенос увеличивает граф зависимостей и добавляет условия распространения покрытых MPL файлов. Пилот многострочного ввода обходится нативным textarea. [BlockNote core][bn-core] · [React][bn-react] · [Ariakit][bn-aria] · [Условия MPL 2.0](https://www.mozilla.org/MPL/2.0/)

## Варианты и цена перехода

| Вариант | Что даёт | Основная стоимость и условие выбора |
|---|---|---|
| Сохранить Electron, форк Untask | Сразу доступны desktop-оболочка, UI и ручной CRUD. Можно исправлять конкретные пробелы без смены runtime. | Заменить ненадёжное планирование, семантику времени и AI capture, пересмотреть облачные defaults. Поддерживать Electron, нативный Node ABI и упаковку Swift. Вариант разумен, если проходит SLO и пользователь одобряет изменение стека. |
| Tauri с выборочным переносом React | Сохраняет наиболее дешёвые UI-части и клавиатурные сценарии. Позволяет проектировать команды, SQLite и планирование сразу под ТЗ. | Потребуется реализовать связи renderer с Rust, окна и macOS-поведение. Выбирать, если срез проходит сравнительное испытание и общий объём адаптации меньше написания этих же компонентов с нуля. |
| Перенести весь Untask на Rust + Tauri | Нужен при цели обеспечить совместимость с уже используемым Untask, включая данные и периферийные функции. | Максимальная работа: перенос main/preload, расширенной модели, AI-инструментов, заметок, вложений, настроек, EventKit и тестов. Паритет с исходной программой существенно шире MVP. Условие пересмотра — подтверждённая потребность в паритете, успешный A/B и оценённый бюджет поддержки. |

### Пилот и порядок переноса

```mermaid
flowchart TD
    screen["Общий React-экран и тесты ввода"] --> api["Узкие команды черновика, задачи и поиска"]
    api --> electron["Electron preload и main"]
    api --> tauri["Tauri IPC и Rust application service"]
    electron --> original["SQLite через better-sqlite3"]
    tauri --> candidate["SQLite через rusqlite"]
    original --> measure["Приёмка на одном Mac и измерение двух Release-сборок"]
    candidate --> measure
    measure -->|Порог достигнут| system["Rust и macOS: окна, права, расписание, восстановление"]
    system --> ai["Локальные AI-провайдеры и предпросмотр"]
    measure -->|Порог не достигнут| decision["Разобрать затраты и согласовать runtime"]
```

1. **Одинаковый первый срез.** Глобальный shortcut открывает окно с русским многострочным текстом. Esc сохраняет черновик, повторный вызов его восстанавливает. Явное сохранение создаёт ровно одну задачу в SQLite, после перезапуска её находит поиск. Для сравнения оболочек взять один и тот же React-экран. В Electron дополнить отсутствующее минимальное поведение, иначе сравнение с исходным однострочным Quick Add неравноценно. Из Untask достаточно `Textarea`, `Key`, нескольких переменных темы и тестовых сценариев панели.
2. **Изолировать renderer.** Порты формы описывают чтение/сохранение черновика, создание и поиск задач. Electron-адаптер вызывает preload IPC, Tauri-адаптер — валидируемые commands. Русские подписи и сочетания клавиш общие. Исключить из импортов renderer Node, Electron и доступ к БД. Получить одинаковые контрактные тесты на двух адаптерах. Имена команд основного приложения определяет [архитектура](../architecture/overview.md).
3. **Заменить хранение.** В варианте Tauri Rust — единственный владелец DB и FTS. Запись черновика и фиксация принятой задачи проходят через application service. Для пилота создать отдельные профили и один синтетический fixture. Сравнить правильность и длительность CRUD и поиска до роста объёма переноса.
4. **Измерить оболочки и проверить macOS.** Одинаковые arm64 Release-сборки, один Mac, БД, видимые окна, фоновые функции и состояние модели. Считать всю группу процессов, включая WebContent/GPU/Helper, исключить inference из показателя оболочки. Отдельно проверить холодный старт, тёплый хоткей, время до первого принятого символа, Spaces, fullscreen, focus return и wake. Фиксировать стоимость адаптаций, трудозатраты и новые зависимости отдельно от показателей runtime.
5. **Перенести системные функции и AI после решения.** Добавить tray, autostart, права и нативное расписание с устойчивыми ID, аварийное восстановление и смену зоны. Затем подключать Rust HTTP-адаптеры для Ollama/LM Studio к тому же renderer. Сначала доказать доставку без AI, затем валидировать предложения и выдавать подтверждение в capture. Если приёмка платформенной интеграции провалится, вернуться к развилке до портирования чата, заметок и визуальных деталей.

**Предложенный порог A/B, пока без замеров.** В P0 сравнить одинаковые shell: суммарный idle physical footprint должен снизиться минимум на 25% **или** установленный размер минимум на 30%. На эквивалентном ручном срезе подтвердить сохранение выигрыша по выбранному показателю, пройти функциональные проверки и SLO Capture/CRUD/поиска. Регрессия p95 допускается до 10% по каждому из этих сценариев. Полные SLO относятся к P6-3. Сокращение размера само по себе доказывает лишь меньшую поставку. Для принятия решения о быстродействии нужны отдельные показатели задержек. Если результат сопоставим с разбросом прогонов, вывод отложить. Сборка с урезанными функциями не доказывает выгоду от замены Electron. Если выигрыш не получен, сохранить эталон Electron и вынести выбор runtime на утверждение. [Методика измерений](../plans/testing-strategy.md)

**Перенос пользовательских данных условный.** Если проект стартует с новым профилем, миграция Untask выходит за пределы MVP. Для существующих пользователей сначала запросить реальный перечень нужных сущностей. Импортировать из согласованного snapshot или экспорта в отдельную новую БД по явному действию. Сохранять идентификаторы либо карту соответствия и историю импорта для идемпотентности. Отдельно согласовать статусные поля, ручной флаг Today, date-only, нераспознанные строки recurrence, rich-text и вложения. Не выводить недостающую зону из текущей зоны импортера молча. Не переносить credentials, таймеры, AI-действия в очереди и внешний Reminders mapping автоматически. До включения расписания показать итог предпросмотра. Проверить исходную и импортированную выборки, повтор, откат к исходной копии и отсутствие преждевременных уведомлений. [Исходная схема][schema] · [История миграций][migrations] · [Экспорт][backup]

[tree]: https://github.com/mbenhard/untask/tree/5564911474759563513307cef9b94f7c595d3631
[pkg]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/package.json
[lock]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/pnpm-lock.yaml
[forge]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/forge.config.ts
[readme]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/README.md
[win]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/main/window/quickAddWindow.ts
[quick]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/renderer/components/quick-add/QuickAddApp.tsx
[slash]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/renderer/components/quick-add/slashCommands.ts
[preload]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/preload/quickadd.ts
[inbox]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/renderer/components/views/InboxView.tsx
[today]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/renderer/components/views/TodayView.tsx
[item]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/renderer/components/tasks/TaskItem.tsx
[tools]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/main/ai/tools/taskTools.ts
[gate]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/main/ai/autonomy.ts
[detect]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/main/ai/providers/ollamaDetection.ts
[openai]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/main/ai/providers/openai.ts
[db]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/main/db/index.ts
[schema]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/main/db/schema.ts
[fts]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/main/services/searchService.ts
[backup]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/main/services/backupService.ts
[sched]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/main/services/reminderScheduler.ts
[sched-test]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/main/services/reminderScheduler.test.ts
[due]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/main/services/dueDateParser.ts
[rec]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/main/services/recurrenceEngine.ts
[eventkit]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/swift-helper/Sources/EventKitBridge.swift
[sync]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/main/services/remindersSync.ts
[defaults]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/main/defaultSettings.ts
[ctx]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/main/ai/contextBuilder.ts
[ollama]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/main/ai/providers/ollama.ts
[keys]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/main/services/keyStorage.ts
[updates]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/main/services/updateChecker.ts
[mem]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/main/ai/memory.ts
[smoke]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/docs/manual-smoke-checklist.md
[textarea]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/renderer/components/ui/textarea.tsx
[key-ui]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/renderer/components/ui/Key.tsx
[cn]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/renderer/lib/utils.ts
[styles]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/renderer/styles/index.css
[token-pop]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/renderer/components/quick-add/TokenPopover.tsx
[overlay]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/renderer/components/quick-add/TokenHighlightOverlay.tsx
[row]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/renderer/components/settings/SettingsRow.tsx
[control]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/renderer/components/settings/SegmentedControl.tsx
[lic]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/LICENSE
[shad-config]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/components.json
[button]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/renderer/components/ui/button.tsx
[fonts-quick]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/renderer/quick-add.tsx
[fonts-load]: https://github.com/mbenhard/untask/blob/5564911474759563513307cef9b94f7c595d3631/src/renderer/components/providers/TypographyProvider.tsx
[migrations]: https://github.com/mbenhard/untask/tree/5564911474759563513307cef9b94f7c595d3631/drizzle
[shad-lic]: https://raw.githubusercontent.com/shadcn-ui/ui/main/LICENSE.md
[radix-lic]: https://raw.githubusercontent.com/radix-ui/primitives/main/LICENSE
[cva-meta]: https://registry.npmjs.org/class-variance-authority/0.7.1
[clsx-lic]: https://raw.githubusercontent.com/lukeed/clsx/master/license
[tw-lic]: https://raw.githubusercontent.com/dcastil/tailwind-merge/v3.4.1/LICENSE.md
[lucide]: https://lucide.dev/license
[fontsource]: https://fontsource.org/fonts/geist
[ofl]: https://raw.githubusercontent.com/vercel/geist-font/main/OFL.txt
[font-meta]: https://registry.npmjs.org/@fontsource%2fgeist/5.2.8
[bn-core]: https://registry.npmjs.org/@blocknote%2fcore/0.46.2
[bn-react]: https://registry.npmjs.org/@blocknote%2freact/0.46.2
[bn-aria]: https://registry.npmjs.org/@blocknote%2fariakit/0.46.2
