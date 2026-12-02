# Хранение, время и совместимость стека

Исследование на 1 декабря 2026 года. «Проверено» ниже означает конкретный запуск или чтение указанного первоисточника. Значения для будущей сборки — кандидаты. Полный desktop-граф зависимостей предстоит собрать в фазе 0. Исследования [macOS](platform-integration.md), [уведомлений](notification-reliability.md) и [моделей](llm-research.md) содержат собственные границы проверки.

## Выбор SQLite-драйвера

| Критерий | rusqlite | SQLx |
|---|---|---|
| Модель | Прямой синхронный API SQLite, транзакции и prepared statements. Один выделенный поток с Connection вписывается в однопользовательскую программу. | Async API, SQLite работает на собственном потоке через канал. Пул полезен при параллельных чтениях, SQL-макросы позволяют проверять запросы относительно подготовленной БД/метаданных. |
| Схема | Нумерованные встроенные SQL-миграции, версия в user_version. Миграция и изменение версии в одной транзакции. | Встроенная система миграций, CLI и макросы. |
| FTS5 и backup | SQL виртуальной таблицы плюс Online Backup API через feature backup. bundled фиксирует вариант SQLite. | Поддержка FTS зависит от сборки SQLite. Для snapshot потребуется выбрать отдельный путь, например VACUUM INTO. |
| Цена | Самостоятельная очередь операций, короткие транзакции и тесты миграций. | Больше инфраструктуры при тех же ограничениях записи SQLite. |

