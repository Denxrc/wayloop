---
name: Bug report
about: Report a bug or unexpected behavior in Wayloop
title: "[Bug]: "
labels: ["bug"]
---

## Describe the Bug
A clear and concise description of what went wrong.

## Steps to Reproduce
1. Start the daemon (`RUST_LOG=debug wayloop daemon`)
2. Run command (`wayloop capture ...`)
3. Observe the error or unexpected behavior

## Expected Behavior
What you expected to happen.

## Environment
- **Wayloop version (`wayloop -V`)**:
- **Wayland compositor** (e.g., Niri, Hyprland, Sway, River):
- **Linux distribution**:
- **Installed via**: (source build / release binary / package)

## Logs & Configuration
Please attach output from `RUST_LOG=debug wayloop daemon` and `wayloop status`, plus any relevant sections of `~/.config/wayloop/config.toml`:

```text
Paste logs here
```
