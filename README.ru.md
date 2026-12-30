<div align="center">

```text
█   █ ▄▀▀▄ █  █ █    █▀▀█ █▀▀█ █▀▀█
█ █ █ ████ █▄▄█ █    █  █ █  █ █▀▀ 
▀▄▀▄▀ █  █ ▄▄▄█ █▄▄█ █▄▄█ █▄▄█ █   
```

**Монолитная утилита для скриншотов, менеджера буфера обмена и визуального поиска на Wayland (Rust)**

[![CI](https://img.shields.io/github/actions/workflow/status/Denxrc/wayloop/ci.yml?branch=master&label=CI&logo=githubactions&logoColor=white)](https://github.com/Denxrc/wayloop/actions/workflows/ci.yml)
[![Release](https://img.shields.io/badge/release-v1.4.0-blue?logo=github&logoColor=white)](https://github.com/Denxrc/wayloop/releases)
[![Rust](https://img.shields.io/badge/rust-1.94+-orange?logo=rust&logoColor=white)](Cargo.toml)
[![Platform](https://img.shields.io/badge/wayland-linux_x86__64_%7C_arm64-blueviolet?logo=wayland&logoColor=white)]()
[![License](https://img.shields.io/badge/license-MIT-green)](LICENSE)

[English](README.md) · [Русский](README.ru.md) · [Архитектура](ARCHITECTURE.ru.md) · [Релизы](https://github.com/Denxrc/wayloop/releases) · [Баг-репорт](.github/ISSUE_TEMPLATE/bug_report.md)

</div>

---

## ▸ Обзор

**Wayloop** заменяет хрупкие связки `grim`, `slurp`, `wl-copy`, `cliphist` и `rofi`-скриптов единым защищённым бинарником на Rust (`wayloop`). Мультимониторный захват экрана, постоянное удержание буфера обмена Wayland с RAM-first историей и встроенным M3E-пикером, автономный OCR на чистом Rust, изолированная обработка фоновых задач и визуальный поиск *Circle to Search* объединены в одном исполняемом файле с нулевым расходом VRAM в простое.

**Требования**: Linux (Wayland с протоколами `zwlr-screencopy-v1`, `zwlr-layer-shell-v1` и `ext-data-control-v1` / `zwlr-data-control-v1`), **Rust 1.94+** (`edition = "2024"`), `pkg-config`, `dev-libs/wayland` (`libwayland-dev`) и `x11-libs/libxkbcommon` (`libxkbcommon-dev`). Демон уведомлений D-Bus (`mako`, `dunst`, `swaync`) опционален при сборке с фичами по умолчанию.

---

## ▸ Установка

Скачайте готовый релизный архив (`x86_64` или `aarch64`), сверьте SHA-256 и установите бинарник:

```bash
VERSION="v1.4.0" ARCH="$(uname -m)"
curl -LO "https://github.com/Denxrc/wayloop/releases/download/${VERSION}/wayloop-${VERSION}-linux-${ARCH}.tar.gz"
curl -LO "https://github.com/Denxrc/wayloop/releases/download/${VERSION}/SHA256SUMS.txt"
sha256sum --ignore-missing -c SHA256SUMS.txt
tar -xzf "wayloop-${VERSION}-linux-${ARCH}.tar.gz"
install -Dm755 "wayloop-${VERSION}-linux-${ARCH}/wayloop" ~/.local/bin/wayloop
```

Либо соберите из исходников:

```bash
git clone https://github.com/Denxrc/wayloop.git && cd wayloop
cargo build --release                              # Стандартная сборка (notify + google-lens + local-ocr)
cargo build --release --no-default-features        # Минимальная сборка (без notify, google-lens и local-ocr)
install -Dm755 target/release/wayloop ~/.local/bin/wayloop
```

| Фича Cargo | По умолчанию | Описание |
| :--- | :---: | :--- |
| `notify` | Да | Локализованные уведомления D-Bus через кешированное соединение `zbus` |
| `google-lens` | Да | Визуальный поиск Circle to Search через loopback HTTP/1.1 трамплин `wayloop-providers` |
| `local-ocr` | Да | Автономный OCR на чистом Rust (`wayloop-ocr`: `rten 0.28` + модели PP-OCRv5 и HTTPS-загрузчик) |
| `--no-default-features` | Нет | Минимальная сборка без `notify`, `google-lens` и `local-ocr` |

Первый запуск:

```bash
wayloop config init       # Создать комментированный config.toml (0600, атомарно)
wayloop ocr download      # Опционально: скачать и проверить модели PP-OCRv5 (~12.9 МБ)
wayloop daemon &          # Запустить фоновый демон (добавьте в автозапуск композитора)
wayloop capture           # Открыть интерактивный оверлей (7 режимов + M3E-тулбар)
wayloop clip              # Открыть интерактивный пикер истории буфера обмена
```

<details>
<summary>Проверки качества для контрибьюторов и микробенчмарки</summary>

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
cargo check --workspace --no-default-features --locked

# Воспроизводимые release-микробенчмарки (по умолчанию #[ignore])
cargo test --release -p wayloop-overlay bench_bake_dimmed_pixmap_4k -- --ignored --nocapture
cargo test --release -p wayloop-core bench_from_unix_secs_far_future -- --ignored --nocapture
```

</details>

---

## ▸ Принципы и возможности

| Столп | Реализация |
| :--- | :--- |
| **0 МБ VRAM в простое** | `wayloop daemon` работает полностью headless без инициализации GPU и GUI. Временные подпроцессы (`__overlay`, `__clip`, `__ocr`) работают на CPU (`tiny-skia` / `rten`) и освобождают 100% RAM при выходе. |
| **Мультимониторный захват** | Прямой захват через `zwlr-screencopy-v1` v1–v3 на всех выходах (`overlay_cursor = 0`, согласование форматов `buffer_done`), нормализация 6 форматов `wl_shm`, `y_invert` и поворотов мониторов (`apply_output_transform`). |
| **CPU-оверлей и умное выделение** | Поверхности `zwlr-layer-shell-v1` на всех мониторах (`smithay-client-toolkit`, `wp_viewporter`, `wp_fractional_scale_v1`), `zwp-keyboard-shortcuts-inhibit-v1`, 7 режимов (`smart` Circle to Search, `rect`, `lasso`, `cutout`, `ellipse`, `rounded`, `full`) и модификаторы `Shift`/`Ctrl`/`Space`. |
| **Material 3 Expressive HUD и управление** | Полный выезд и уход верхней панели за край экрана (при открытии, старте выделения и закрытии), пружинная физика (`expressive` / `standard` / `off`), **5-вкладочные живые настройки** (`Тулбар`, `Выделение`, `Тема`, `Буфер обмена`, `Система`) и управление колесом мыши одной рукой (`wheel_mode`, `ПКМ+колесо`, `СКМ`, `Shift+колесо`). |
| **Системный менеджер буфера и M3E-пикер** | Нативный Wayland-watcher (`ext-data-control-v1` → фоллбэк `zwlr-data-control-v1`), **только ОЗУ по умолчанию** с опциональным атомарным сохранением `0600` (`WLCH\x01`), дедупликация FNV-1a, закрепление, фильтр менеджеров паролей (`x-kde-passwordManagerHint`), непрозрачный CPU M3E-пикер (`wayloop clip`) с UTF-8 поиском, фильтрами, миниатюрами PNG и полным CLI. |
| **Комбинированное действие (`both`)** | Включено в тулбар по умолчанию (`["copy", "save", "both", "ocr", "lens"]`): атомарно сохраняет PNG на диск и удерживает его в буфере обмена в одной zero-copy задаче с независимой обработкой частичных сбоев и объединённым D-Bus уведомлением. |
| **Автономный OCR на чистом Rust (`ocr`)** | `rten 0.28` (`rten-tensor 0.28`) и закреплённые модели PaddleOCR **PP-OCRv5** (`PP-OCRv5_mobile_det_onnx` 4.83 МБ + `cyrillic_PP-OCRv5_mobile_rec_onnx` 8.05 МБ, ~12.9 МБ суммарно, Apache-2.0, смешанный RU+EN включая `ё`/`й`, цифры, пунктуация). Запускается в изолированном временном воркере `wayloop __ocr` (PNG через `stdin` → JSON в `stdout`, логи в `stderr`, лимиты `4 МиБ`/`64 КиБ`, `SIGTERM→SIGKILL`), а модели скачиваются чистым Rust HTTPS-клиентом (`ureq 3.6`, `rustls-rustcrypto`, `platform-verifier`, `webpki-roots`, `sha2`, `flock`, `0700`/`0600`, без `ring` на Linux). |
| **Material You, чёткий текст и слитный рендер** | 9 встроенных пресетов Material 3 + загрузчик 19-ролевой палитры Termonet (`~/.config/wayloop/colors.toml`), статический рендер шрифтов `fontdue` (без вариативных шрифтов, живой `font_size` `11..=18 px`), однопроходный `bake_dimmed_pixmap` и частичный SHM-блит HUD с `damage_buffer`. |
| **Защищённый IPC, async и watchdog** | Блокировка `flock`, сокет `0600` (отказ перезаписывать не-сокет) со сверкой `SO_PEERCRED`, лимит IPC (`<= 50 МБ`, минимум 1 МБ) до аллокации, вынос дискового IO / `fsync` в `spawn_blocking`, атомарный `RENAME_NOREPLACE` (`_1`, `_2`), взаимное исключение и toggle `SIGTERM→SIGKILL` для `__overlay`/`__clip`, 90 с watchdog бездействия оверлея. |
| **Безопасность, тесты и i18n** | `#![forbid(unsafe_code)]`, запреты Clippy на `unwrap`/`expect`/`panic`, O(1) григорианское форматирование дат, 358 юнит-тестов в соседних `*_test.rs`, подтверждённый MSRV `Rust 1.94` в CI и полная двуязычность `EN`/`RU` в CLI, UI, настройках и шаблонах конфига. |

---

## ▸ Архитектура

```text
Композитор Wayland (Хоткеи: wayloop capture / wayloop clip)
        │
        ▼
┌─────────────────────────────────────────────┐      ┌──────────────────────────────────────────┐
│  wayloop daemon                             │      │  wayloop __overlay (временный CPU-проц.) │
│  · flock ($XDG_RUNTIME_DIR/wayloop.lock)    │      │  · zwlr-screencopy-v1 (все мониторы)     │
│  · Сокет 0600 + сверка SO_PEERCRED          ├─────►│  · zwlr-layer-shell-v1 + viewporter      │
│  · ClipboardManager + нативный watcher      │spawn │  · 7 режимов + выезд тулбара за край     │
│    (ext/wlr-data-control, ОЗУ / 0600)       │◄─────┤  · 5-tab настройки + профили колеса      │
│  · Живой ReloadConfig + zbus notify         │ IPC  │  · Слитный dim + 90 с watchdog           │
│  · UiProcessManager (взаимн. искл. / toggle)├─────►├──────────────────────────────────────────┤
│  · OcrRunner (MAX_INFLIGHT_OCR_TASKS = 2)   ├──┐   │  wayloop __clip (временный CPU-проц.)    │
└─────────────────────────────────────────────┘  │   │  · Непрозрачный M3E-пикер истории        │
                                          spawn  │   │  · UTF-8 поиск, фильтры, миниатюры PNG   │
┌─────────────────────────────────────────────┐  │   └──────────────────────────────────────────┘
│  wayloop __ocr (временный CPU-воркер)       │◄─┘
│  · stdin PNG -> rten 0.28 (PP-OCRv5)        │      ┌──────────────────────────────────────────┐
│  · stdout JSON / stderr логи / exit         │      │  wayloop-providers (Этап 4, опц.)        │
└─────────────────────────────────────────────┘      └──────────────────────────────────────────┘
                                                     ┌──────────────────────────────────────────┐
                                                     │  [Этап 5] wayloop __result               │
                                                     └──────────────────────────────────────────┘
```

> [!TIP]
> Подробные диаграммы последовательности, нюансы протоколов Wayland, инварианты безопасности, контракты модулей и плейбук расширения: **[ARCHITECTURE.ru.md](ARCHITECTURE.ru.md)** ([English](ARCHITECTURE.md)).

<details>
<summary>Структура Cargo Workspace</summary>

```text
wayloop/
├── Cargo.toml                  # Манифест Workspace, rust-version = "1.94", запреты Clippy
├── src/
│   ├── main.rs                 # Тонкая точка входа (Jemalloc, tracing, stderr для __ocr, sync / Tokio)
│   ├── cli.rs                  # Двуязычные определения clap (daemon, capture, clip, ocr, status, stop, config)
│   ├── commands.rs             # Синхронные/асинхронные обработчики CLI и быстрый IPC PNG путь
│   ├── ocr_cli.rs              # CLI управления моделями `wayloop ocr` и JSON-воркер `wayloop __ocr`
│   ├── daemon.rs               # Фасад DaemonState, старт, остановка и дренирование lens/crop/ocr семафоров
│   ├── daemon/                 # socket.rs, spawner.rs, dispatch.rs, actions.rs, ocr_runner.rs (+ *_test.rs)
│   ├── client.rs               # Async Unix IPC-клиент (sync-хелперы делегированы в wayloop-core)
│   ├── notify.rs               # Локализованные D-Bus уведомления (zbus, copy/save/both/ocr/error)
│   └── overlay_mgr.rs          # Единый UiProcessManager, блокировка переходов и фоновый reaper
└── crates/
    ├── wayloop-core/           # config/{io,templates/*}, i18n/{en,ru}, ipc/client, theme, storage, geometry
    ├── wayloop-capture/        # CaptureBackend, мультимониторный screencopy, tiled-трансформы, fast/default PNG
    ├── wayloop-clipboard/      # ClipboardHistory (Arc<[u8]>, BufWriter), eventfd-watcher, wl-clipboard-rs
    ├── wayloop-overlay/        # primitives, toolbar/*, state/*, clip_ui/*, motion, smart, text, render
    ├── wayloop-providers/      # Визуальный поиск, loopback HTTP-трамплин, быстрый RGB8-препроцессинг
    ├── wayloop-ocr/            # Чистый Rust движок PP-OCRv5 (rten 0.28) и защищённый загрузчик ureq/rustls
    └── wayloop-result/         # [Запланировано — Этап 5] Плавающее окно xdg-toplevel
```

*Модульные тесты каждого рабочего модуля вынесены в соседний файл `<name>_test.rs`.*

</details>

---

## ▸ CLI и интеграция

### Основные команды

```bash
wayloop daemon                                          # Запуск фонового демона (RUST_LOG=debug для отладки)
wayloop status                                          # PID, аптайм, статус оверлея/пикера и буфера обмена
wayloop capture                                         # Интерактивный оверлей с настройками по умолчанию
wayloop capture --mode smart --action copy              # Умное выделение Circle to Search в буфер обмена
wayloop capture --mode smart --action lens              # Визуальный поиск Circle to Search в браузере
wayloop capture --mode full --action lens               # Полноэкранный визуальный поиск в браузере
wayloop capture --mode rect --action both               # В буфер обмена И атомарно сохранить на диск
wayloop capture --mode rect --action copy --no-toolbar  # Мгновенный жест без тулбара
wayloop capture --mode full --action save               # Снимок основного wl_output на диск (без демона)
wayloop capture --mode rect --action ocr                # Интерактивное распознавание текста (OCR) в буфер Wayland
wayloop capture --mode full --action ocr                # Полноэкранный OCR в буфер Wayland
wayloop ocr download [--mirror <URL>]                   # Скачать и проверить по SHA-256 модели PP-OCRv5
wayloop ocr install --from-dir <PATH> [--skip-verify]   # Установить модели PP-OCRv5 или свои ONNX локально
wayloop ocr status [--verify]                           # Проверить модели (код 0 при готовности, иначе ненулевой)
wayloop ocr path                                        # Показать каталог моделей PP-OCRv5
wayloop ocr remove                                      # Удалить файлы моделей PP-OCRv5 из манифеста
wayloop clip                                            # Открыть/закрыть M3E-пикер истории буфера обмена
wayloop clip list --limit 20 --json                     # Список записей истории в JSON
wayloop clip select <ID>                                # Вернуть запись из истории в буфер Wayland
wayloop clip pin <ID> / wayloop clip unpin <ID>         # Закрепить или открепить запись
wayloop clip delete <ID>                                # Удалить запись из истории
wayloop clip clear [--all]                              # Очистить незакреплённые (--all: включая закреплённые и активный буфер)
wayloop config init / wayloop config path               # Создать или показать путь к config.toml
wayloop stop                                            # Корректная остановка фонового демона
```

**Управление в оверлее**: `Колесо` переключает основную группу (`wheel_mode`); `ПКМ + колесо`, `СКМ` или `Shift + колесо` переключают вторую группу одной рукой. Во время выделения: `Shift` (квадрат/круг 1:1), `Ctrl` (от центра), `Space` (перемещение). `Esc`, `✕` или короткий клик `ПКМ` запускают анимацию закрытия (повторное нажатие — мгновенный выход).

<details>
<summary>Полная справка CLI</summary>

```text
Использование: wayloop <COMMAND>

Команды:
  daemon   Запуск фонового демона
  capture  Вызов захвата экрана и оверлея
  status   Проверка статуса фонового демона
  stop     Остановка фонового демона
  config   Управление файлом конфигурации Wayloop
  clip     Управление историей буфера обмена и открытие пикера
  ocr      Управление локальными моделями OCR PP-OCRv5
  help     Вывод справочной информации

Опции захвата (wayloop capture --help):
  -m, --mode <MODE>      rect, lasso, smart, cutout, ellipse, rounded, full
  -a, --action <ACTION>  copy, save, both, ocr, lens, ai (Этап 5)
      --no-toolbar       Скрыть верхнюю капсулу (мгновенный жест без интерфейса)

Команды OCR (wayloop ocr --help):
  download [--mirror <URL>]              Скачать и проверить локальные модели OCR PP-OCRv5
  install --from-dir <PATH> [--skip-verify]
                                         Установить файлы моделей OCR PP-OCRv5 из локального каталога
  status [--verify]                      Проверить статус и путь к локальным моделям PP-OCRv5
  path                                   Показать путь к каталогу локальных моделей PP-OCRv5
  remove                                 Удалить файлы локальных моделей PP-OCRv5 из манифеста

Команды буфера (wayloop clip --help):
  open              Открыть или закрыть интерактивный пикер истории
  list [-l] [--json] Показать записи истории буфера обмена
  select <ID>       Восстановить запись в буфер обмена Wayland
  delete <ID>       Удалить запись из истории
  pin <ID>          Закрепить запись в истории
  unpin <ID>        Открепить запись в истории
  clear [--all]     Очистить историю (--all удалит и закреплённые, и активный буфер)

Команды конфига (wayloop config --help):
  init  Создать config.toml по умолчанию с комментариями
  path  Показать путь к файлу конфигурации
```

*Действие `lens` открывает результаты в браузере по умолчанию через одноразовый loopback-трамплин (фича `google-lens`). Действие `ai` зарезервировано для Этапа 5.*

</details>

### Совместимость с композиторами

- **Поддерживаются**: **Niri**, **Hyprland**, **Sway**, **River** и композиторы на базе wlroots/Smithay с протоколами `zwlr-screencopy-v1`, `zwlr-layer-shell-v1` и `ext-data-control-v1` / `zwlr-data-control-v1` (плюс `zwp-keyboard-shortcuts-inhibit-v1` для перехвата хоткеев).
- **В планах**: GNOME / Mutter (фоллбэк через XDG Desktop Portal `ashpd`) — Этап 5.

<details>
<summary>Хоткеи для композиторов и systemd user-сервис (Hyprland, Niri, Sway, systemd)</summary>

#### Hyprland (`~/.config/hypr/hyprland.conf`)

```ini
exec-once = wayloop daemon

bind = SUPER SHIFT, S, exec, wayloop capture
bind = SUPER SHIFT, C, exec, wayloop capture --mode rect --action copy --no-toolbar
bind = SUPER, V, exec, wayloop clip
bind = , Print, exec, wayloop capture --mode full --action both
```

#### Niri (`~/.config/niri/config.kdl`)

> При `security.inhibit_shortcuts = true` добавьте `allow-inhibiting=false` к биндам переключения, чтобы повторное нажатие хоткея закрывало активный оверлей или пикер.

```kdl
spawn-at-startup "wayloop" "daemon"

binds {
    Mod+Shift+S allow-inhibiting=false { spawn "wayloop" "capture"; }
    Mod+Shift+C allow-inhibiting=false { spawn "wayloop" "capture" "--mode" "rect" "--action" "copy" "--no-toolbar"; }
    Mod+V       allow-inhibiting=false { spawn "wayloop" "clip"; }
    Print                              { spawn "wayloop" "capture" "--mode" "full" "--action" "both"; }
}
```

#### Sway (`~/.config/sway/config`)

```ini
exec wayloop daemon

bindsym $mod+Shift+s exec wayloop capture
bindsym $mod+Shift+c exec wayloop capture --mode rect --action copy --no-toolbar
bindsym $mod+v exec wayloop clip
bindsym Print exec wayloop capture --mode full --action both
```

#### systemd user-сервис (`~/.config/systemd/user/wayloop.service`)

```ini
[Unit]
Description=Wayloop background clipboard and capture daemon
PartOf=graphical-session.target
After=graphical-session.target

[Service]
ExecStart=%h/.local/bin/wayloop daemon
Restart=on-failure
RestartSec=1

[Install]
WantedBy=graphical-session.target
```

```bash
systemctl --user daemon-reload && systemctl --user enable --now wayloop.service
```

</details>

---

## ▸ Конфигурация

Выполните `wayloop config init`, чтобы создать `$XDG_CONFIG_HOME/wayloop/config.toml` (по умолчанию: `~/.config/wayloop/config.toml`). При отсутствии файла применяются значения по умолчанию; при синтаксической ошибке утилита завершается с ошибкой. Изменения из **5-вкладочной панели живых настроек** (`Тулбар`, `Выделение`, `Тема`, `Буфер обмена`, `Система`) сохраняются атомарно (`0600`) и сразу отправляют `ReloadConfig` в демон. Для динамических палитр **Termonet** установите `theme.preset = "termonet"` и положите `colors.toml` в `~/.config/wayloop/colors.toml`.

```toml
# Минимальные акценты (любой ключ можно удалить — подставится значение по умолчанию)
[general]
wheel_mode = "modes"              # "modes" | "actions" | "off" (старый scroll_switches_action мигрирует автоматически)

[toolbar]
actions = ["copy", "save", "both", "ocr", "lens"]

[clipboard]
persist = false                   # false = только ОЗУ (по умолчанию), true = атомарный файл 0600 на диске
```

<details>
<summary>Полная схема config.toml (включая Этап 4, локальный OCR и зарезервированную секцию Этапа 5)</summary>

```toml
[general]
language = "auto"                 # "auto" | "en" | "ru"
default_mode = "lasso"            # "rect" | "lasso" | "smart" | "cutout" | "ellipse" | "rounded" | "full"
default_action = "copy"           # "copy" | "save" | "both" | "ocr" | "lens" | "ai" (Этап 5)
show_toolbar = true
wheel_mode = "modes"              # "modes" | "actions" | "off"

[security]
overlay_idle_timeout_secs = 90
overlay_kill_grace_ms = 200
inhibit_shortcuts = true          # zwp-keyboard-shortcuts-inhibit-v1 при открытом оверлее
max_ipc_payload_mb = 50           # Лимит IPC до аллокации (минимум 1 МБ)
offline_only = false              # Блокировка внешних провайдеров поиска и загрузки моделей OCR

[toolbar]
position = "top-center"           # Пресет или { x = 640, y = 24 }
margin = 16
modes = ["smart", "rect", "lasso", "cutout", "ellipse", "rounded"]
actions = ["copy", "save", "both", "ocr", "lens"]
show_labels = false               # false = компактные иконки с подсказкой при наведении

[selection]
min_selection_px = 8
lasso_padding = 4
dim_opacity = 0.42
stroke_width = 2.5

[theme]
preset = "material-blue"          # material-{blue,lavender,sage,rose,amber,mono,light} | termonet | custom
colors_file = "~/.config/wayloop/colors.toml"
background = "#111318F0"
accent = "#A8C7FAFF"
foreground = "#E2E2E9FF"
corner_radius = 16
font_family = "Noto Sans"
font_size = 13                    # Логические пиксели (11..=18)
motion = "expressive"             # "expressive" | "standard" | "off"

[storage]
save_dir = "~/Pictures/Screenshots"
filename_format = "wayloop_%Y-%m-%d_%H-%M-%S.png"   # UTC-плейсхолдеры

[clipboard]
enabled = true
persist = false                   # $XDG_STATE_HOME/wayloop/clipboard_history.bin (0600)
max_entries = 100                 # 10..=500
max_memory_mb = 64                # 8..=512
max_entry_mb = 10                 # 1..=50
ignore_passwords = true
ignore_mime_types = ["x-kde-passwordManagerHint"]

[providers.google_lens]
engine = "google"                 # "google" | "google-lens-v3" | "bing"
max_dimension = 1100
upload_format = "jpeg"            # "jpeg" | "png"
quality = 85
timeout_secs = 10
# Только голые имена хостов; "www." обязателен для Google и Bing.
allowed_domains = ["www.google.com", "lens.google.com", "www.bing.com"]

[notifications]
on_error = true
on_save = true
on_copy = false
on_ocr = true

[ocr]
models_dir = ""                   # Пустое -> $XDG_DATA_HOME/wayloop/models/ppocrv5 (~/.local/share/wayloop/models/ppocrv5)
timeout_secs = 15                 # 5..=120
max_side_len = 1536               # 320..=4096
min_confidence = 0.5              # 0.0..=1.0
fix_homoglyphs = true             # Нормализация смешанных омоглифов кириллицы/латиницы внутри слов
use_system_certs = true           # Системное хранилище TLS (резерв: webpki-roots)
mirror_base_url = ""              # Необязательный базовый HTTPS-URL зеркала

[result_window]                   # Резерв (Этап 5)
backend = "toplevel"              # "toplevel" | "layer_shell"
width = 460
height = 540
```

</details>

---

## ▸ Дорожная карта (Roadmap)

История прошлых релизов доступна на странице [GitHub Releases](https://github.com/Denxrc/wayloop/releases).

- [ ] **Этап 5 — Окно результатов, Vision LLM и портал** *(Следующий)*
  - [ ] Плавающее окно `xdg-toplevel` (`wayloop-result`) на `iced` или `egui`
  - [ ] Стриминг Vision LLM по SSE (Gemini, OpenAI-совместимые, Ollama) с хранением ключей в `oo7` / `0600`
  - [ ] Фоллбэк XDG Desktop Portal (`ashpd`) для GNOME/KDE (автономный OCR на чистом Rust уже реализован в `wayloop-ocr` на `rten 0.28` + PP-OCRv5)
- [ ] **Опциональное усиление защиты**
  - [ ] Изоляция файловой системы через Linux `landlock` для временных подпроцессов захвата и пикера

---

<div align="center">

<sub>Лицензия MIT · Написано на Rust для Wayland · <a href="ARCHITECTURE.ru.md">Архитектура</a> · <a href="README.md">English version</a></sub>

</div>
