//! Translates key presses into the byte sequences a shell expects.

use alacritty_terminal::term::TermMode;
use winit::event::KeyEvent;
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;

pub fn key_to_bytes(event: &KeyEvent, mods: ModifiersState, mode: TermMode) -> Option<Vec<u8>> {
    let ctrl = mods.control_key();
    let alt = mods.alt_key();
    let shift = mods.shift_key();

    // xterm modifier parameter: 1 + shift(1) + alt(2) + ctrl(4).
    let modifier = 1 + shift as u8 + 2 * alt as u8 + 4 * ctrl as u8;

    if let Key::Named(named) = &event.logical_key {
        // Cursor-style keys: ESC [ X, ESC O X in application mode, ESC [ 1 ; m X with modifiers.
        let cursor_key = |letter: char| {
            if modifier > 1 {
                format!("\x1b[1;{modifier}{letter}")
            } else if mode.contains(TermMode::APP_CURSOR) {
                format!("\x1bO{letter}")
            } else {
                format!("\x1b[{letter}")
            }
            .into_bytes()
        };
        // Numbered keys: ESC [ n ~, ESC [ n ; m ~ with modifiers.
        let tilde_key = |number: u8| {
            if modifier > 1 {
                format!("\x1b[{number};{modifier}~")
            } else {
                format!("\x1b[{number}~")
            }
            .into_bytes()
        };
        let f1_to_f4 = |letter: char| {
            if modifier > 1 {
                format!("\x1b[1;{modifier}{letter}")
            } else {
                format!("\x1bO{letter}")
            }
            .into_bytes()
        };

        let bytes = match named {
            // Shift+Enter and Alt+Enter insert a newline in Claude Code and similar tools.
            NamedKey::Enter if shift || alt => b"\x1b\r".to_vec(),
            NamedKey::Enter => b"\r".to_vec(),
            NamedKey::Backspace if ctrl => b"\x08".to_vec(),
            NamedKey::Backspace if alt => b"\x1b\x7f".to_vec(),
            NamedKey::Backspace => b"\x7f".to_vec(),
            NamedKey::Tab if shift => b"\x1b[Z".to_vec(),
            NamedKey::Tab => b"\t".to_vec(),
            NamedKey::Escape => b"\x1b".to_vec(),
            NamedKey::Space if ctrl => b"\x00".to_vec(),
            NamedKey::ArrowUp => cursor_key('A'),
            NamedKey::ArrowDown => cursor_key('B'),
            NamedKey::ArrowRight => cursor_key('C'),
            NamedKey::ArrowLeft => cursor_key('D'),
            NamedKey::Home => cursor_key('H'),
            NamedKey::End => cursor_key('F'),
            NamedKey::Insert => tilde_key(2),
            NamedKey::Delete => tilde_key(3),
            NamedKey::PageUp => tilde_key(5),
            NamedKey::PageDown => tilde_key(6),
            NamedKey::F1 => f1_to_f4('P'),
            NamedKey::F2 => f1_to_f4('Q'),
            NamedKey::F3 => f1_to_f4('R'),
            NamedKey::F4 => f1_to_f4('S'),
            NamedKey::F5 => tilde_key(15),
            NamedKey::F6 => tilde_key(17),
            NamedKey::F7 => tilde_key(18),
            NamedKey::F8 => tilde_key(19),
            NamedKey::F9 => tilde_key(20),
            NamedKey::F10 => tilde_key(21),
            NamedKey::F11 => tilde_key(23),
            NamedKey::F12 => tilde_key(24),
            _ => return text_bytes(event, alt),
        };
        return Some(bytes);
    }

    // Ctrl+key produces a control character. Ctrl+Alt is left alone because
    // AltGr reports as both and should type its character.
    if ctrl && !alt {
        if let Key::Character(text) = event.key_without_modifiers() {
            if let Some(byte) = text.chars().next().and_then(control_byte) {
                return Some(vec![byte]);
            }
        }
    }

    text_bytes(event, alt && !ctrl)
}

fn text_bytes(event: &KeyEvent, escape_prefix: bool) -> Option<Vec<u8>> {
    let text = event.text.as_ref()?;
    if text.is_empty() {
        return None;
    }
    let mut bytes = Vec::with_capacity(text.len() + 1);
    if escape_prefix {
        bytes.push(0x1b);
    }
    bytes.extend_from_slice(text.as_bytes());
    Some(bytes)
}

fn control_byte(c: char) -> Option<u8> {
    match c.to_ascii_lowercase() {
        c @ 'a'..='z' => Some(c as u8 - b'a' + 1),
        '@' | '2' | ' ' => Some(0x00),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '_' | '-' | '/' | '7' => Some(0x1f),
        '8' => Some(0x7f),
        _ => None,
    }
}

