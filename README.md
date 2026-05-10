# Apar-tui

A fast, keyboard-driven terminal user interface (TUI) for managing **AppArmor** security profiles on Linux, written in Rust.

Inspired by [Selabt](https://github.com/godis/Selabt) — a similar TUI tool for SELinux.

---

## Features

- **Browse** all AppArmor profiles with color-coded enforcement modes
- **Change modes** — Enforce / Complain / Audit / Disable — with a single keypress
- **Split-panel view** — profile list on the left, details on the right
- **Live search** — filter profiles by name as you type (`/`)
- **Mode filter** — cycle through Enforce / Complain / Audit / Disable / Kill (`f`)
- **Edit profiles** — open config directly in vim (`v`), AppArmor reloads automatically
- **Reload service** — reload the AppArmor systemd service (`R`)
- **Status messages** — color-coded, auto-dismiss after 5 seconds
- **Help overlay** — press `?` for full keybinding reference
- **Vim-style navigation** — `j` / `k` in addition to arrow keys

---

## Screenshot

```
┌ AppArmor Profile Manager  v0.2.0 ───────────────────────────────────────────────────────┐
│  42 profiles  │  Filter: All  (42 shown)                                                 │
├──────────────────────────────────────────────┬──────────────────────────────────────────┤
│ Profiles (42/42)                             │ Details                                  │
│ ▶  /usr/bin/evince              [ENFORCE]    │                                          │
│    /usr/bin/evince-thumbnailer  [ENFORCE]    │  Mode   ENFORCE                          │
│    /usr/bin/firefox             [ENFORCE]    │                                          │
│    /usr/bin/man                 [COMPLAIN]   │  Profile                                 │
│    /usr/lib/snapd/snap-confine  [ENFORCE]    │  /usr/bin/evince                         │
│    /usr/sbin/cups-browsed       [AUDIT]      │                                          │
│    /usr/sbin/ntpd               [DISABLE]    │  Config                                  │
│    ...                                       │  /etc/apparmor.d/usr.bin.evince          │
│                                              │                                          │
│                                              │  ─────────────────────                  │
│                                              │                                          │
│                                              │  Set mode:                               │
│                                              │  [e] Enforce   [c] Complain              │
│                                              │  [a] Audit     [d] Disable               │
│                                              │                                          │
│                                              │  [v] Edit in vim                         │
├──────────────────────────────────────────────┴──────────────────────────────────────────┤
│  [↑↓/jk] Navigate  [e] Enforce  [c] Complain  [a] Audit  [d] Disable                   │
│  [v] Edit  [r] Refresh  [R] Reload  [f] Filter  [/] Search  [?] Help  [q] Quit          │
├─────────────────────────────────────────────────────────────────────────────────────────┤
│  ● Loaded 42 profiles                                                                   │
└─────────────────────────────────────────────────────────────────────────────────────────┘
```

---

## Color Coding

| Color  | Mode     | Meaning                                         |
|--------|----------|-------------------------------------------------|
| Green  | ENFORCE  | Profile is actively enforcing rules             |
| Yellow | COMPLAIN | Violations are logged but not blocked           |
| Cyan   | AUDIT    | All operations are logged                       |
| Gray   | DISABLE  | Profile is loaded but not enforced              |
| Red    | KILL     | Processes violating the profile are killed      |

---

## Requirements

- Linux with **AppArmor** enabled
- [`apparmor-utils`](https://packages.debian.org/apparmor-utils) package (`aa-status`, `aa-enforce`, `aa-complain`, `aa-audit`, `aa-disable`)
- `sudo` access for mode changes and service reload
- Rust toolchain ≥ 1.85 (for building from source)

Check AppArmor status:
```bash
sudo aa-status
```

---

## Installation

### From source

```bash
git clone https://github.com/godis/Apar-tui.git
cd Apar-tui
cargo build --release
sudo install -m755 target/release/apparmor-tui /usr/local/bin/apar-tui
```

### Verify AppArmor is active

```bash
systemctl is-active apparmor
```

---

## Usage

```bash
sudo apar-tui
```

> Most AppArmor operations require root. Always run with `sudo`.

---

## Key Bindings

### Navigation

| Key       | Action                        |
|-----------|-------------------------------|
| `↑` / `k` | Move up in list               |
| `↓` / `j` | Move down in list             |

### Mode Changes

| Key | Action                        |
|-----|-------------------------------|
| `e` | Set profile to **Enforce**    |
| `c` | Set profile to **Complain**   |
| `a` | Set profile to **Audit**      |
| `d` | **Disable** profile           |

### Actions

| Key  | Action                                          |
|------|-------------------------------------------------|
| `v`  | Open profile config in **vim** (then reloads)  |
| `r`  | Refresh profile list from `aa-status`           |
| `R`  | Reload AppArmor service (`systemctl reload`)    |

### Filtering & Search

| Key   | Action                                                    |
|-------|-----------------------------------------------------------|
| `f`   | Cycle filter: All → Enforce → Complain → Audit → Disable → Kill |
| `/`   | Enter search mode — type to filter profiles live          |
| `Esc` | Clear search and reset filter                             |

### Other

| Key | Action           |
|-----|------------------|
| `?` | Toggle help panel |
| `q` | Quit             |

---

## Project Structure

```
src/
└── main.rs    — all application code (~380 lines)
```

Single-file architecture — easy to audit and modify.

---

## Related Projects

- **[Selabt](https://github.com/godis/Selabt)** — SELinux equivalent of this tool, built with the same philosophy

---

## License

This project is licensed under the **GNU General Public License v3.0**.  
See [LICENSE](LICENSE) for the full text.

```
Copyright (C) 2024  godis

This program is free software: you can redistribute it and/or modify
it under the terms of the GNU General Public License as published by
the Free Software Foundation, either version 3 of the License, or
(at your option) any later version.
```
