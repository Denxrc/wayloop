<div align="center">

```text
█   █ ▄▀▀▄ █  █ █    █▀▀█ █▀▀█ █▀▀█
█ █ █ ████ █▄▄█ █    █  █ █  █ █▀▀ 
▀▄▀▄▀ █  █ ▄▄▄█ █▄▄█ █▄▄█ █▄▄█ █   
```

# Wayloop

**Монолитная отказоустойчивая утилита визуального поиска (Circle to Search), захвата скриншотов и буфера обмена для Wayland на Rust**

[![Rust Edition 2024](https://img.shields.io/badge/rust-edition_2024-orange.svg)](https://www.rust-lang.org/)
[![Version](https://img.shields.io/badge/version-1.0.0-blue.svg)](Cargo.toml)
[![License: MIT](https://img.shields.io/badge/license-MIT-green.svg)](Cargo.toml)
[![Platform](https://img.shields.io/badge/platform-Linux%20%2F%20Wayland-lightgrey.svg)]()
[![Safety: Forbid Unsafe](https://img.shields.io/badge/unsafe-forbid-success.svg)]()
[![Clippy: Strict](https://img.shields.io/badge/clippy-deny_panics-brightgreen.svg)]()

[English](README.md) | [Русский](README.ru.md)

</div>

---

## 🌟 Обзор проекта

> [!NOTE]
> **Философия**: Wayloop переносит скорость и плавность мобильного **Circle to Search** на рабочий стол Linux / Wayland без внешних bash-скриптов, хрупких конвейеров утилит и тяжелых GUI-рантаймов.

В современной экосистеме Linux задачи создания скриншотов и визуального поиска традиционно закрываются разрозненными связками из `grim`, `slurp`, `wl-copy`, самописных скриптов и внешних OCR-программ. Это приводит к задержкам отклика, потере содержимого буфера обмена при завершении порождающего процесса, артефактам дробного масштабирования и отсутствию цельного интерфейса.

**Wayloop** объединяет захват экрана, удержание буфера обмена, мгновенный CPU-оверлей и провайдеры действий (Google Lens, Vision LLM, OCR) в **единый безопасный нативный бинарник на Rust**.

---

## 🎯 Ключевые архитектурные принципы

- ⚡ **UX «в один жест» без лишних кликов**:
  Параметры захвата задаются заранее (через верхнюю капсулу или прямые аргументы CLI). Как только отпускается кнопка мыши, область мгновенно обрабатывается, а оверлей закрывается. Никаких навязчивых окон подтверждения.
- 💾 **RAM-first (Ноль мусора на диске)**:
  Кадры экрана, буфер обмена и сетевые пейлоады живут исключительно в оперативной памяти. Запись на SSD происходит только при явном действии `save` — и строго атомарно.
- ❄️ **0 МБ VRAM в простое демона**:
  Фоновый демон работает без инициализации GUI и GPU контекстов (~2–4 МБ RAM, 0 МБ VRAM). Оверлей выделения рендерится на CPU через `smithay-client-toolkit` + `tiny-skia`, стартуя за 10–15 мс без прогрева драйверов видеокарты.
- 🛡️ **Отказоустойчивость и минимальные права**:
  Работает без `root`, SUID и доступа к `/dev/input`. Защищен эксклюзивной блокировкой `flock`, сокетом `0600` со сверкой UID через `SO_PEERCRED` и двойным Watchdog против зависания экрана.
- 🌐 **Двуязычная модель (i18n)**:
  Английский как канонический базовый язык (`ResolvedLanguage::En`) и полная официальная русская локализация (`ResolvedLanguage::Ru`). Язык определяется автоматически по системным переменным `LANG`/`LC_ALL` либо задается в `config.toml`.

---

## 🏗️ Архитектура процессов и модель памяти

Wayloop изолирует зоны ответственности между легкими процессами одного и того же исполняемого файла:

```text
┌────────────────────────────────────────────────────────────────────────┐
│                        Композитор Wayland                              │
│   (Глобальные хоткеи: Super+Shift+S, Print -> 'wayloop capture ...')   │
└──────────────────┬─────────────────────────────────────────────────────┘
                   │
                   ▼
┌──────────────────────────────────────────────┐
│           wayloop daemon                     │  ~2-4 МБ RAM
│  - flock ($XDG_RUNTIME_DIR/wayloop.lock)     │  0 МБ VRAM
│  - Сокет 0600 + проверка SO_PEERCRED         │
│  - Удержание буфера обмена (Этап 2)          │
│  - Изоляция задач (tokio::spawn)             │
│  - Системные уведомления D-Bus               │
└──────▲───────────────────────────────▲───────┘
       │ IPC                           │ IPC (метаданные кропа)
       │ (TriggerCapture)              │
┌──────┴──────────────┐         ┌──────┴───────────────────────────────┐
│ wayloop capture     │         │ wayloop __overlay (Короткоживущий)   │
│ CLI-триггер         │         │  - CPU layer-shell (SCTK + tiny-skia)│
│ (Мгновенный выход)  │         │  - Снимок кадра (screencopy)         │
└─────────────────────┘         │  - Лассо и динамическая капсула      │
                                │  - Двойной Watchdog (90 с + SIGKILL) │
                                └──────────────────────────────────────┘
```

### Структура Cargo Workspace

```
wayloop/
├── Cargo.toml                  # Манифест Workspace, строгие запреты Clippy и panic="abort"
├── src/
│   ├── main.rs                 # Двуязычный CLI (daemon, capture, status, stop)
│   ├── daemon.rs               # Фоновый демон, flock, сокет 0600, SO_PEERCRED и диспетчер задач
│   ├── client.rs               # IPC-транспорт Unix сокета (управляющие и бинарные PNG кадры)
│   ├── notify.rs               # Локализованные D-Bus уведомления (zbus)
│   └── overlay_mgr.rs          # Жизненный цикл оверлея и toggle SIGTERM -> SIGKILL
└── crates/
    ├── wayloop-core/           # Конфиг (TOML), тема, геометрия, атомарный save, i18n и IPC
    ├── wayloop-capture/        # zwlr-screencopy-v1, нормализация пикселей и PNG энкодер
    ├── wayloop-clipboard/      # Движок удержания буфера обмена Wayland (wl-clipboard-rs)
    ├── wayloop-overlay/        # (Этап 3) CPU layer-shell оверлей на SCTK + tiny-skia
    ├── wayloop-providers/      # (Этап 4) ActionProvider: Google Lens, валидация URL
    └── wayloop-result/         # (Этап 5) Плавающее окно вывода результатов xdg-toplevel
```

---

## ✨ Возможности

- 📸 **Нативный захват экрана в Wayland**: Прямой захват через `zwlr-screencopy-v1` и `ext-image-copy-capture-v1` без курсора мыши (`overlay_cursor = false`).
- 🎨 **Нормализация пикселей**: Автоматическое преобразование форматов `ARGB8888`, `XRGB8888`, `ABGR8888`, `XBGR8888`, `RGBA8888`, `BGRA8888`, строчного шага (stride) и флага `y_invert` в чистый `RGBA8`.
- 🔒 **Атомарное сохранение файлов**: Защита от path traversal (удаление `..` и слэшей), запись во временный файл с правами `0600`, атомарный `rename` и автосуффиксы коллизий (`_1`, `_2`).
- 🛡️ **Двойной Watchdog**: Таймер бездействия на 90 секунд в оверлее плюс гарантированный `SIGKILL` через 200 мс от демона при повторном хоткее исключают зависание экрана.
- ⚡ **Безопасный IPC**: 4-байтовый заголовок длины (big-endian), проверка лимита (`byte_len <= 50 МБ`) до аллокации памяти и 5-секундный таймаут защищают от OOM и зависших сокетов.
- 🌐 **Локализованный CLI интерфейс**: Кастомные шаблоны справки clap на русском и английском с маскированием английских enum-значений в русской справке.

---

## 💻 Использование CLI

```bash
# Запуск фонового демона (рекомендуется добавить в автозапуск композитора)
wayloop daemon

# Проверка статуса демона (PID, время работы, статус оверлея и буфера)
wayloop status

# Прямой снимок всего экрана с атомарным сохранением (без оверлея)
wayloop capture --mode full --action save

# Прямой снимок всего экрана в постоянный буфер обмена Wayland через демон
wayloop capture --mode full --action copy

# Мгновенный Circle to Search лассо с открытием Google Lens (Этап 4)
wayloop capture --mode lasso --action lens --no-toolbar

# Мгновенный прямоугольный скриншот в буфер обмена (Этап 3)
wayloop capture --mode rect --action copy --no-toolbar

# Корректная остановка фонового демона
wayloop stop
```

### Опции командной строки

```text
Монолитная утилита визуального поиска, скриншотов и буфера обмена для Wayland

Использование: wayloop <КОМАНДА>

Команды:
  daemon   Запуск фонового демона
  capture  Вызов захвата экрана и оверлея
  status   Проверка статуса фонового демона
  stop     Остановка фонового демона

Опции:
  -h, --help     Вывод справочной информации
  -V, --version  Вывод информации о версии

Опции захвата (capture):
  -m, --mode <MODE>      Режим выделения области (rect, lasso, full)
  -a, --action <ACTION>  Целевое действие над вырезкой (copy, save, lens, ai)
      --no-toolbar       Скрыть верхнюю капсулу (мгновенный жест без интерфейса)
```

---

## ⌨️ Интеграция в Wayland композиторы

Wayloop делегирует глобальные хоткеи композитору. Примеры настройки для популярных сред:

### Hyprland (`~/.config/hypr/hyprland.conf`)

```ini
# Автозапуск демона при старте сессии
exec-once = wayloop daemon

# Стандартный вызов с динамической капсулой
bind = , Print, exec, wayloop capture

# Мгновенный жест Circle to Search (лассо -> Google Lens)
bind = SUPER SHIFT, S, exec, wayloop capture --mode lasso --action lens --no-toolbar

# Мгновенный прямоугольник сразу в буфер обмена
bind = SUPER SHIFT, C, exec, wayloop capture --mode rect --action copy --no-toolbar

# Полноэкранный скриншот с сохранением на диск
bind = SUPER, Print, exec, wayloop capture --mode full --action save
```

### Niri (`~/.config/niri/config.kdl`)

```kdl
spawn-at-startup "wayloop" "daemon"

binds {
    Print             { spawn "wayloop" "capture"; }
    Mod+Shift+S       { spawn "wayloop" "capture" "--mode" "lasso" "--action" "lens" "--no-toolbar"; }
    Mod+Shift+C       { spawn "wayloop" "capture" "--mode" "rect"  "--action" "copy" "--no-toolbar"; }
    Mod+Print         { spawn "wayloop" "capture" "--mode" "full"  "--action" "save"; }
}
```

---

## ⚙️ Конфигурация

Файл конфигурации читается по пути `~/.config/wayloop/config.toml`:

```toml
[general]
language = "auto"                 # "en" | "ru" | "auto"
default_mode = "lasso"            # "rect" | "lasso" | "full"
default_action = "copy"           # "copy" | "save" | "lens" | "ai"
show_toolbar = true               # Показывать ли капсулу при стандартном вызове
scroll_switches_action = true     # Колесико мыши переключает действие до начала жеста

[security]
overlay_idle_timeout_secs = 90    # Таймаут бездействия оверлея (Watchdog)
overlay_kill_grace_ms = 200       # Пауза перед SIGKILL при повторном хоткее
max_ipc_payload_mb = 50           # Лимит размера кадра IPC до аллокации буфера
offline_only = false              # Полная блокировка всех сетевых провайдеров

[toolbar]
# Пресеты: "top-center" | "top-left" | "top-right" | "bottom-center" | "bottom-left" | "bottom-right"
# Или точные координаты: position = { x = 640, y = 24 }
position = "top-center"
margin = 16                       # Отступ от края экрана в логических пикселях

[selection]
min_selection_px = 8              # Игнорировать случайные клики меньше 8x8 px
lasso_padding = 4                 # Автоотступ вокруг нарисованной кривой (px)
dim_opacity = 0.42                # Прозрачность затемнения невыделенной области (0.0 .. 1.0)
stroke_width = 2.5                # Толщина линии рамки / лассо

[theme]
background = "#181825E6"          # Фон капсулы и окна результатов (RGBA hex)
accent = "#38BDF8FF"              # Акцентный цвет выделения и активных кнопок
foreground = "#F8FAFCFF"          # Цвет текста и неактивных иконок
corner_radius = 12                # Радиус скругления углов в логических пикселях
font_family = "Noto Sans"

[storage]
save_dir = "~/Pictures/Screenshots"
filename_format = "wayloop_%Y-%m-%d_%H-%M-%S.png"

[providers.google_lens]
max_dimension = 1100              # Ресайз по длинной стороне перед отправкой в сеть
upload_format = "jpeg"            # "jpeg" | "webp"
quality = 85
timeout_secs = 10
allowed_domains = ["lens.google.com", "www.google.com"]

[notifications]
on_error = true                   # Уведомлять об ошибках сети и сбоях
on_save = true                    # Уведомление с путем при атомарном сохранении
on_copy = false                   # Тихое копирование в буфер без всплывающих окон

[result_window]
backend = "toplevel"              # "toplevel" (плавающее окно) | "layer_shell"
width = 460
height = 540
```

---

## 🚀 Сборка и установка

### Системные требования

- Linux (Gentoo или любой современный дистрибутив с Wayland)
- Инструменты Rust (редакция 2024 / версия 1.85+)
- Заголовочные файлы Wayland (`wayland-client`)

### Сборка из исходников

```bash
git clone https://github.com/Denxrc/wayloop.git
cd wayloop
cargo build --release
```

Скомпилированный бинарник будет находиться в `target/release/wayloop`. Установка в пользовательский путь:

```bash
install -Dm755 target/release/wayloop ~/.local/bin/wayloop
```

### Верификация и контроль качества

```bash
# Проверка форматирования кода
cargo fmt --check

# Проверка строгим линтером с трактовкой предупреждений как ошибок
cargo clippy --workspace --all-targets -- -D warnings

# Запуск полного набора юнит- и интеграционных тестов
cargo test --workspace
```

---

## 🗺️ Дорожная карта (Roadmap)

- [x] **v0.0: Фундамент, демон, безопасность базы и захват** *(Завершен)*
  - [x] Cargo Workspace с `#![forbid(unsafe_code)]` и запретом `unwrap` / `panic` в Clippy
  - [x] Эксклюзивный `flock` (`wayloop.lock`), защищающий от повторного запуска демона
  - [x] Безопасный Unix сокет (`0600`) со сверкой UID через системный вызов `SO_PEERCRED`
  - [x] Нативный захват `zwlr-screencopy-v1`, нормализация пикселей и энкодер PNG
  - [x] Атомарный save (временный файл `0600` + rename, санитизация путей, суффиксы коллизий)
  - [x] Двуязычный интерфейс (`en` / `ru`) в CLI, справке и системных логах
- [x] **v1.0: Движок буфера обмена и защищенный IPC** *(Завершен)*
  - [x] Подключение `wayloop-clipboard` на базе `wl-clipboard-rs` внутри фонового демона
  - [x] Передача бинарных PNG кропов по IPC с проверкой лимита (`byte_len <= 50 МБ`) до аллокации
  - [x] Изоляция обработчиков действий в `tokio::spawn`, D-Bus уведомления (`zbus`) и toggle хоткея
- [ ] **v2.0: CPU оверлей, капсула, лассо и Watchdog** *(Следующий этап)*
  - [ ] Мультимониторные layer-shell поверхности на CPU (`smithay-client-toolkit` + `tiny-skia`)
  - [ ] Динамическая капсула с ограничением по границам экрана и скроллом колесика мыши
  - [ ] Геометрия лассо (сглаживание кривой, bounding box, автоотступ) и режим `--no-toolbar`
  - [ ] Двойной Watchdog (таймаут 90 с + `SIGKILL` через 200 мс от демона) и `panic = "abort"`
- [ ] **v3.0: Google Lens и сетевая безопасность (MVP v0.1)**
  - [ ] Трейт `ActionProvider` с флагом `requires_network()` и соблюдением `offline_only`
  - [ ] Ресайз (~1100 px), очистка EXIF и multipart POST в Google Lens через чистый `rustls`
  - [ ] Строгая валидация URL (только HTTPS + домены из allowlist) перед открытием браузера
- [ ] **v4.0: Плавающее окно, Vision LLM и автономный OCR**
  - [ ] Плавающее окно вывода результатов (`xdg-toplevel`) на `iced` / `egui`
  - [ ] Стриминг ответов Vision API (Gemini, OpenAI, Ollama) через Server-Sent Events (SSE)
  - [ ] Безопасное хранение секретов через `oo7` (Secret Service) и файлы токенов `0600`
  - [ ] Автономный движок OCR на чистом Rust (`ocrs`)

---

## 📄 Лицензия

Проект распространяется на условиях [лицензии MIT](LICENSE).