/// Mouse buttons and wheel directions as numbered in xterm mouse reports.
pub const MOUSE_LEFT: u8 = 0;
pub const MOUSE_MIDDLE: u8 = 1;
pub const MOUSE_RIGHT: u8 = 2;
/// "No button", used for plain motion.
pub const MOUSE_NONE: u8 = 3;
pub const MOUSE_WHEEL_UP: u8 = 64;
pub const MOUSE_WHEEL_DOWN: u8 = 65;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MouseAction {
    Press,
    Release,
    Motion,
}

/// Encodes a mouse event for a program that asked for mouse reporting.
/// `col` and `row` are zero-based cells.
pub fn mouse_report(
    mode: TermMode,
    button: u8,
    action: MouseAction,
    col: usize,
    row: usize,
    mods: ModifiersState,
) -> Option<Vec<u8>> {
    let mut code = button;
    if action == MouseAction::Motion {
        code += 32;
    }
    let modifiers =
        4 * mods.shift_key() as u8 + 8 * mods.alt_key() as u8 + 16 * mods.control_key() as u8;

    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if action == MouseAction::Release { 'm' } else { 'M' };
        return Some(format!("\x1b[<{};{};{}{end}", code + modifiers, col + 1, row + 1).into_bytes());
    }

    // The original encoding: one byte per value, so it cannot reach past
    // column or row 223, and a release does not say which button.
    if action == MouseAction::Release {
        code = MOUSE_NONE;
    }
    if col >= 223 || row >= 223 {
        return None;
    }
    Some(vec![0x1b, b'[', b'M', 32 + code + modifiers, 32 + 1 + col as u8, 32 + 1 + row as u8])
}

/// Prepares clipboard text for the shell. Programs that support bracketed
/// paste get it wrapped in markers; others get newlines as Enter presses.
pub fn paste_bytes(text: &str, mode: TermMode) -> Vec<u8> {
    if mode.contains(TermMode::BRACKETED_PASTE) {
        // Escape and Ctrl+C are dropped so pasted text cannot end the paste early.
        let clean: String = text.chars().filter(|c| !matches!(c, '\x1b' | '\x03')).collect();
        format!("\x1b[200~{clean}\x1b[201~").into_bytes()
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sgr_mouse_reports_are_one_based_and_mark_release() {
        let mode = TermMode::SGR_MOUSE | TermMode::MOUSE_REPORT_CLICK;
        let none = ModifiersState::empty();
        let press = mouse_report(mode, MOUSE_LEFT, MouseAction::Press, 4, 9, none).unwrap();
        assert_eq!(press, b"\x1b[<0;5;10M");
        let release = mouse_report(mode, MOUSE_RIGHT, MouseAction::Release, 0, 0, none).unwrap();
        assert_eq!(release, b"\x1b[<2;1;1m");
        let drag = mouse_report(mode, MOUSE_LEFT, MouseAction::Motion, 1, 1, ModifiersState::CONTROL)
            .unwrap();
        assert_eq!(drag, b"\x1b[<48;2;2M");
        let wheel = mouse_report(mode, MOUSE_WHEEL_DOWN, MouseAction::Press, 0, 0, none).unwrap();
        assert_eq!(wheel, b"\x1b[<65;1;1M");
    }

    #[test]
    fn legacy_mouse_reports_use_single_bytes() {
        let mode = TermMode::MOUSE_REPORT_CLICK;
        let none = ModifiersState::empty();
        let press = mouse_report(mode, MOUSE_LEFT, MouseAction::Press, 0, 0, none).unwrap();
        assert_eq!(press, [0x1b, b'[', b'M', 32, 33, 33]);
        // A release does not name the button.
        let release = mouse_report(mode, MOUSE_LEFT, MouseAction::Release, 2, 3, none).unwrap();
        assert_eq!(release, [0x1b, b'[', b'M', 35, 35, 36]);
        // Cells past 223 cannot be encoded.
        assert!(mouse_report(mode, MOUSE_LEFT, MouseAction::Press, 300, 0, none).is_none());
    }

    #[test]
    fn paste_is_bracketed_only_when_asked_for() {
        let plain = paste_bytes("a\r\nb\nc", TermMode::NONE);
        assert_eq!(plain, b"a\rb\rc");
        let bracketed = paste_bytes("x\x1b[201~y\n", TermMode::BRACKETED_PASTE);
        assert_eq!(bracketed, b"\x1b[200~x[201~y\n\x1b[201~");
    }

    #[test]
    fn control_bytes() {
        assert_eq!(control_byte('c'), Some(0x03));
        assert_eq!(control_byte('Z'), Some(0x1a));
        assert_eq!(control_byte('['), Some(0x1b));
        assert_eq!(control_byte('!'), None);
    }
}
