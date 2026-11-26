<div align="center">

```text
█   █ ▄▀▀▄ █  █ █    █▀▀█ █▀▀█ █▀▀█
█ █ █ ████ █▄▄█ █    █  █ █  █ █▀▀ 
▀▄▀▄▀ █  █ ▄▄▄█ █▄▄█ █▄▄█ █▄▄█ █   
```

# Wayloop

**Monolithic, fault-tolerant Wayland screenshot, persistent clipboard, and visual search utility written in Rust**

[![CI](https://github.com/Denxrc/wayloop/actions/workflows/ci.yml/badge.svg)](https://github.com/Denxrc/wayloop/actions/workflows/ci.yml)
[![Rust Edition 2024](https://img.shields.io/badge/rust-edition_2024-orange.svg)](https://www.rust-lang.org/)
[![Version](https://img.shields.io/badge/version-1.0.1-blue.svg)](Cargo.toml)
[![License: MIT](https://img.shields.io/badge/license-MIT-green.svg)](LICENSE)
[![Platform](https://img.shields.io/badge/platform-Linux%20%2F%20Wayland-lightgrey.svg)]()
[![Safety: Forbid Unsafe](https://img.shields.io/badge/unsafe-forbid-success.svg)]()
[![Clippy: Strict](https://img.shields.io/badge/clippy-deny_panics-brightgreen.svg)]()

[English](README.md) | [Русский](README.ru.md) · [Architecture](ARCHITECTURE.md)

</div>

---

## 🌟 Overview

> [!NOTE]
> **Goal**: Wayloop aims to bring mobile **Circle to Search** ergonomics to Linux Wayland desktops in a single, hardened Rust binary—replacing fragile pipelines of `grim`, `slurp`, `wl-copy`, and shell scripts.

In typical Wayland setups, screenshots and clipboard persistence rely on multiple external tools glued together with scripts, leading to lost clipboard contents when short-lived processes exit, fractional scaling artifacts, and fragile error handling.

**Wayloop** consolidates screen capture, persistent Wayland clipboard ownership, isolated background execution, and future interactive visual search into **one native Rust binary**.

### Current Status (`v1.0.1`)

| Capability | Status in `v1.0.1` | Notes |
| :--- | :--- | :--- |
| Headless daemon (`flock`, `0600` socket, `SO_PEERCRED`) | **Implemented** | Single-instance locking & UID verification |
| Native `zwlr-screencopy-v1` full-screen capture | **Implemented** | `overlay_cursor = 0`, 6 `wl_shm` formats + `y_invert`, targets first `wl_output` |
| Atomic PNG saving (`0600` temp + `sync_all` + `rename`) | **Implemented** | Path traversal protection, `_1`/`_2` suffixes, UTC timestamps |
| Persistent Wayland clipboard (`wl-clipboard-rs`) | **Implemented** | `ext-data-control-v1` / `zwlr-data-control-v1`, generation-safe OS threads |
| Binary `SubmitCrop` IPC & `tokio::spawn` isolation | **Implemented** | Pre-allocation bounds check (`<= max_ipc_payload_mb`), PNG magic validation |
| Localized D-Bus notifications (`zbus`) & EN/RU CLI | **Implemented** | Optional `notify` feature, `EN`/`RU`/`auto` resolution |
| Daemon `OverlayManager` toggle (`SIGTERM` -> `SIGKILL`) | **Implemented** | Infrastructure ready for Stage 3 child overlay |
| Interactive CPU overlay, capsule, lasso & 90s watchdog | *Planned (Stage 3)* | `wayloop-overlay` (`smithay-client-toolkit` + `tiny-skia`) |
| Google Lens visual search & `offline_only` enforcement | *Planned (Stage 4)* | `wayloop-providers` |
| Floating result window, Vision LLM & local OCR | *Planned (Stage 5)* | `wayloop-result`, `oo7`, `ocrs`, `ashpd` portal fallback |

---

## 🎯 Key Architectural Principles

- ⚡ **RAM-First Storage**: Screen frames and clipboard buffers stay in volatile memory; disk is written only on explicit `save` actions, atomically with mode `0600`.
- ❄️ **0 MB Idle VRAM**: `wayloop daemon` runs completely headless without initializing GPU or GUI contexts.
- 🛡️ **Hardened & Zero-Privilege**: Requires no `root`, SUID, or `/dev/input` access. Protected by `#![forbid(unsafe_code)]`, Clippy panic/unwrap denies, `flock`, a `0600` Unix socket with `SO_PEERCRED` caller UID verification, and pre-allocation IPC frame limits.
- 🌐 **First-Class Bilingual Model (i18n)**: Canonical English (`en`) and complete native Russian (`ru`) across CLI help, logs, IPC errors, and D-Bus desktop notifications (`language = "auto"` checks `LC_ALL`, `LC_MESSAGES`, `LANG`).

See [ARCHITECTURE.md](ARCHITECTURE.md) for detailed diagrams, security invariants, and module contracts.

---

## 🏗️ Architecture & Workspace

> [!TIP]
> Want to dive deeper into how Wayloop works under the hood? Read [**ARCHITECTURE.md**](ARCHITECTURE.md) ([Русский](ARCHITECTURE.ru.md)) for full sequence/process diagrams, Wayland protocol pitfalls (`zwlr-screencopy-v1`, `data-control`, HiDPI), security invariants, i18n rules, and the extension playbook.

```text
┌────────────────────────────────────────────────────────────────────────┐
│                        Wayland Compositor                              │
│   (Shortcuts: 'wayloop capture --mode full --action copy / save')      │
└──────────────────┬─────────────────────────────────────────────────────┘
                   │
                   ▼
┌──────────────────────────────────────────────┐
│           wayloop daemon                     │  Headless
│  - flock ($XDG_RUNTIME_DIR/wayloop.lock)     │  0 MB VRAM
│  - 0600 Socket + SO_PEERCRED UID Check       │
│  - Persistent Clipboard (wl-clipboard-rs)    │
│  - Isolated Workers (tokio::spawn)           │
│  - D-Bus Notifications (zbus)                │
│  - OverlayManager (SIGTERM -> SIGKILL)       │
└──────▲───────────────────────────────▲───────┘
       │ IPC                           │ [Planned Stage 3]
       │ (Status / Stop / SubmitCrop)  │ Binary SubmitCrop + PNG
┌──────┴──────────────────────┐ ┌──────┴───────────────────────────────┐
│ wayloop CLI                 │ │ wayloop __overlay [Planned Stage 3]  │
│  - capture --mode full      │ │  - CPU layer-shell (SCTK + tiny-skia)│
│  - status / stop            │ │  - Freeform lasso & dynamic capsule  │
└─────────────────────────────┘ │  - 90s inactivity watchdog           │
                                └──────────────────────────────────────┘
```

### Workspace Structure

```text
wayloop/
├── Cargo.toml                  # Workspace manifest, Clippy deny rules, panic = "abort"
├── src/
│   ├── main.rs                 # Bilingual CLI (daemon, capture, status, stop)
│   ├── daemon.rs               # Daemon lifecycle, flock, 0600 socket, SO_PEERCRED, binary IPC
│   ├── client.rs               # Unix domain socket IPC client (control + binary PNG)
│   ├── notify.rs               # Localized D-Bus desktop notifications (zbus)
│   └── overlay_mgr.rs          # Overlay child tracking & SIGTERM-to-SIGKILL toggle manager
└── crates/
    ├── wayloop-core/           # Config (TOML), geometry, atomic storage, i18n & IPC framing
    ├── wayloop-capture/        # CaptureBackend, zwlr-screencopy-v1, RGBA8 normalization & PNG
    ├── wayloop-clipboard/      # Persistent Wayland clipboard engine (wl-clipboard-rs)
    ├── wayloop-overlay/        # [Planned — Stage 3] Layer-shell CPU overlay (SCTK + tiny-skia)
    ├── wayloop-providers/      # [Planned — Stage 4] ActionProvider: Google Lens, URL allowlist
    └── wayloop-result/         # [Planned — Stage 5] Floating xdg-toplevel result window
```

---

## ✨ Implemented Features (`v1.0.1`)

- 📸 **Native Wayland Capture**: Direct capture via `zwlr-screencopy-v1` with cursor hidden (`overlay_cursor = 0`).
- 🎨 **Pixel Normalization**: Converts `ARGB8888`, `XRGB8888`, `ABGR8888`, `XBGR8888`, `RGBA8888`, `BGRA8888`, stride padding, and `y_invert` buffers into normalized `RGBA8` PNGs.
- 📋 **Persistent Wayland Clipboard**: Dedicated OS threads via `wl-clipboard-rs` (`ext-data-control-v1` / `zwlr-data-control-v1`) with generation tracking so `wayloop stop` exits immediately and back-to-back copies never race.
- 🔒 **Atomic File Saving**: Path traversal sanitization (rejecting `/`, `\`, `..`, null bytes), `0600` temp file + `sync_all()` + `rename`, and automatic `_1`, `_2` collision suffixes.
- ⚡ **Hardened IPC Transport**: 4-byte big-endian length prefix, pre-allocation bounds checks (`0 < byte_len <= max_ipc_payload_mb`), 8-byte PNG signature check (`PNG_MAGIC`), and read/write timeouts (`3s` client / `5s` daemon control, `10s` binary PNG transfer).
- 🔔 **Localized D-Bus Notifications**: Sends desktop popups via `zbus` (`org.freedesktop.Notifications.Notify`, 3s timeout), gated by `[notifications]` config or compiled out via `--no-default-features`.

---

## 💻 CLI Usage

### Working Commands in `v1.0.1`

```bash
# Start the background daemon (add to compositor autostart or systemd --user)
wayloop daemon

# Start with verbose debug logging
RUST_LOG=debug wayloop daemon

# Query running daemon status (PID, uptime, overlay state, clipboard status)
wayloop status

# Direct full-screen capture saved atomically to disk (works standalone, no daemon needed)
wayloop capture --mode full --action save

# Direct full-screen capture copied to persistent Wayland clipboard via daemon
wayloop capture --mode full --action copy

# Stop background daemon cleanly
wayloop stop
```

> [!NOTE]
> Interactive selection modes (`--mode rect`, `--mode lasso`, or omitting `--mode full`) and network/AI actions (`--action lens`, `--action ai`, `--no-toolbar`) are parsed by the CLI now for forward compatibility, and currently return a localized notice from the daemon (`Interactive selection overlay is not implemented yet (use --mode full)`) until Stage 3–5.

### CLI Help Structure

```text
Usage: wayloop <COMMAND>

Commands:
  daemon   Run background daemon
  capture  Trigger screen capture and overlay
  status   Check background daemon status
  stop     Stop background daemon
  help     Print this message or the help of the given subcommand(s)

Options:
  -h, --help     Print help
  -V, --version  Print version
```

Capture subcommand options (`wayloop capture --help`):

```text
Usage: wayloop capture [OPTIONS]

Options:
  -m, --mode <MODE>      Screen selection mode (rect, lasso, full) [possible values: rect, lasso, full]
  -a, --action <ACTION>  Target action on cropped area (copy, save, lens, ai) [possible values: copy, save, lens, ai]
      --no-toolbar       Hide toolbar capsule (instant capture with one gesture)
  -h, --help             Print help
```

---

## ⌨️ Wayland Compositor & Session Integration

Wayloop delegates global keybindings to your compositor.

### Compatibility Notes
- **Supported compositors**: **Niri**, **Hyprland**, **Sway**, **River**, and wlroots/Smithay compositors exposing `zwlr-screencopy-v1` and `zwlr-data-control-v1` or `ext-data-control-v1`.
- **GNOME / Mutter**: Does not implement `zwlr-screencopy-v1` or `data-control`; XDG Desktop Portal support (`ashpd`) is planned for Stage 5.
- **Notifications**: Requires an active D-Bus notification daemon (`mako`, `dunst`, `swaync`, etc.) unless built with `--no-default-features`.

### Hyprland (`~/.config/hypr/hyprland.conf`)

```ini
# Start daemon on session startup
exec-once = wayloop daemon

# Full-screen screenshot copied to persistent clipboard (v1.0.1)
bind = , Print, exec, wayloop capture --mode full --action copy

# Full-screen screenshot saved atomically to disk (v1.0.1)
bind = SUPER, Print, exec, wayloop capture --mode full --action save

# Planned for Stage 3–4 (interactive overlay / Circle to Search):
# bind = SUPER SHIFT, S, exec, wayloop capture --mode lasso --action lens --no-toolbar
# bind = SUPER SHIFT, C, exec, wayloop capture --mode rect --action copy --no-toolbar
```

### Niri (`~/.config/niri/config.kdl`)

```kdl
spawn-at-startup "wayloop" "daemon"

binds {
    // Working in v1.0.1
    Print     { spawn "wayloop" "capture" "--mode" "full" "--action" "copy"; }
    Mod+Print { spawn "wayloop" "capture" "--mode" "full" "--action" "save"; }

    // Planned for Stage 3–4 (interactive overlay / Circle to Search):
    // Mod+Shift+S { spawn "wayloop" "capture" "--mode" "lasso" "--action" "lens" "--no-toolbar"; }
    // Mod+Shift+C { spawn "wayloop" "capture" "--mode" "rect"  "--action" "copy" "--no-toolbar"; }
}
```

### Sway (`~/.config/sway/config`)

```ini
exec wayloop daemon

bindsym Print exec wayloop capture --mode full --action copy
bindsym $mod+Print exec wayloop capture --mode full --action save
```

### Optional systemd User Service (`~/.config/systemd/user/wayloop.service`)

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

Enable with:

```bash
systemctl --user daemon-reload
systemctl --user enable --now wayloop.service
```

---

## ⚙️ Configuration

Configuration is read from `$XDG_CONFIG_HOME/wayloop/config.toml` or `~/.config/wayloop/config.toml` (falling back to built-in defaults if missing).

### Minimal Configuration for `v1.0.1`

```toml
[general]
language = "auto"                 # "en" | "ru" | "auto"

[security]
max_ipc_payload_mb = 50           # Pre-allocation IPC frame limit in MB
overlay_kill_grace_ms = 200       # Grace period before SIGKILL on overlay cancel

[storage]
save_dir = "~/Pictures/Screenshots"
# Supports %Y, %m, %d, %H, %M, %S (formatted in UTC in v1.0.1)
filename_format = "wayloop_%Y-%m-%d_%H-%M-%S.png"

[notifications]
on_error = true                   # Desktop popup on save/clipboard/IPC errors
on_save = true                    # Desktop popup with destination path on save
on_copy = false                   # Silent clipboard copy by default
```

### Full Configuration Schema (Including Stage 3–5 Reserved Options)

<details>
<summary>Expand full config.toml schema</summary>

```toml
[general]
language = "auto"                 # Active: "en" | "ru" | "auto"
default_mode = "lasso"            # Reserved (Stage 3): "rect" | "lasso" | "full"
default_action = "copy"           # Reserved (Stage 3): "copy" | "save" | "lens" | "ai"
show_toolbar = true               # Reserved (Stage 3)
scroll_switches_action = true     # Reserved (Stage 3)

[security]
overlay_idle_timeout_secs = 90    # Reserved (Stage 3): overlay inactivity watchdog
overlay_kill_grace_ms = 200       # Active: SIGTERM-to-SIGKILL grace period
max_ipc_payload_mb = 50           # Active: pre-allocation IPC limit
offline_only = false              # Reserved (Stage 4): block all network providers

[toolbar]                         # Reserved (Stage 3)
position = "top-center"           # Preset or { x = 640, y = 24 }
margin = 16

[selection]                       # Reserved (Stage 3)
min_selection_px = 8
lasso_padding = 4
dim_opacity = 0.42
stroke_width = 2.5

[theme]                           # Reserved (Stage 3 & 5)
background = "#181825E6"
accent = "#38BDF8FF"
foreground = "#F8FAFCFF"
corner_radius = 12
font_family = "Noto Sans"

[storage]                         # Active
save_dir = "~/Pictures/Screenshots"
filename_format = "wayloop_%Y-%m-%d_%H-%M-%S.png"

[providers.google_lens]           # Reserved (Stage 4)
max_dimension = 1100
upload_format = "jpeg"
quality = 85
timeout_secs = 10
allowed_domains = ["lens.google.com", "www.google.com"]

[notifications]                   # Active
on_error = true
on_save = true
on_copy = false

[result_window]                   # Reserved (Stage 5)
backend = "toplevel"              # "toplevel" | "layer_shell"
width = 460
height = 540
```

</details>

---

## 🚀 Installation & Building

### Prebuilt Binaries (GitHub Releases)

Prebuilt Linux archives for **x86_64** (`x86_64-unknown-linux-gnu`) and **ARM64** (`aarch64-unknown-linux-gnu`) are published on [GitHub Releases](https://github.com/Denxrc/wayloop/releases).

```bash
# Example for v1.0.1 on x86_64 (for ARM64, replace x86_64 with aarch64)
VERSION="v1.0.1"
TARGET="$(uname -m)-unknown-linux-gnu"
ARCHIVE="wayloop-${VERSION}-${TARGET}.tar.gz"

curl -LO "https://github.com/Denxrc/wayloop/releases/download/${VERSION}/${ARCHIVE}"
curl -LO "https://github.com/Denxrc/wayloop/releases/download/${VERSION}/${ARCHIVE}.sha256"

# Verify checksum and install binary to ~/.local/bin
sha256sum -c "${ARCHIVE}.sha256"
tar -xzf "${ARCHIVE}"
install -Dm755 "wayloop-${VERSION}-${TARGET}/wayloop" ~/.local/bin/wayloop
```

Ensure `~/.local/bin` is in your `$PATH`, then verify with `wayloop --version`.

### Prerequisites (Build from Source)

- Linux with a Wayland compositor supporting `zwlr-screencopy-v1` and `zwlr-data-control-v1` / `ext-data-control-v1`
- Rust toolchain (`edition = "2024"`, Rust `1.85+`)
- `pkg-config` and Wayland headers (`libwayland-dev` / `dev-libs/wayland`) for build environments

### Build from Source

```bash
git clone https://github.com/Denxrc/wayloop.git
cd wayloop
cargo build --release
```

To build without D-Bus notification support (`zbus`):

```bash
cargo build --release --no-default-features
```

Install the binary into your user path:

```bash
install -Dm755 target/release/wayloop ~/.local/bin/wayloop
```

### Verification & Quality Assurance

```bash
# Check formatting
cargo fmt --check

# Run strict Clippy checks across all workspace targets
cargo clippy --workspace --all-targets -- -D warnings

# Run all unit and integration tests
cargo test --workspace
```

---

## 🗺️ Roadmap

For completed releases (`v0.5.0`, `v1.0.0`, `v1.0.1`), see [GitHub Releases](https://github.com/Denxrc/wayloop/releases). Upcoming milestones:

- [ ] **Stage 3: CPU Overlay, Capsule & Watchdog** *(Next)*
  - [ ] Multi-output `zwlr-layer-shell-v1` CPU surfaces via `smithay-client-toolkit` + `tiny-skia`
  - [ ] Dynamic toolbar capsule with edge clamping, mouse scroll switching, and active-monitor tracking
  - [ ] Freeform lasso & rectangular selection (`min_selection_px`, `lasso_padding`, `--no-toolbar`)
  - [ ] Overlay 90s inactivity watchdog & optional Linux `landlock` sandboxing
- [ ] **Stage 4: Google Lens & Network Security**
  - [ ] `ActionProvider` trait in `wayloop-providers` with `requires_network()` and `offline_only`
  - [ ] Long-edge downscaling (~1100 px), EXIF stripping, and multipart POST via `rustls`
  - [ ] Strict HTTPS + domain allowlist URL validation before launching the system browser
- [ ] **Stage 5: Floating Result Window, Vision LLM & Local OCR**
  - [ ] Floating `xdg-toplevel` window (`wayloop-result`) on `iced` or `egui`
  - [ ] Vision LLM SSE streaming (Gemini, OpenAI-compatible, Ollama)
  - [ ] Secret Service API key storage via `oo7` / `0600` token files
  - [ ] Offline pure-Rust OCR (`ocrs`) & XDG Desktop Portal fallback (`ashpd`) for GNOME/KDE

---

## 📄 License

This project is licensed under the [MIT License](LICENSE).
