# MetaGuard

Кроссплатформенное локальное десктопное приложение для **динамического анализа, редактирования и безопасного удаления метаданных** файлов. Работает на Rust + Tauri 2, интерфейс — статические HTML/CSS/JavaScript без Node.js, React и сборщика.

**Статус:** рабочее приложение (MVP): реализованы ядро, нативные движки чтения/записи, графический интерфейс, CLI, резервное копирование, проверка результата и автоматизированные тесты.

## Возможности

- **Динамическое сканирование всех фактических тегов** — без фиксированных перечней отображаемых полей:
  - **JPEG / TIFF / PNG / WebP**: EXIF/TIFF, GPS, IFD0/IFD1, неизвестные теги вида `Tag(Exif, N)`, JFIF/SOF-параметры JPEG, IHDR и текстовые чанки PNG, XMP-поля, JSON MakerNote (`Mirror`, `SensorType`, `Hdr`, `OpMode` и др.), вычисляемые Composite-поля (`ImageSize`, `Megapixels`, `GPSPosition`, `SubSec*Date`, `FOV`, `LightValue` и др.);
  - **PDF**: все ключи Info Dictionary, XMP-поля (включая вложенные `rdf:Seq`/`rdf:li`), `PDFVersion`, `PageCount`, `Linearized`, `Language`, `TaggedPDF`, `Encrypted`;
  - **DOCX / XLSX / PPTX**: динамический разбор `docProps/core.xml`, `app.xml`, `custom.xml` (включая пустые свойства и `CreatedType`/`ModifiedType`);
  - **DOC / XLS / PPT (OLE, только чтение)**: `SummaryInformation`, `DocumentSummaryInformation`, пользовательские свойства через словарь, FIB `WordDocument`, `CompObj`;
  - **MP3 / FLAC / OGG / WAV**: теги через `lofty` и параметры файла (длительность, битрейт, частота, каналы).
- **Редактирование и удаление**:
  - изменение значения, удаление тега/выбранных тегов, переименование, добавление пользовательского поля;
  - редактирование и удаление неизвестных EXIF-тегов по hex-идентификатору и фактическому формату;
  - редактирование и удаление XMP-полей в PDF и JPEG;
  - полная очистка метаданных с выбором сохранения резервной копии.
- **Безопасная запись**:
  - copy-on-write: изменения пишутся во временный файл в той же директории;
  - проверка результата до и после атомарной замены; при ошибке — откат из резервной копии;
  - резервная копия `_original` (при совпадении — `_original-1`, `_original-2`, …);
  - сохранение прав доступа, удаление временных файлов при ошибках;
  - «Сохранить копию» без риска перезаписи исходника (включая hardlink/symlink).
- **Интерфейс**:
  - таблица метаданных по группам, поиск, фильтры (все / редактируемые / только чтение / чувствительные), сортировка;
  - inline-редактирование (Enter — сохранить, Esc — отменить), инспектор тега с действиями, копирование значения/имени;
  - представление конфиденциальных данных: геолокация, личные данные, даты и время;
  - модальные окна «Добавить поле» и «Очистить метаданные»;
  - темы system/light/dark, изменяемая ширина панелей, адаптивная раскладка, горячие клавиши `Ctrl+O`, `Ctrl+F`, `Delete`, `Enter`/`F2`;
  - отладочная панель UI (`ui/debug.js`, `Ctrl+Shift+D`) и журналирование Rust-команд с префиксом `[MG]`.
- **CLI** для автоматизации и проверки: `probe`, `tags`, `tags --json`, `set`, `delete`, `delete-all`.

## Архитектура

```
crates/
├── metaguard-core/      # доменные модели, порты, детектор форматов,
│                        # ReadService/WriteService, TagChange, ошибки
├── metaguard-engines/   # нативные движки: image, audio, pdf, ooxml, legacy (OLE)
├── metaguard-platform/  # валидация путей, probe_file, PlatformFs,
│                        # временные файлы, атомарная замена, copy_file_atomic
├── metaguard-ipc/       # экспорт доменных DTO для IPC
└── metaguard-cli/       # консольная утилита metaguard
src-tauri/               # тонкая оболочка Tauri 2: команды, события, окна, диалоги, иконки
ui/                      # статический интерфейс: index.html, main.js, styles.css, debug.js
vendor/little_exif/      # локальная копия little_exif с патчем совместимости
tests/fixtures/          # контрольные файлы JPEG/PDF/DOCX/DOC
documentation/           # материалы проекта: ПЗ, ТЗ, вводный комплект, методическое обеспечение
```

