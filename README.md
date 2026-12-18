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
| Search scrollback | Ctrl+Shift+F, then Enter (older), Shift+Enter (newer), Esc |
| Open a link | Ctrl+click |
| Scroll back | Mouse wheel, Shift+PageUp / Shift+PageDown |
| New tab | Ctrl+Shift+T |
| Close pane | Ctrl+Shift+W |
| Next / previous tab | Ctrl+Tab / Ctrl+Shift+Tab |
| Jump to tab 1–9 | Ctrl+Alt+1…9 |
| Split right / down / automatically | Alt+Shift+Plus / Alt+Shift+Minus / Alt+Shift+D |
| Move between panes | Alt+Arrow |
| Resize the current pane | Alt+Shift+Arrow |
| Cycle effects (off, clean, CRT) | Ctrl+Shift+E |
| Cycle phosphor (green, amber, ice, full colour) | Ctrl+Shift+P |

Hold Shift to select text with the mouse in programs that capture it.

## Settings

Settings live in `%APPDATA%\hackterm\config.toml`, created on first run with every option explained. Saving the file applies font, look and sound changes straight away; shell settings apply to new tabs and panes.

It covers the font, the effects level and the strength of each effect, the phosphor colour, the start-up readout, the shell to run, scrollback length, and the bell and key-click sounds.

## Command line

```
hackterm [--config <file>] [-e <program> [args...]]
```

`-e` runs a program instead of the shell in the first pane.
