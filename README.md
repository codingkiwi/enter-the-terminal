# HACKTERM

A GPU-rendered terminal for Windows with an early-2000s hacker look, written in Rust. It is a regular terminal first: the effects sit on top of a full emulation core (the one Alacritty uses), so shells, editors and tools like Claude Code behave as they do elsewhere.

## Install

You need [Rust](https://rustup.rs). From this folder:

```powershell
.\install.ps1
```

This builds the program, copies it to `%LOCALAPPDATA%\Programs\HackTerm` and adds a Start Menu shortcut. `.\install.ps1 -Uninstall` removes both. To run it without installing, use `cargo run --release`.

## Shortcuts

| Action | Keys |
|---|---|
| Copy / paste | Ctrl+Shift+C / Ctrl+Shift+V (Ctrl+C copies when text is selected; Ctrl+V and right-click paste) |
| Show all shortcuts | Ctrl+Shift+/, or click **? KEYS** in the title bar |
| Search scrollback | Ctrl+Shift+F, then Enter (older), Shift+Enter (newer), Esc |
| Open a link | Ctrl+click |
| Scroll back | Mouse wheel, Shift+PageUp / Shift+PageDown |
| New tab | Ctrl+Shift+T |
| Close pane | Ctrl+Shift+W |
| Next / previous tab | Ctrl+Tab / Ctrl+Shift+Tab |
| Jump to tab 1–9 | Ctrl+Alt+1…9 |
| Move the tab left / right | Ctrl+Shift+PageUp / Ctrl+Shift+PageDown, or drag it |
| Rename the tab | Ctrl+Shift+R, or double-click it |
| Split right / down / automatically | Alt+Shift+Plus / Alt+Shift+Minus / Alt+Shift+D |
| Move between panes | Alt+Arrow |
| Resize the current pane | Alt+Shift+Arrow, or drag the divider |
| Cycle effects (off, clean, CRT) | Ctrl+Shift+E, or click **FX** in the title bar |
| Cycle phosphor (green, amber, ice, full colour) | Ctrl+Shift+P, or click **PHOSPHOR** |

Hold Shift to select text with the mouse in programs that capture it. New tabs and panes start in the folder the current pane is in.

## Settings

Settings live in `%APPDATA%\hackterm\config.toml`, created on first run with every option explained. Saving the file applies font, look and sound changes straight away; shell settings apply to new tabs and panes.

It covers the font, the effects level and the strength of each effect, the phosphor colour, the start-up readout, the shell to run, scrollback length, and the bell and key-click sounds.

## Command line

```
hackterm [--config <file>] [-e <program> [args...]]
```

`-e` runs a program instead of the shell in the first pane.