Ядро не зависит от Tauri и конкретных библиотек: движки подключаются через порты `ReadEngine`, `WriteEngine`, `FileOperator`. Одни и те же сервисы используются в Tauri-приложении и CLI.

### Технологический стек

| Компонент | Назначение |
|---|---|
| Rust (edition 2021), Cargo | ядро, движки, платформенный слой, сборка и тесты |
| Tauri 2 + `tauri-plugin-dialog` | десктопная оболочка, IPC-команды/события, окна, диалоги |
| HTML5, CSS3, vanilla JavaScript | интерфейс без фреймворков и сборщика |
| `kamadak-exif` 0.6 | чтение EXIF/TIFF, GPS, IFD0/IFD1, неизвестных тегов |
| `little_exif` 0.6 (patched in `vendor/`) | запись/удаление EXIF/TIFF/PNG/WebP |
| `lofty` 0.26 | аудио-теги MP3/FLAC/OGG/WAV |
| `lopdf` 0.48 | PDF: Info Dictionary, XMP-поток, сохранение структуры |
| `zip` 9 + `quick-xml` 0.42 | OOXML-пакет и потоковый разбор/перезапись XML |
| `cfb` 0.14 + `encoding_rs` 0.8 | OLE Compound File, кодировки Windows-1251/1252/UTF-8 |
| `serde` / `serde_json` | DTO, IPC-контракт (camelCase), JSON-вывод CLI |
| `thiserror` | структурированные ошибки с кодами (`E_PARSE`, `E_IO`, `E_READ_ONLY_FORMAT`, …) |
| `blake3` | быстрый отпечаток файла (заголовок + хвост) |
| `uuid` | идентификаторы документов и тегов |

**Не используются:** СУБД, сетевые запросы, телеметрия, Node.js/npm в runtime, React/TypeScript, Electron, ExifTool и другие внешние бинарники. ExifTool может использоваться только как независимый эталон при ручной проверке полноты полей.

## Требования и сборка

Нужны:

- Rust stable и Cargo;
- Tauri CLI 2 (`cargo install tauri-cli --version "^2"`) — для запуска/сборки десктопного приложения;
- системные зависимости Tauri: на Linux — `webkit2gtk-4.1`, GTK 3 и стандартные библиотеки сборки; на Windows — WebView2; на macOS — Xcode Command Line Tools;
- Node.js не требуется (опционально используется только `node --check ui/main.js` для проверки синтаксиса).

### CLI

```bash
cargo build --release -p metaguard-cli
# бинарник: target/release/metaguard

cargo run -p metaguard-cli -- probe /path/to/file.jpg
cargo run -p metaguard-cli -- tags /path/to/file.jpg
cargo run -p metaguard-cli -- tags /path/to/file.jpg --json
cargo run -p metaguard-cli -- set /path/to/file.jpg EXIF:Make "New Make"
cargo run -p metaguard-cli -- delete /path/to/file.jpg EXIF:Make
cargo run -p metaguard-cli -- delete-all /path/to/file.jpg
```

Примеры ссылок на поля:

```text
EXIF:Make, EXIF:Orientation, GPS:GPSLatitude
EXIF:Tag(Exif, 34965)              # неизвестный тег, указывать в кавычках в shell
PDF.Info:Author, XMP-xmp:CreatorTool
Office.Core:Title, Office.App:Application, Office.Custom:Project
AUDIO:TrackTitle
```

Запись через CLI и GUI делает резервную копию `_original`, проверяет результат и атомарно заменяет файл. Для PDF выводится предупреждение об инкрементальном обновлении: старые ревизии метаданных могут оставаться в байтах файла.

### Десктопное приложение (Tauri)

```bash
cargo tauri dev
```

Release-сборка:

```bash
cargo build --release --manifest-path src-tauri/Cargo.toml
# или полноценная сборка бандла:
cargo tauri build
```

Конфигурация: `src-tauri/tauri.conf.json`
- `frontendDist: "../ui"` — статические файлы UI без сборки;
- CSP: `default-src 'self'; style-src 'self' 'unsafe-inline'; script-src 'self'; img-src 'self' data:`;
- capabilities: `core:default`, `dialog:default`;
- иконки приложения: `src-tauri/icons/` (`32x32.png`, `64x64.png`, `128x128.png`, `128x128@2x.png`, `icon.ico`, `icon.icns`, `icon.png`).

### Tauri IPC

