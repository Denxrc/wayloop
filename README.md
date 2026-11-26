<div align="center">

```text
█   █ ▄▀▀▄ █  █ █    █▀▀█ █▀▀█ █▀▀█
█ █ █ ████ █▄▄█ █    █  █ █  █ █▀▀ 
▀▄▀▄▀ █  █ ▄▄▄█ █▄▄█ █▄▄█ █▄▄█ █   
```

# Wayloop

**Monolithic, resilient visual search (Circle to Search), screenshot and clipboard utility for Wayland on Rust**

[![Rust Edition 2024](https://img.shields.io/badge/rust-edition_2024-orange.svg)](https://www.rust-lang.org/)
[![Version](https://img.shields.io/badge/version-1.0.0-blue.svg)](Cargo.toml)
[![License: MIT](https://img.shields.io/badge/license-MIT-green.svg)](Cargo.toml)
[![Platform](https://img.shields.io/badge/platform-Linux%20%2F%20Wayland-lightgrey.svg)]()
[![Safety: Forbid Unsafe](https://img.shields.io/badge/unsafe-forbid-success.svg)]()
[![Clippy: Strict](https://img.shields.io/badge/clippy-deny_panics-brightgreen.svg)]()

[English](README.md) | [Русский](README.ru.md)

</div>

---

## 🌟 Overview

> [!NOTE]
> **Philosophy**: Wayloop ports the seamless, rapid experience of mobile **Circle to Search** to the Linux Wayland desktop without external shell scripts, multi-tool pipes, or bloated GUI runtimes.

In modern Linux desktop setups, capturing screenshots and extracting visual information typically relies on fragmented pipelines of `grim`, `slurp`, `wl-copy`, custom bash scripts, and third-party OCR tools. This leads to latency spikes, clipboard ownership loss when transient processes terminate, fractional scaling glitches, and lack of a cohesive interface.

**Wayloop** unifies screen capture, persistent clipboard lifecycle, instant CPU overlay selection, and visual action providers (Google Lens, Vision LLM, OCR) into a **single, secure, monolithic Rust binary**.

---

## 🎯 Key Architectural Principles

- ⚡ **Single-Gesture UX (No Post-Menus)**:
  Configure your capture mode upfront (via top capsule or direct CLI flags). Once you release the mouse button, the region is instantly processed and the overlay vanishes. No confirmation dialogs.
- 💾 **RAM-First Storage (Zero Disk Clutter)**:
  Screen frames, clipboard buffers, and visual search payloads reside strictly in volatile memory. The SSD is touched only on explicit `save` actions — and strictly atomically.
- ❄️ **0 MB Idle VRAM**:
  The background daemon runs headless without initializing GUI or GPU contexts (~2–4 MB RAM, 0 MB VRAM). The selection overlay renders directly on the CPU via `smithay-client-toolkit` + `tiny-skia`, starting in 10–15 ms without GPU driver warmup delays.
- 🛡️ **Hardened & Zero-Privilege**:
  Operates completely without `root`, SUID, or access to `/dev/input`. Protected by an exclusive `flock` lock, a `0600` Unix domain socket with `SO_PEERCRED` caller UID verification, and a dual Watchdog against display freeze.
- 🌐 **First-Class Bilingual Model (i18n)**:
  English as the canonical base language (`ResolvedLanguage::En`) with complete, native Russian localization (`ResolvedLanguage::Ru`). Automatically resolved via `LANG`/`LC_ALL` or explicitly configured in `config.toml`.

---

## 🏗️ Architecture & Process Model

Wayloop isolates responsibilities across lightweight processes spawned from the same binary:

```text
┌────────────────────────────────────────────────────────────────────────┐
│                        Wayland Compositor                              │
│   (Global Shortcuts: Super+Shift+S, Print -> 'wayloop capture ...')    │
└──────────────────┬─────────────────────────────────────────────────────┘
                   │
                   ▼
┌──────────────────────────────────────────────┐
│           wayloop daemon                     │  ~2-4 MB RAM
│  - flock ($XDG_RUNTIME_DIR/wayloop.lock)     │  0 MB VRAM
│  - 0600 Socket + SO_PEERCRED Verification    │
│  - Persistent Clipboard Ownership (Stage 2)  │
│  - Isolated Providers (tokio::spawn)         │
│  - D-Bus System Notifications                │
└──────▲───────────────────────────────▲───────┘
       │ IPC                           │ IPC (crop metadata)
       │ (TriggerCapture)              │
┌──────┴──────────────┐         ┌──────┴───────────────────────────────┐
│ wayloop capture     │         │ wayloop __overlay (Transient)        │
│ CLI Client Trigger  │         │  - CPU layer-shell (SCTK + tiny-skia)│
│ (One-shot exit)     │         │  - Full frame grab (screencopy)      │
└─────────────────────┘         │  - Freeform lasso & dynamic capsule  │
                                │  - Dual Watchdog (90s idle + SIGKILL)│
                                └──────────────────────────────────────┘
```

### Workspace Structure

```
wayloop/
├── Cargo.toml                  # Workspace manifest, Clippy deny rules & panic="abort"
├── src/
│   ├── main.rs                 # Bilingual CLI (daemon, capture, status, stop)
│   ├── daemon.rs               # Background daemon, flock, 0600 socket, SO_PEERCRED & task dispatch
│   ├── client.rs               # Unix domain socket IPC client transport (control + binary PNG)
│   ├── notify.rs               # Localized D-Bus desktop notifications (zbus)
│   └── overlay_mgr.rs          # Overlay child lifecycle & SIGTERM-to-SIGKILL toggle manager
└── crates/
    ├── wayloop-core/           # Config (TOML), Theme, Geometry, Storage, i18n & IPC
    ├── wayloop-capture/        # zwlr-screencopy-v1, pixel normalization & PNG encoding
    ├── wayloop-clipboard/      # Persistent Wayland clipboard engine (wl-clipboard-rs)
    ├── wayloop-overlay/        # (Stage 3) Layer-shell CPU overlay (SCTK + tiny-skia)
    ├── wayloop-providers/      # (Stage 4) ActionProvider: Google Lens, URL validation
    └── wayloop-result/         # (Stage 5) Floating xdg-toplevel result window
```

---

## ✨ Features

- 📸 **Native Wayland Capture**: Direct capture via `zwlr-screencopy-v1` and `ext-image-copy-capture-v1` with zero mouse cursor pollution (`overlay_cursor = false`).
- 🎨 **Pixel Normalization**: Automatic conversion of `ARGB8888`, `XRGB8888`, `ABGR8888`, `XBGR8888`, `RGBA8888`, `BGRA8888`, stride padding, and `y_invert` buffers into standardized `RGBA8`.
- 🔒 **Atomic File Saving**: Path traversal protection (stripping `..` and slashes), permissions mode `0600` on temporary files, immediate `rename`, and collision resolution (`_1`, `_2`).
- 🛡️ **Dual Watchdog**: 90-second client inactivity auto-close coupled with guaranteed 200 ms daemon `SIGKILL` on hotkey toggle prevents frozen screen lockups.
- ⚡ **IPC Frame Safety**: 4-byte big-endian length prefix, strict payload pre-allocation limits (`byte_len <= 50 MB`), and 5-second socket read timeouts protect against OOM and hung connections.
- 🌐 **Localized CLI Interface**: Custom clap help templates for Russian and English, hiding unlocalized enum internals when running under Russian locales.

---

## 💻 CLI Usage

```bash
# Start the background daemon (add to compositor autostart)
wayloop daemon

# Query running daemon status (PID, uptime, overlay state, clipboard)
wayloop status

# Direct full-screen capture with atomic save (no GUI overlay)
wayloop capture --mode full --action save

# Direct full-screen capture copied to persistent Wayland clipboard via daemon
wayloop capture --mode full --action copy

# Instant freeform Circle to Search with Google Lens (Stage 4)
wayloop capture --mode lasso --action lens --no-toolbar

# Instant rectangular screenshot copied to clipboard (Stage 3)
wayloop capture --mode rect --action copy --no-toolbar

# Stop background daemon
wayloop stop
```

### CLI Options

```text
Usage: wayloop <COMMAND>

Commands:
  daemon   Run background daemon
  capture  Trigger screen capture and overlay
  status   Check background daemon status
  stop     Stop background daemon

Options:
  -h, --help     Print help
  -V, --version  Print version

Capture Options:
  -m, --mode <MODE>      Screen selection mode (rect, lasso, full)
  -a, --action <ACTION>  Target action on cropped area (copy, save, lens, ai)
      --no-toolbar       Hide toolbar capsule (instant capture with one gesture)
```

---

## ⌨️ Wayland Compositor Integration

Wayloop delegates global shortcut bindings to your compositor. Configure them in your window manager:

### Hyprland (`~/.config/hypr/hyprland.conf`)

```ini
# Start daemon at startup
exec-once = wayloop daemon

# Default capture with dynamic toolbar capsule
bind = , Print, exec, wayloop capture

# Instant Circle to Search gesture (lasso -> Google Lens)
bind = SUPER SHIFT, S, exec, wayloop capture --mode lasso --action lens --no-toolbar

# Instant rectangular screenshot to clipboard
bind = SUPER SHIFT, C, exec, wayloop capture --mode rect --action copy --no-toolbar

# Instant full-screen screenshot saved to disk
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

## ⚙️ Configuration

Configuration is loaded from `~/.config/wayloop/config.toml`:

```toml
[general]
language = "auto"                 # "en" | "ru" | "auto"
default_mode = "lasso"            # "rect" | "lasso" | "full"
default_action = "copy"           # "copy" | "save" | "lens" | "ai"
show_toolbar = true               # Show toolbar capsule on standard launch
scroll_switches_action = true     # Mouse scroll wheel cycles actions before gesture starts

[security]
overlay_idle_timeout_secs = 90    # Watchdog inactivity auto-close timeout
overlay_kill_grace_ms = 200       # Grace period before SIGKILL on hotkey toggle
max_ipc_payload_mb = 50           # Strict IPC frame limit checked before buffer allocation
offline_only = false              # Hard-block all network providers

[toolbar]
# Presets: "top-center" | "top-left" | "top-right" | "bottom-center" | "bottom-left" | "bottom-right"
# Or exact coordinates: position = { x = 640, y = 24 }
position = "top-center"
margin = 16                       # Margin from screen edge in logical pixels

[selection]
min_selection_px = 8              # Ignore accidental clicks smaller than 8x8 px
lasso_padding = 4                 # Extra bounding box margin around drawn curves (px)
dim_opacity = 0.42                # Screen dimming opacity outside selection (0.0 .. 1.0)
stroke_width = 2.5                # Outline stroke width

[theme]
background = "#181825E6"          # Capsule & result window background (RGBA hex)
accent = "#38BDF8FF"              # Active icon and selection outline color
foreground = "#F8FAFCFF"          # Text and inactive icon color
corner_radius = 12                # Border radius in logical pixels
font_family = "Noto Sans"

[storage]
save_dir = "~/Pictures/Screenshots"
filename_format = "wayloop_%Y-%m-%d_%H-%M-%S.png"

[providers.google_lens]
max_dimension = 1100              # Long-edge downscale before upload
upload_format = "jpeg"            # "jpeg" | "webp"
quality = 85
timeout_secs = 10
allowed_domains = ["lens.google.com", "www.google.com"]

[notifications]
on_error = true                   # Notify on network timeouts and provider failures
on_save = true                    # Notify with destination path on atomic save
on_copy = false                   # Quiet clipboard copy without notification popups

[result_window]
backend = "toplevel"              # "toplevel" (floating window) | "layer_shell"
width = 460
height = 540
```

---

## 🚀 Installation & Building

### Prerequisites

- Linux (Gentoo or any modern distribution on Wayland)
- Rust toolchain (edition 2024 / 1.85+)
- Wayland development headers (`wayland-client`)

### Build from Source

```bash
git clone https://github.com/Denxrc/wayloop.git
cd wayloop
cargo build --release
```

The compiled binary will be placed at `target/release/wayloop`. Install it to your user path:

```bash
install -Dm755 target/release/wayloop ~/.local/bin/wayloop
```

### Verification & Quality Assurance

```bash
# Check code formatting
cargo fmt --check

# Check workspace with strict Clippy warnings
cargo clippy --workspace --all-targets -- -D warnings

# Run all unit and integration tests
cargo test --workspace
```

---

## 🗺️ Roadmap

- [x] **v0.0: Core Foundation & Capture** *(Complete)*
  - [x] Workspace setup with `#![forbid(unsafe_code)]` and Clippy denies
  - [x] Exclusive `flock` lock (`wayloop.lock`) preventing duplicate daemon instances
  - [x] Secure Unix domain socket (`0600`) with caller UID verification via `SO_PEERCRED`
  - [x] Native `zwlr-screencopy-v1` capture with pixel normalization & PNG encoding
  - [x] Atomic disk save (`0600` temp file + rename, path sanitization, auto-increment suffixes)
  - [x] Dual-language architecture (`en` / `ru`) in CLI, help rendering, and system logs
- [x] **v1.0: Clipboard Engine & Protected IPC** *(Complete)*
  - [x] Connect `wayloop-clipboard` on `wl-clipboard-rs` inside the background daemon
  - [x] Binary PNG crop transmission over IPC with pre-allocation size checks (`byte_len <= 50 MB`)
  - [x] Task isolation in `tokio::spawn`, D-Bus notifications (`zbus`), and toggle hotkey handling
- [ ] **v2.0: CPU Overlay, Capsule & Watchdog** *(In progress)*
  - [ ] Multi-output `zwlr-layer-shell-v1` CPU surfaces via `smithay-client-toolkit` + `tiny-skia`
  - [ ] Dynamic toolbar capsule rendering with boundary clamping and mouse scroll switching
  - [ ] Freeform lasso curve smoothing, bounding box computation, and `--no-toolbar` mode
  - [ ] Dual Watchdog (90s idle timeout + 200ms `SIGKILL` on toggle) & `panic = "abort"`
- [ ] **v3.0: Google Lens & Network Security (v0.1 MVP)**
  - [ ] `ActionProvider` trait with `requires_network()` and `offline_only` enforcement
  - [ ] Long-edge downsampling (~1100 px), EXIF stripping, and multipart POST via `rustls`
  - [ ] Strict URL validation (HTTPS only + domain allowlist) before calling system browser
- [ ] **v4.0: Floating Result Window, Vision LLM & Local OCR**
  - [ ] Floating window (`xdg-toplevel`) on `iced` / `egui` for text responses
  - [ ] Multi-modal Vision API streaming (Gemini, OpenAI, Ollama) over Server-Sent Events (SSE)
  - [ ] Secure secret storage via `oo7` (Secret Service) and mode `0600` token files
  - [ ] Pure Rust local OCR engine (`ocrs`)

---

## 📄 License

This project is licensed under the [MIT License](LICENSE).