Рекомендация — rusqlite с bundled и backup, один владелец соединения. Ограниченная очередь, ответ через oneshot. Только владелец выполняет SQL. Статический SQL с параметрами, никакого драйвера SQLite в JS. Для резервного копирования выделять ограниченные шаги, измерять задержку записи. Отдельное читающее соединение добавлять после замера блокировки поиском или backup. [rusqlite и фичи](https://github.com/rusqlite/rusqlite) · [SQLx SQLite worker](https://docs.rs/sqlx/latest/sqlx/struct.SqliteConnection.html) · [SQLx, миграции и лицензия](https://github.com/transact-rs/sqlx) · [SQLite Online Backup](https://sqlite.org/backup.html)

Каждое открытие соединения включает foreign_keys и проверяет результат. Основная БД на локальной ФС, WAL, synchronous=FULL, ограниченный busy_timeout. WAL допускает одного writer; читатели держат snapshot и могут задержать checkpoint. Вести счётчик busy и размер WAL без записей из задач. Учитывать исправление WAL-reset в SQLite 3.51.3 или документированном backport. Для новой поставки выбрать поддерживаемую исправленную сборку. Копирование одного файла работающей WAL-БД может пропустить зафиксированные данные. [WAL, checkpoints и исправление](https://sqlite.org/wal.html) · [Foreign keys](https://sqlite.org/foreignkeys.html) · [PRAGMA synchronous](https://sqlite.org/pragma.html#pragma_synchronous)

## Изолированная проверка на Apple Silicon

На arm64 macOS 27.2.1, rustc 1.99.1, собран временный Rust binary с rusqlite 0.40.2 (bundled, backup), libsqlite3-sys 0.38.2 и jiff 0.2.46 (без default features, std, tz-system, tzdb-zoneinfo). Проверены реальные файлы основной и резервной БД. Проверка не открывала пользовательские данные. Версии описывают эксперимент, release lockfile формируется при сборке.

1. Отправить PRAGMA journal_mode=WAL, synchronous=FULL и foreign_keys=ON. Создать task, дочерний reminder и FTS5 unicode61. В транзакции вставить «Подготовить отчёт» в task и индекс. Получено SQLite **3.53.2**, режим **wal**, ENABLE_FTS5 **1**. Запись reminder со ссылкой на отсутствующую задачу завершилась ошибкой.
2. Выполнить параметризованный MATCH для одной строки. «ОТЧЁТ» — **1**, «отчет» — **0**, «отчёты» — **0**, префикс «отчё*» — **1**. Через rusqlite Backup скопировать открытую БД, открыть копию и проверить integrity_check и запрос. Получено **ok** и **1** строка.
3. Через jiff загрузить Europe/Berlin из tzdb. Для 29.03.2026 02:30 и 25.10.2026 02:30 unambiguous() отклонил оба ввода. compatible() вернул соответственно **03:30 +02:00** и **02:30 +02:00**. Это выбор библиотеки для gap/fold. Как применять его в продукте, решает [модель времени](../architecture/data-model.md).

unicode61 разбивает текст на токены и сводит регистр. Porter ориентирован на английский. В MVP индексировать производную копию текста с заменой ё/Ё на е/Е, так же преобразовывать запрос. Хранить исходное написание. Строить MATCH из экранированных литеральных токенов с поиском по префиксу последнего слова. Пользовательские операторы MATCH трактовать как текст, пустой запрос возвращает обычный список. Этим покрываются «отче» и «отчёт», поиск по всем словоформам остаётся отдельной задачей. Trigram облегчает поиск подстроки за счёт размера индекса, он не решает морфологию. [FTS5, синтаксис, токенизаторы и индексы](https://sqlite.org/fts5.html)

## Календарная арифметика

| Инструмент | Применимость |
|---|---|
| Jiff | Timestamp, гражданские даты, IANA-зоны и явный выбор разрешения неоднозначного времени. Один стек для доменных типов и локальных повторов. Версия 0.2 проверена выше. По API сверяться с выбранной major. |
| chrono + chrono-tz | Альтернатива с раздельными типами даты и базы зон, LocalResult для неоднозначности. Предпочтительна при переходе на rrule. |
| rrule | Реализует набор правил RFC 5545 поверх chrono и chrono-tz, умеет ограничивать выдачу. Полезна для импорта календарей, BYSETPOS, исключений и сложных правил. |

Для MVP хранить четыре проверяемых варианта — фиксированный интервал, день, маска дней недели, число месяца. Однократный момент и сдвиг от дедлайна не требуют RRULE. Для ближайшего слота использовать гражданскую арифметику Jiff и операции с Timestamp, обходить только ограниченное число кандидатов. При числе 31 пропускать короткие месяцы, часовой сдвиг и пропуск месяца — разные условия. Избегаем собственного движка RRULE. При появлении iCalendar провести отдельную проверку соответствия RFC, включая invalid dates и nonexistent local times. [Jiff](https://github.com/BurntSushi/jiff) · [chrono](https://docs.rs/chrono/latest/chrono/) · [chrono-tz](https://docs.rs/chrono-tz/latest/chrono_tz/) · [rrule](https://docs.rs/rrule/latest/rrule/) · [RFC 5545 §3.3.10](https://datatracker.ietf.org/doc/html/rfc5545#section-3.3.10)

## Состав и проверка поставки

| Компонент | Зачем, состояние и лицензия |
|---|---|
| SQLite / rusqlite / Jiff | SQLite public domain, rusqlite MIT, Jiff Unlicense OR MIT. Для выбранных версий проверены метаданные, сборка и поведение выше. [SQLite](https://sqlite.org/copyright.html) · [rusqlite](https://github.com/rusqlite/rusqlite) · [Jiff](https://github.com/BurntSushi/jiff) |
| Tokio / Serde и serde_json | Async HTTP, таймер, каналы, JSON DTO. Поддерживаемые Rust-проекты, Tokio MIT, Serde MIT OR Apache-2.0. Внутренние транзакции синхронны. [Tokio](https://github.com/tokio-rs/tokio) · [Serde](https://github.com/serde-rs/serde) · [serde_json](https://github.com/serde-rs/json) |
| reqwest / jsonschema | Один Rust HTTP-клиент для обоих адаптеров, локальная компиляция канонической схемы. reqwest MIT OR Apache-2.0, jsonschema MIT. Выключить разрешение внешних ссылок схемы, редиректы и системный proxy для loopback. [reqwest](https://github.com/seanmonstar/reqwest) · [Redirect policy](https://docs.rs/reqwest/latest/reqwest/redirect/struct.Policy.html) · [jsonschema](https://github.com/Stranger6667/jsonschema) |
| React, TypeScript, Vite | React MIT, TypeScript Apache-2.0, Vite MIT. Статический dist для WebView, React state/hooks для форм. Renderer не хранит предметные данные между запусками. [React](https://github.com/react/react) · [TypeScript](https://github.com/microsoft/TypeScript) · [Vite](https://github.com/vitejs/vite) |
| Tailwind 4 и shadcn/ui | Оба MIT. Копировать только используемые компоненты диалога, поля и меню. Стили и шрифты поставлять локально. Tailwind 4 требует Safari 16.4+, поэтому нижнюю границу WebKit проверяет release smoke на реальной системе. [Совместимость](https://tailwindcss.com/docs/compatibility) · [Tailwind](https://github.com/tailwindlabs/tailwindcss) · [shadcn для Vite](https://ui.shadcn.com/docs/installation/vite) · [лицензия](https://github.com/shadcn-ui/ui) |
| Tauri, плагины, objc2 | Точные сверенные версии и лицензии — в [платформенном исследовании](platform-integration.md) и [сравнении уведомлений](notification-reliability.md). Apple frameworks предоставляет ОС. |

Признаки поддержки — опубликованные версии, исходники и документация сопровождающих проектов. Предложенные сочетания React/Vite, Tauri plugins и HTTP-клиента ещё требуют общей проверки lockfile. В фазе 0/1 на чистом arm64 checkout зафиксировать Cargo.lock и frontend lockfile, rust-version, Node engines, минимальный deployment target и версию WebKit. Сверить лицензии транзитивных зависимостей и advisories, затем собрать release bundle. Модели и серверы пользователь устанавливает отдельно; условия распространения весов зависят от выбранной модели.