| Команда | Назначение |
|---|---|
| `open_file_dialog` | выбор файла через системный диалог |
| `open_file_session` | проверка файла, сохранение текущего пути, событие `metaguard-file-opened` |
| `probe_document` | `FileDescriptor`: формат, размер, возможности, отпечаток |
| `load_tags` | полный список тегов снимка |
| `apply_changes` | применение `Set` / `Delete` / `DeleteAll` / `SetCustom` / `Rename` |
| `open_companion_window` | открытие/фокусировка дополнительного окна представления |
| `get_current_file` | текущий открытый файл для новых окон |
| `save_copy_as` | сохранение копии файла через атомарное копирование |

События `metaguard-file-opened` и `metaguard-file-updated` синхронизируют открытые окна.

## Форматы и ограничения

| Формат | Чтение | Запись | Примечания |
|---|---|---|---|
| JPEG, TIFF, PNG, WebP | да | да | EXIF/TIFF; XMP в JPEG; структурные offset-теги и IFD1 только для чтения |
| MP3, FLAC, OGG, WAV | да | да (основной контейнер) | вторичные тег-контейнеры только для чтения |
| PDF | да | да (Info, XMP) | обновление может быть инкрементальным; сложные XMP-коллекции (History, DerivedFrom) и XFA поддерживаются частично |
| DOCX, XLSX, PPTX | да | да | свойства `core/app/custom.xml`; после очистки сохраняется валидный ZIP |
| DOC, XLS, PPT (OLE) | да | нет | только чтение; property-set потоки, FIB, CompObj |
| Видео (MP4/MOV/MKV/AVI), HEIC/AVIF | определение формата | нет | движки чтения/записи метаданных пока не реализованы |

Дополнительные ограничения:

- PNG-текстовые чанки (`tEXt`/`iTXt`/`zTXt`) и вторичные аудиоконтейнеры доступны только для чтения;
- пакетная обработка, профили очистки и единый индекс риска 0–100 в текущей версии не реализованы; есть флаги риска и представление конфиденциальных данных;
- подписанные/зашифрованные документы требуют отдельной проверки перед записью.

## Тестирование

```bash
cargo test
cargo check --manifest-path src-tauri/Cargo.toml
node --check ui/main.js && node --check ui/debug.js   # опционально
```

В проекте 28 автоматизированных тестов:

- `metaguard-core`: детектор форматов (6 тестов) и десериализация `TagChange` из camelCase (1 тест);
- `metaguard-engines`: 16 интеграционных тестов движков и 1 тест чтения JPEG — редактирование/удаление EXIF, числовые значения и ошибки, неизвестные EXIF-теги, PDF Info и XMP, OOXML core/app/custom, переименование, удаление всех метаданных, бэкап, аудио;
- `metaguard-platform`: 4 теста валидации путей, отпечатка файла, операций ФС и атомарного копирования.

Для проверки используются файлы из `tests/fixtures/` (JPEG, PDF, DOCX, DOC). Для сверки состава полей с ExifTool применяется ручная/интеграционная проверка на контрольном наборе.

## Документация проекта

- `documentation/ПЗ_MetaGuard_актуальная.docx` / `.pdf` — пояснительная записка;
- `documentation/ТЗ_MetaGuard_актуальное.docx` / `.pdf` — техническое задание;
- `documentation/Вводный_комплект_материалов_MetaGuard.docx` / `.pdf` — вводный комплект материалов;
- `documentation/Методическое_обеспечение_MetaGuard.docx` / `.pdf` — методическое обеспечение;
- `documentation/MetaGuard_ссылка_на_материалы.pdf` / `.docx` — краткая памятка со ссылками на материалы и репозиторий;
- `ARCHITECTURE.md`, `PRODUCT_STRUCTURE.md` — архитектурный baseline и структура продукта (локальные проектные материалы).

## Безопасность

- обработка полностью локальная: сетевые запросы и телеметрия отсутствуют;
- frontend не имеет прямого доступа к ФС: все пути валидируются в Rust (канонизация, проверка существования/типа, запрет NUL);
- CSP и минимальные capabilities Tauri;
- временные файлы создаются только в директории целевого файла и удаляются при ошибках;
- оригинал не изменяется до успешной проверки временной копии;
- коды ошибок: `E_FILE_NOT_FOUND`, `E_PERMISSION_DENIED`, `E_NOT_A_FILE`, `E_UNSUPPORTED_FORMAT`, `E_READ_ONLY_FORMAT`, `E_FILE_CHANGED`, `E_PARSE`, `E_ENGINE`, `E_IO`, `E_INTERNAL`.

## Лицензия

Указана в `Cargo.toml`: `MIT OR Apache-2.0`.
