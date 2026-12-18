//! The keyboard shortcuts shown on the help screen.

/// Sections of `(keys, what they do)`.
pub const SECTIONS: &[(&str, &[(&str, &str)])] = &[
    (
        "GENERAL",
        &[
            ("Ctrl+Shift+C", "Copy (or Ctrl+C when selected)"),
            ("Ctrl+Shift+V", "Paste (or Ctrl+V, right-click)"),
            ("Ctrl+Shift+F", "Search scrollback"),
            ("Ctrl+click", "Open a web link"),
            ("Shift+PageUp/Down", "Scroll back and forward"),
            ("Shift+drag", "Select in mouse programs"),
            ("Ctrl+Shift+/", "Show or hide this list"),
        ],
    ),
    (
        "LOOK",
        &[
            ("Ctrl+Shift+E", "Cycle effects: off, clean, CRT"),
            ("Ctrl+Shift+P", "Cycle phosphor colour"),
            ("Click FX / PHOSPHOR", "The same, from the title bar"),
        ],
    ),
    (
        "TABS",
        &[
            ("Ctrl+Shift+T", "New tab"),
            ("Ctrl+Tab", "Next tab"),
            ("Ctrl+Shift+Tab", "Previous tab"),
            ("Ctrl+Alt+1..9", "Jump to a tab"),
            ("Ctrl+Shift+PageUp/Down", "Move the tab left or right"),
            ("Ctrl+Shift+R", "Rename tab (or double-click)"),
            ("Drag a tab", "Reorder tabs"),
        ],
    ),
    (
        "PANES",
        &[
            ("Alt+Shift+Plus", "Split right"),
            ("Alt+Shift+Minus", "Split down"),
            ("Alt+Shift+D", "Split the roomier way"),
            ("Alt+Arrow", "Move to the pane that way"),
            ("Alt+Shift+Arrow", "Resize the current pane"),
            ("Drag a divider", "Resize with the mouse"),
            ("Ctrl+Shift+W", "Close the pane"),
        ],
    ),
];

/// Width of the keys column, in characters.
pub const KEY_WIDTH: usize = 24;
/// Longest description, in characters.
pub const ACTION_WIDTH: usize = 30;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_descriptions_fit_their_columns() {
        for (_, rows) in SECTIONS {
            for (keys, _) in *rows {
                assert!(keys.chars().count() < KEY_WIDTH, "{keys}");
            }
            for (_, action) in *rows {
                assert!(action.chars().count() <= ACTION_WIDTH, "{action}");
            }
        }
    }
}
