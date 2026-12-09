# Wayloop — Architecture, Security Invariants & Development Guide

[English](ARCHITECTURE.md) | [Русский](ARCHITECTURE.ru.md) · [README](README.md)

> **Notice for contributors and AI agents**: This document is the canonical reference for the **Wayloop** architecture, security invariants, Wayland protocol constraints, internationalization (i18n) rules, and staged roadmap. Statements marked **Implemented (`v1.0.2`)** describe code currently in the repository; sections marked **Planned (Stage 3–5)** specify target designs for upcoming milestones.

---

## Table of Contents

1. [System Overview & Core Philosophy](#1-system-overview--core-philosophy)
2. [Repository & Workspace Structure](#2-repository--workspace-structure)
   - [2.1 Cargo Workspace & Feature Flags](#21-cargo-workspace--feature-flags)
   - [2.2 Module Responsibilities & Key Symbols](#22-module-responsibilities--key-symbols)
3. [Process Architecture & Lifecycles](#3-process-architecture--lifecycles)
   - [3.1 Monolith Multi-Process Model](#31-monolith-multi-process-model)
   - [3.2 Daemon Lifecycle (`flock`, `0600` Socket, `SO_PEERCRED`)](#32-daemon-lifecycle-flock-0600-socket-so_peercred)
   - [3.3 Capture & Planned Overlay Session Lifecycle](#33-capture--planned-overlay-session-lifecycle)
   - [3.4 Dual Watchdog & Screen-Freeze Prevention](#34-dual-watchdog--screen-freeze-prevention)
4. [Wayland Protocol Specifics & Pitfalls](#4-wayland-protocol-specifics--pitfalls)
   - [4.1 Screen Capture & Pixel Normalization](#41-screen-capture--pixel-normalization)
   - [4.2 Wayland Clipboard Ownership & Lifetime](#42-wayland-clipboard-ownership--lifetime)
   - [4.3 Multi-Monitor & Fractional Scaling (HiDPI)](#43-multi-monitor--fractional-scaling-hidpi)
   - [4.4 Freeform Lasso Geometry & Bounding Box](#44-freeform-lasso-geometry--bounding-box)
   - [4.5 Graphical Backends: `layer-shell` vs `xdg-toplevel`](#45-graphical-backends-layer-shell-vs-xdg-toplevel)
5. [Bilingual Model & Internationalization (i18n)](#5-bilingual-model--internationalization-i18n)
6. [Security Invariants & Safety Contracts](#6-security-invariants--safety-contracts)
7. [Staged Development Roadmap & Definition of Done](#7-staged-development-roadmap--definition-of-done)
8. [Extension Playbook](#8-extension-playbook)
9. [Verification Gate & Git Conventions](#9-verification-gate--git-conventions)

---

## 1. System Overview & Core Philosophy

**Wayloop** is a monolithic, fault-tolerant visual search (*Circle to Search*), screenshot, and Wayland clipboard utility written in Rust. It replaces brittle pipelines of `grim` + `slurp` + `wl-copy` + shell scripts with a single native binary (`wayloop`).

### Six Architectural Pillars

1. **Single-Gesture UX (No Post-Capture Menus)**:
   - Capture mode and target action are chosen upfront (via CLI flags now, and via the top capsule in Stage 3). Releasing the mouse button immediately dispatches the action and closes the overlay without confirmation dialogs.
2. **RAM-First (Zero Disk Clutter)**:
   - Screen frames, clipboard buffers, and future network payloads stay strictly in RAM. Disk is touched only on explicit `save` actions, using atomic writes.
3. **0 MB Idle VRAM & Fast Startup**:
   - `wayloop daemon` runs completely headless (no GUI/GPU contexts). The planned Stage 3 overlay renders on CPU via `smithay-client-toolkit` + `tiny-skia` to avoid GPU driver warmup latency.
4. **Single Binary, Modular Workspace**:
   - Users deploy a single `wayloop` binary, while internal subsystems are isolated in workspace crates (`wayloop-core`, `wayloop-capture`, `wayloop-clipboard`, plus planned Stage 3–5 crates).
5. **Least Privilege & Fault Isolation**:
   - Requires no `root`, SUID, or `/dev/input` access. Global hotkeys live in the Wayland compositor. Background crop actions execute inside isolated `tokio::spawn` tasks so a clipboard/provider error cannot crash the daemon.
6. **Strict Staged Delivery (No Feature Creep)**:
   - Work advances strictly across 5 stages. Dependencies and crates from future stages are not pulled in ahead of time.

---

## 2. Repository & Workspace Structure

### 2.1 Cargo Workspace & Feature Flags

```text
wayloop/
├── Cargo.toml                          # Workspace manifest, forbid(unsafe_code), strict Clippy, panic="abort"
├── Cargo.lock
├── src/
│   ├── main.rs                         # CLI entrypoint (daemon, capture, status, stop)
│   ├── daemon.rs                       # Headless daemon: flock, 0600 socket, SO_PEERCRED, binary IPC
│   ├── client.rs                       # Unix socket IPC client (control + binary PNG frames)
│   ├── notify.rs                       # Localized D-Bus notifications via zbus
│   └── overlay_mgr.rs                  # Overlay child tracking & SIGTERM -> SIGKILL grace toggle
└── crates/
    ├── wayloop-core/                   # Config (TOML), geometry, atomic storage, i18n, IPC protocol
    ├── wayloop-capture/                # CaptureBackend trait, WlrScreencopyBackend, RGBA8 normalization, PNG
    ├── wayloop-clipboard/              # Persistent Wayland clipboard engine (wl-clipboard-rs)
    ├── wayloop-overlay/                # [Planned — Stage 3] CPU layer-shell overlay (SCTK + tiny-skia)
    ├── wayloop-providers/              # [Planned — Stage 4] ActionProvider trait, Google Lens, URL allowlist
    └── wayloop-result/                 # [Planned — Stage 5] Floating xdg-toplevel window (LLM/OCR)
```

#### Implemented Cargo Features (`Cargo.toml`)

| Feature | Status | Dependencies | Purpose |
| :--- | :--- | :--- | :--- |
| `default` | Implemented | `["notify"]` | Standard release build with D-Bus desktop notifications |
| `notify` | Implemented | `dep:zbus` (`zbus` 6.x, `tokio`) | Localized `org.freedesktop.Notifications.Notify` delivery |
| `portal-fallback` | Planned (Stage 5) | `ashpd` | XDG Desktop Portal capture fallback for GNOME/KDE |
| `google-lens` | Planned (Stage 4) | `reqwest` (`rustls`), `url`, `open` | Direct Google Lens upload and validated HTTPS browser launch |
| `landlock` | Planned (Stage 3) | `landlock` | Kernel-level sandboxing for `__overlay` without root |
| `ai-window` | Planned (Stage 5) | `wayloop-result`, `iced`/`egui`, `oo7` | Floating result window and Secret Service key storage |
| `local-ocr` | Planned (Stage 5) | `ocrs`, `rten` | Offline pure-Rust OCR engine |

---

### 2.2 Module Responsibilities & Key Symbols

| File Path | Status | Responsibility | Key Types / Functions |
| :--- | :--- | :--- | :--- |
| [src/main.rs](src/main.rs) | Implemented | `clap` CLI, bilingual help (`build_cli_command`), direct `full` save/copy routing | `Cli`, `Commands`, `CaptureArgs`, `build_cli_command()`, `build_submit_crop_message()`, `capture_full_png()` |
| [src/daemon.rs](src/daemon.rs) | Implemented | Daemon loop, `flock`, async `bind_secure_socket()`, `SO_PEERCRED`, bounded semaphores (`MAX_CONCURRENT_IPC_CONNECTIONS`, `MAX_INFLIGHT_CROP_TASKS`), shutdown drain (`SHUTDOWN_DRAIN_TIMEOUT`) | `run_daemon()`, `run_daemon_with_parts()`, `handle_client()`, `handle_submit_crop()`, `execute_crop_action()`, `acquire_daemon_lock()`, `check_peer_credentials()`, `bind_secure_socket()` |
| [src/client.rs](src/client.rs) | Implemented | Unix socket IPC client transport (3s control timeout, 10s binary timeout) | `send_ipc_request()`, `send_ipc_crop()` |
| [src/notify.rs](src/notify.rs) | Implemented | Gated bilingual D-Bus notifications with cached `zbus::Connection` (reconnect-on-error) and 3s timeout (`DBUS_NOTIFY_TIMEOUT`) | `Notifier` (`notify_saved()`, `notify_copied()`, `notify_error()`) |
| [src/overlay_mgr.rs](src/overlay_mgr.rs) | Implemented | Active overlay child tracking and `SIGTERM` -> grace -> `SIGKILL` cancellation | `OverlayManager`, `OverlayCancelOutcome` |
| [crates/wayloop-core/src/lib.rs](crates/wayloop-core/src/lib.rs) | Implemented | Core crate root and public re-exports | `#![forbid(unsafe_code)]`, re-exports |
| [crates/wayloop-core/src/error.rs](crates/wayloop-core/src/error.rs) | Implemented | Typed core errors (`thiserror`) | `CoreError`, `CoreResult<T>` |
| [crates/wayloop-core/src/config.rs](crates/wayloop-core/src/config.rs) | Implemented | TOML config loader (`~/.config/wayloop/config.toml` / `$XDG_CONFIG_HOME`) | `Config::load()`, `Config::load_or_default()`, `SecurityConfig::effective_max_ipc_payload_bytes()`, `ToolbarPosition`, `StorageConfig`, `NotificationsConfig`, `ResolvedLanguage` |
| [crates/wayloop-core/src/geometry.rs](crates/wayloop-core/src/geometry.rs) | Implemented | Logical/physical crop geometry, lasso bounding box, toolbar clamping | `Point`, `Dimensions`, `CropRect`, `bounding_box_from_points()`, `compute_toolbar_position()` |
| [crates/wayloop-core/src/storage.rs](crates/wayloop-core/src/storage.rs) | Implemented | Atomic PNG write (`0600` temp + `sync_all` + `renameat_with(..., RenameFlags::NOREPLACE)`), path traversal sanitization, `_1` suffixes | `sanitize_filename()`, `resolve_unique_target_path()`, `SimpleDateTime`, `save_image_atomically()` |
| [crates/wayloop-core/src/ipc.rs](crates/wayloop-core/src/ipc.rs) | Implemented | 4-byte BE length-prefixed JSON frames, zero-copy payload decoding, private runtime dir resolution, PNG magic check | `IpcMessage`, `IpcResponse`, `DaemonStatus`, `PNG_MAGIC`, `is_valid_png_header()`, `encode_ipc_frame()`, `decode_ipc_frame()`, `decode_ipc_payload()` |
| [crates/wayloop-core/src/i18n.rs](crates/wayloop-core/src/i18n.rs) | Implemented | Static `EN_MESSAGES` / `RU_MESSAGES` tables and Russian `clap` help templates | `Messages`, `get_messages()`, `RU_ROOT_HELP_TEMPLATE`, `RU_SUBCOMMAND_HELP_TEMPLATE` |
| [crates/wayloop-capture/src/lib.rs](crates/wayloop-capture/src/lib.rs) | Implemented | Capture crate root, frame struct, backend trait | `CapturedFrame`, `CaptureBackend` (`name()`, `capture_screen()`) |
| [crates/wayloop-capture/src/error.rs](crates/wayloop-capture/src/error.rs) | Implemented | Typed capture errors | `CaptureError`, `CaptureResult<T>` |
| [crates/wayloop-capture/src/pixel.rs](crates/wayloop-capture/src/pixel.rs) | Implemented | `wl_shm` pixel format normalization to `RGBA8` (`y_invert`, stride) & PNG encoding | `ShmPixelFormat`, `normalize_to_rgba8()`, `encode_to_png()` |
| [crates/wayloop-capture/src/wlr_screencopy.rs](crates/wayloop-capture/src/wlr_screencopy.rs) | Implemented | `zwlr-screencopy-v1` capture (`overlay_cursor = 0`) on primary `wl_output` | `WlrScreencopyBackend` |
| [crates/wayloop-clipboard/src/lib.rs](crates/wayloop-clipboard/src/lib.rs) | Implemented | Persistent Wayland clipboard via `wl-clipboard-rs` on dedicated OS threads + generation guard | `ClipboardPayload`, `ClipboardBackend`, `WlClipboardBackend`, `ClipboardManager` |
| [crates/wayloop-clipboard/src/error.rs](crates/wayloop-clipboard/src/error.rs) | Implemented | Typed clipboard errors | `ClipboardError`, `ClipboardResult<T>` |
| `crates/wayloop-overlay/src/lib.rs` | Planned (Stage 3) | Full-screen CPU layer-shell overlay (SCTK + `tiny-skia`) | `OverlayApp`, `run_overlay()` |
| `crates/wayloop-providers/src/lib.rs` | Planned (Stage 4) | `ActionProvider` trait, Google Lens client, URL allowlist validator | `ActionProvider`, `ActionOutcome` |
| `crates/wayloop-result/src/lib.rs` | Planned (Stage 5) | Floating `xdg-toplevel` window for LLM streaming & OCR output | `ResultWindow` |

---

## 3. Process Architecture & Lifecycles

### 3.1 Monolith Multi-Process Model

On Wayland, clipboard selections survive only as long as the owning client serves paste requests, while keeping a permanent GPU/GUI context inside a background daemon wastes 50–100 MB of VRAM on discrete GPUs. Wayloop splits responsibilities across processes launched from the single `wayloop` binary:

```mermaid
flowchart TD
    subgraph DProcess ["wayloop daemon (Implemented — Headless Background Process)"]
        D_Lock["flock lock (wayloop.lock)"]
        D_Sock["0600 Unix Socket (wayloop.sock)"]
        D_Auth["UID Check (SO_PEERCRED)"]
        D_Clip["ClipboardManager (wl-clipboard-rs OS threads)"]
        D_Spawn["Isolated Workers (tokio::spawn)"]
        D_Notify["D-Bus Notifications (zbus)"]
        D_OMgr["OverlayManager (SIGTERM -> SIGKILL)"]

        D_Lock --> D_Sock --> D_Auth --> D_Spawn
        D_Spawn --> D_Clip
        D_Spawn --> D_Notify
        D_Auth --> D_OMgr
    end

    subgraph CLIProcess ["wayloop capture [args] (Implemented — CLI Trigger)"]
        C_Args["Parse CLI Flags (--mode, --action, --no-toolbar)"]
        C_Full["Full-Screen Save / SubmitCrop Copy (v1.0.2)"]
        C_Send["Send TriggerCapture via IPC"]
        C_Args --> C_Full
        C_Args --> C_Send
    end

    subgraph OProcess ["wayloop __overlay (Planned Stage 3 — Transient Capture Process)"]
        O_Cap["Grab Screen Frame (zwlr-screencopy-v1)"]
        O_SCTK["Layer-Shell Surfaces on All Outputs (SCTK)"]
        O_HUD["CPU Render Capsule & Selection (tiny-skia)"]
        O_Crop["Crop in RAM"]
        O_IPC["Send SubmitCrop + Raw PNG"]
        O_Exit["exit(0) -> 100% RAM Reclaimed"]

        O_Cap --> O_SCTK --> O_HUD --> O_Crop --> O_IPC --> O_Exit
    end

    subgraph RProcess ["wayloop __result (Planned Stage 5 — Result Window)"]
        R_Top["Floating xdg-toplevel (app_id: wayloop-result)"]
        R_Stream["SSE LLM Streaming / Local OCR"]
        R_Top --> R_Stream
    end

    C_Send -- "Unix Socket" --> D_Sock
    C_Full -- "SubmitCrop + PNG (full --action copy)" --> D_Sock
    D_OMgr -. "Spawns via current_exe() [Stage 3]" .-> OProcess
    O_IPC -. "4-byte len + JSON + PNG [Stage 3]" .-> D_Sock
    D_Spawn -. "Spawns for LLM / OCR [Stage 5]" .-> RProcess
```

---

### 3.2 Daemon Lifecycle (`flock`, `0600` Socket, `SO_PEERCRED`)

Implemented in [src/daemon.rs](src/daemon.rs):

```mermaid
flowchart TD
    Start["wayloop daemon"] --> LockCheck{"Acquire non-blocking flock on wayloop.lock?"}
    LockCheck -- "WouldBlock (already running)" --> ExitOk["Log & exit(0)"]
    LockCheck -- "Acquired" --> CleanSock["Probe existing wayloop.sock; remove if stale"]

    CleanSock --> BindSock["Bind $XDG_RUNTIME_DIR/wayloop.sock"]
    BindSock --> ChmodSock["Set permissions 0600"]
    ChmodSock --> Loop["Accept loop (UnixListener)"]

    Loop --> Conn["Incoming connection"]
    Conn --> PeerCred{"SO_PEERCRED: client UID == daemon UID?"}

    PeerCred -- "Mismatch" --> Reject["Reject & close connection"]
    PeerCred -- "Match" --> Task["tokio::spawn(handle_client)"]

    Task --> ReadHdr["Read 4-byte u32 BE length (5s CLIENT_IO_TIMEOUT)"]
    ReadHdr --> LimitCheck{"len <= max_ipc_payload_mb (50 MB)?"}

    LimitCheck -- "Exceeded" --> ErrLimit["Return IpcResponse::Error, close socket"]
    LimitCheck -- "Valid" --> Alloc["Allocate buffer & decode IpcMessage"]

    Alloc --> Route["Dispatch: StatusRequest / StopRequest / TriggerCapture / SubmitCrop"]
    Reject --> Loop
    ErrLimit --> Loop
    Route --> Loop
```

---

### 3.3 Capture & Planned Overlay Session Lifecycle

- **Current (`v1.0.2`)**:
  - `wayloop capture --mode full --action save` captures the first `wl_output` directly via `WlrScreencopyBackend` inside `tokio::task::spawn_blocking`, saves atomically without requiring the daemon, and dispatches `Notifier::notify_saved`.
  - `wayloop capture --mode full --action copy` captures via `WlrScreencopyBackend` inside `tokio::task::spawn_blocking`, validates dimensions and payload limits (`build_submit_crop_message`), and sends `IpcMessage::SubmitCrop` + raw PNG bytes to the daemon (`send_ipc_crop`).
  - Any other `wayloop capture` invocation sends `IpcMessage::TriggerCapture` to the daemon: if an overlay child is registered in `OverlayManager`, it cancels it (`"overlay_cancelled"`); otherwise it returns `IpcResponse::Error` with localized `overlay_not_implemented`. CLI commands (`capture`, `status`, `stop`) exit with non-zero status on error or unreachable daemon.
- **Planned (Stage 3)**: `TriggerCapture` spawns `wayloop __overlay` via `std::env::current_exe()`, captures all outputs, draws the capsule/lasso on CPU, sends `SubmitCrop` + PNG to the daemon, and exits immediately.

---

### 3.4 Dual Watchdog & Screen-Freeze Prevention

Because a Stage 3 full-screen overlay uses `KeyboardInteractivity::Exclusive` on the `Overlay` layer, any hang would lock user input. Two independent watchdogs prevent permanent lockups:

1. **Daemon-Side Toggle Watchdog (`OverlayManager`, Implemented in [src/overlay_mgr.rs](src/overlay_mgr.rs))**:
   - On `TriggerCapture` while an overlay child is active (or on daemon shutdown), `OverlayManager::cancel_active(grace_ms)` sends `SIGTERM` via `rustix::process::kill_process`, awaits exit up to `security.overlay_kill_grace_ms` (default `200` ms), and escalates to `SIGKILL` + `wait()` to prevent zombie processes.
2. **Overlay Inactivity Watchdog (Planned — Stage 3)**:
   - Inside `__overlay`, an idle timer (`security.overlay_idle_timeout_secs`, default `90` s) resets on pointer/keyboard events and forces `exit(0)` on expiration. Combined with `panic = "abort"` in `[profile.release]`, a crashed overlay cannot linger over the desktop.

---

## 4. Wayland Protocol Specifics & Pitfalls

### 4.1 Screen Capture & Pixel Normalization

Implemented in [crates/wayloop-capture](crates/wayloop-capture/src/lib.rs):
- **`CaptureBackend` trait**: currently implemented by `WlrScreencopyBackend` (`zwlr-screencopy-v1` v1–v3). Support for `ext-image-copy-capture-v1` and XDG Desktop Portal (`ashpd`) is planned for later stages.
- **v3 Negotiation & Safe SHM Fallback**: `WlrScreencopyBackend` waits for `Event::BufferDone` on v3 frames to pick a supported `wl_shm` format (preventing failures on 10-bit/HDR compositors), handles `WEnum::Unknown` without hanging, validates SHM parameters before allocation, and creates fallback SHM files via exclusive `O_EXCL` (`create_new(true)`) + immediate unlink.
- **Cursor exclusion**: `capture_output(0, target_output, ...)` always passes `overlay_cursor = 0` (`false`) so the pointer never pollutes screenshots or OCR/Lens crops.
- **Pixel normalization ([pixel.rs](crates/wayloop-capture/src/pixel.rs))**: normalizes `Argb8888`, `Xrgb8888`, `Abgr8888`, `Xbgr8888`, `Rgba8888`, and `Bgra8888`, handles row `stride` padding and `y_invert` via checked buffer math and chunked row iteration (`as_chunks::<4>()`), and encodes lossless `RGBA8` PNGs via `image`.
- **Current multi-monitor scope (`v1.0.2`)**: `WlrScreencopyBackend::capture_screen()` currently captures the first bound `wl_output` (`&outputs[0]`); multi-output per-screen capture and active-monitor tracking arrive in Stage 3.

### 4.2 Wayland Clipboard Ownership & Lifetime

Implemented in [crates/wayloop-clipboard](crates/wayloop-clipboard/src/lib.rs):
- Wayland has no central clipboard store; the daemon owns selections via `wl-clipboard-rs` (`ext-data-control-v1` / `zwlr-data-control-v1`).
- **Threading model**: `WlClipboardBackend::copy` calls `Options::prepare_copy` synchronously (so protocol/connection errors fail fast and return `ClipboardError`), then spawns a dedicated named OS thread (`"wayloop-clipboard"`) running `prepared.serve()`. Using `std::thread` rather than `tokio::task::spawn_blocking` prevents `wayloop stop` from hanging Tokio runtime shutdown while `serve()` waits for another app to overwrite the clipboard.
- **Generation guard & RAII rollback**: `ClipboardManager` serializes concurrent copies with poison-resilient `copy_lock: Mutex<()>` and tracks active selection IDs in `ClipboardState { next_gen, active_gens }`. A `RollbackGuard` cleans up failed or panicked copy attempts, and `ClearGuard` removes only its own generation ID when an older selection thread exits so it cannot falsely clear `has_clipboard_data` for a newer selection.

### 4.3 Multi-Monitor & Fractional Scaling (HiDPI)

- Core coordinate helpers are implemented in [crates/wayloop-core/src/geometry.rs](crates/wayloop-core/src/geometry.rs): `CropRect::to_physical(scale_factor)` converts logical pointer coordinates into physical buffer pixels, and `compute_toolbar_position()` clamps the capsule within display bounds.
- Full multi-output surface creation, `wl_pointer::enter` active-output detection, and `wp-fractional-scale-v1` binding will be wired in `wayloop-overlay` (Stage 3).

### 4.4 Freeform Lasso Geometry & Bounding Box

Implemented in [crates/wayloop-core/src/geometry.rs](crates/wayloop-core/src/geometry.rs):
- `bounding_box_from_points(&[Point])` computes the enclosing `CropRect` from freehand cursor samples.
- `CropRect::is_valid(min_selection_px)` rejects accidental clicks smaller than `selection.min_selection_px` (default `8` px).
- `CropRect::apply_padding_and_clamp(lasso_padding, screen)` expands the bounding box by `selection.lasso_padding` (default `4` px) and clamps to display dimensions.

### 4.5 Graphical Backends: `layer-shell` vs `xdg-toplevel`

| Subsystem | Wayland Protocol | Planned Stack | Rationale |
| :--- | :--- | :--- | :--- |
| **Overlay & Capsule** (Stage 3) | `zwlr-layer-shell-v1` (`Overlay` layer) | `smithay-client-toolkit` + `tiny-skia` | CPU-only render, ~10–15 ms startup, 0 MB VRAM, no GPU warmup, exclusive Esc grab |
| **Result Window** (Stage 5) | `xdg-toplevel` (`app_id = "wayloop-result"`) | `iced` or `egui` | Text selection, scrolling, Markdown rendering, draggable floating window |

---

## 5. Bilingual Model & Internationalization (i18n)

- **English (`ResolvedLanguage::En`)** is the canonical default language; **Russian (`ResolvedLanguage::Ru`)** is a first-class built-in localization.
- Language is configured via `[general].language = "en" | "ru" | "auto"` (resolved from `LC_ALL` -> `LC_MESSAGES` -> `LANG` when `auto`).
- **No hardcoded user-facing strings**: all CLI descriptions, user-level logs, IPC error responses, and D-Bus notifications must be defined in `Messages` (`EN_MESSAGES` and `RU_MESSAGES`) inside [crates/wayloop-core/src/i18n.rs](crates/wayloop-core/src/i18n.rs).
- Russian CLI `--help` rendering is configured in `build_cli_command()` ([src/main.rs](src/main.rs)) using `RU_ROOT_HELP_TEMPLATE`, `RU_SUBCOMMAND_HELP_TEMPLATE`, and `.hide_possible_values(true)`.
- Source code comments, docstrings (`///`), and Git commit messages are written strictly in English.

---

## 6. Security Invariants & Safety Contracts

1. **Zero-Panic & `#![forbid(unsafe_code)]`**: Every crate enforces `#![forbid(unsafe_code)]`. `[workspace.lints.clippy]` denies `unwrap_used`, `expect_used`, `panic`, `todo`, and `unimplemented` outside `#[cfg(test)]`.
2. **IPC Socket & Runtime Protection (`0600` + `SO_PEERCRED` + `0700`)**: `get_runtime_dir()` verifies `0700` ownership and non-symlink directory invariants on fallback runtime paths. Daemon's `bind_secure_socket()` refuses to overwrite non-socket paths, creates `$XDG_RUNTIME_DIR/wayloop.sock` with mode `0600`, and verifies every client's UID via `rustix::net::sockopt::socket_peercred` (rustix `1.x`).
3. **Pre-Allocation IPC Limits, Semaphores & Strict Config**: `Config::load()` fails fast on an invalid existing `config.toml` so security flags like `offline_only` cannot silently revert. `SecurityConfig::effective_max_ipc_payload_bytes()` enforces a 1 MB minimum floor, `accept_loop` bounds IPC connections (`MAX_CONCURRENT_IPC_CONNECTIONS = 32`), and `handle_submit_crop` acquires a `crop_semaphore` permit (`MAX_INFLIGHT_CROP_TASKS = 4`) and checks `0 < byte_len <= max_ipc_payload_bytes` **strictly before** allocating `Vec<u8>`. Daemon validates PNG magic (`PNG_MAGIC`) via `is_valid_png_header()`, uses `5s` (`CLIENT_IO_TIMEOUT`) / `10s` (`BINARY_READ_TIMEOUT`) timeouts, and drains in-flight crop tasks on shutdown (`SHUTDOWN_DRAIN_TIMEOUT`).
4. **Atomic File Saving & Path Traversal Protection**: [storage.rs](crates/wayloop-core/src/storage.rs) rejects `/`, `\`, `..`, null bytes, and dot-only filenames (`sanitize_filename`), writes to a `0600` temporary file in `save_dir`, calls `sync_all()`, and atomically publishes via `rustix::fs::renameat_with(..., RenameFlags::NOREPLACE)` (falling back to `fs::hard_link`), preventing TOCTOU overwrites via `_1`, `_2` suffixes.
5. **Dual Watchdog**: `OverlayManager` enforces `SIGTERM` -> `overlay_kill_grace_ms` -> `SIGKILL`, paired with the planned 90s `__overlay` inactivity timer and `panic = "abort"`.
6. **URL Validation & Allowlist (Stage 4)**: External URLs returned by providers must be parsed via `url`, restricted to `https://`, and matched against `allowed_domains` before launching a browser; `security.offline_only = true` blocks all network providers.
7. **Log Sterility & Secret Hygiene**: Never log raw PNG bytes, clipboard contents, cookies (`SOCS`), or API keys. Stage 5 API keys will load from Secret Service (`oo7`), env vars, or `0600` token files—never plaintext `config.toml`.

---

## 7. Staged Development Roadmap & Definition of Done

```mermaid
flowchart LR
    S1["Stage 1: Core & Capture (Done - v0.5.0)"] --> S2["Stage 2: Clipboard & Binary IPC (Done - v1.0.0)"]
    S2 --> S3["Stage 3: CPU Overlay, Lasso & Watchdog (Next)"]
    S3 --> S4["Stage 4: Google Lens & Network Security"]
    S4 --> S5["Stage 5: Result Window, Vision LLM & Local OCR"]
```

- **Stage 1 (`v0.5.0`, Complete)**: Workspace, `#![forbid(unsafe_code)]`, `flock`, `0600` socket + `SO_PEERCRED`, `WlrScreencopyBackend`, pixel normalization, atomic storage, bilingual CLI/i18n.
- **Stage 2 (`v1.0.0`–`v1.0.2`, Complete)**: `wayloop-clipboard` (`wl-clipboard-rs` + generation guard + RAII rollback), binary `SubmitCrop` IPC with pre-allocation bounds, semaphores, and PNG magic check, `tokio::spawn` action isolation with shutdown drain, cached `zbus` 6.x D-Bus notifications, `OverlayManager` lock-safe grace-kill lifecycle, `RENAME_NOREPLACE` atomic storage, `zwlr-screencopy-v1` v3 negotiation, and end-to-end `wayloop capture --mode full --action copy|save`.
- **Stage 3 (Next)**: `wayloop-overlay` (`smithay-client-toolkit` + `tiny-skia`), multi-output `zwlr-layer-shell-v1`, dynamic capsule, freeform lasso, `--no-toolbar`, 90s idle watchdog, optional `landlock`.
- **Stage 4**: `wayloop-providers`, `ActionProvider` trait, downscale/EXIF-strip JPEG/WebP upload to Google Lens over `rustls`, HTTPS/allowlist URL validation, `offline_only` enforcement.
- **Stage 5**: `wayloop-result` (`xdg-toplevel` on `iced`/`egui`), Vision LLM SSE streaming, `oo7` Secret Service keys, `ocrs` local OCR, `ashpd` XDG Desktop Portal fallback.

---

## 8. Extension Playbook

### Adding a CLI Flag
1. Add localized help strings to `Messages`, `EN_MESSAGES`, and `RU_MESSAGES` in [crates/wayloop-core/src/i18n.rs](crates/wayloop-core/src/i18n.rs).
2. Add the argument in [src/main.rs](src/main.rs) and wire its Russian description inside `build_cli_command()`.
3. Add or update help tests (`test_cli_english_help`, `test_cli_russian_help`, `test_cli_russian_capture_subcommand_help`).

### Adding a Configuration Field
1. Add the field with `#[serde(default = "...")]` and update `Default` in [crates/wayloop-core/src/config.rs](crates/wayloop-core/src/config.rs).
2. Add TOML deserialization tests verifying both explicit values and missing-field defaults.

### Adding a Capture Backend
1. Implement `CaptureBackend` (`name(&self) -> &'static str`, `capture_screen(&self) -> CaptureResult<CapturedFrame>`) in [crates/wayloop-capture](crates/wayloop-capture/src/lib.rs).
2. Normalize buffers into `RGBA8` via `normalize_to_rgba8()` and keep `overlay_cursor = false`.

---

## 9. Verification Gate & Git Conventions

Before closing any change, verify all checks pass cleanly:

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --no-default-features
```

- Stage only intended files (`git add <files>`); never run `git add .` or `git add -A`.
- Use English Conventional Commits (`feat(<scope>): ...`, `fix(<scope>): ...`, `docs: ...`, `ci: ...`).
- Never push without explicit user instruction.
