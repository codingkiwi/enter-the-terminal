//! Web links in terminal output: finding the one under the mouse and opening it.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::cell::Flags;

/// Only web addresses are opened; other schemes could run programs.
const SCHEMES: [&str; 2] = ["https://", "http://"];

/// The web address at a grid position, if there is one: either a link the
/// program marked itself, or an address written out in the text (which may
/// continue over wrapped lines).
pub fn link_at<T>(term: &Term<T>, point: Point) -> Option<String> {
    let grid = term.grid();
    if let Some(link) = grid[point.line][point.column].hyperlink() {
        let uri = link.uri();
        return SCHEMES.iter().any(|scheme| starts_with(uri, scheme)).then(|| uri.to_string());
    }

    // Gather the whole wrapped line around the point.
    let last = term.last_column();
    let wraps = |line: Line| grid[line][last].flags.contains(Flags::WRAPLINE);
    let mut first = point.line;
    while first > term.topmost_line() && wraps(first - 1) {
        first -= 1;
    }
    let mut text = Vec::new();
    let mut index = None;
    let mut line = first;
    loop {
        for col in 0..term.columns() {
            let cell = &grid[line][Column(col)];
            if line == point.line && col == point.column.0 {
                // A click on the second half of a wide character counts as on it.
                index = Some(text.len().saturating_sub(cell.flags.contains(Flags::WIDE_CHAR_SPACER) as usize));
            }
            if !cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                text.push(if cell.c == '\0' { ' ' } else { cell.c });
            }
        }
        if !wraps(line) || line >= term.bottommost_line() {
            break;
        }
        line += 1;
    }
    find_url(&text, index?)
}

fn starts_with(text: &str, prefix: &str) -> bool {
    text.get(..prefix.len()).is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

/// The web address in `text` that covers position `index`.
pub fn find_url(text: &[char], index: usize) -> Option<String> {
    let is_scheme_at = |at: usize| {
        SCHEMES.iter().any(|scheme| {
            text.len() >= at + scheme.len()
                && scheme.chars().zip(&text[at..]).all(|(a, b)| a.eq_ignore_ascii_case(b))
        })
    };
    let mut at = 0;
    while at < text.len() {
        if !is_scheme_at(at) {
            at += 1;
            continue;
        }
        let mut end = at;
        while end < text.len() && !text[end].is_whitespace() && !text[end].is_control()
            && !"<>\"'`|^{}\\".contains(text[end])
        {
            end += 1;
        }
        // Punctuation after an address belongs to the sentence, not the
        // address. A closing bracket stays when it pairs with one inside.
        while end > at {
            let c = text[end - 1];
            let count = |wanted: char| text[at..end].iter().filter(|c| **c == wanted).count();
            let trailing = match c {
                '.' | ',' | ';' | ':' | '!' | '?' => true,
                ')' => count(')') > count('('),
                ']' => count(']') > count('['),
                _ => false,
            };
            if !trailing {
                break;
            }
            end -= 1;
        }
        if (at..end).contains(&index) {
            return Some(text[at..end].iter().collect());
        }
        at = end.max(at + 1);
    }
    None
}

/// Opens a web address in the default browser.
pub fn open(url: &str) {
    if !SCHEMES.iter().any(|scheme| starts_with(url, scheme)) {
        return;
    }
    // The address is passed as a single argument, never through a shell.
    let result = if cfg!(windows) {
        std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", url]).spawn()
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg(url).spawn()
    } else {
        std::process::Command::new("xdg-open").arg(url).spawn()
    };
    if let Err(err) = result {
        log::warn!("could not open {url}: {err}");
    }
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::vte::ansi::Processor;

    use super::*;
    use crate::pty::GridSize;

    fn at(text: &str, needle: &str) -> Option<String> {
        let chars: Vec<char> = text.chars().collect();
        let index = text.find(needle).map(|byte| text[..byte].chars().count())?;
        find_url(&chars, index)
    }

    #[test]
    fn finds_the_address_under_the_position() {
        let text = "see https://example.com/a?b=1#c and http://two.test.";
        assert_eq!(at(text, "example").as_deref(), Some("https://example.com/a?b=1#c"));
        assert_eq!(at(text, "https").as_deref(), Some("https://example.com/a?b=1#c"));
        assert_eq!(at(text, "two").as_deref(), Some("http://two.test"));
        assert_eq!(at(text, "see"), None);
        assert_eq!(at(text, " and"), None);
    }

    #[test]
    fn leaves_out_surrounding_punctuation() {
        assert_eq!(at("(https://a.test/x).", "a.test").as_deref(), Some("https://a.test/x"));
        assert_eq!(
            at("https://en.wikipedia.org/wiki/Rust_(language),", "wiki").as_deref(),
            Some("https://en.wikipedia.org/wiki/Rust_(language)")
        );
        assert_eq!(at("\"https://a.test\"", "a.test").as_deref(), Some("https://a.test"));
        assert_eq!(at("<https://a.test>", "a.test").as_deref(), Some("https://a.test"));
    }

    #[test]
    fn ignores_other_schemes() {
        assert_eq!(at("file:///c:/windows/x.exe", "windows"), None);
        assert_eq!(at("ftp://a.test", "a.test"), None);
    }

    fn term(text: &str) -> Term<VoidListener> {
        let size = GridSize { cols: 20, rows: 4, cell_w: 8, cell_h: 16 };
        let mut term = Term::new(Config::default(), &size, VoidListener);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, text.as_bytes());
        term
    }

    #[test]
    fn follows_an_address_across_a_wrapped_line() {
        let term = term("go https://example.com/long/path ok");
        let url = Some("https://example.com/long/path".to_string());
        assert_eq!(link_at(&term, Point::new(Line(0), Column(5))), url);
        assert_eq!(link_at(&term, Point::new(Line(1), Column(3))), url);
        assert_eq!(link_at(&term, Point::new(Line(0), Column(0))), None);
        assert_eq!(link_at(&term, Point::new(Line(1), Column(15))), None);
    }

    #[test]
    fn uses_a_link_the_program_marked() {
        let term = term("\x1b]8;;https://docs.test/page\x1b\\click here\x1b]8;;\x1b\\ plain");
        let url = Some("https://docs.test/page".to_string());
        assert_eq!(link_at(&term, Point::new(Line(0), Column(2))), url);
        assert_eq!(link_at(&term, Point::new(Line(0), Column(13))), None);
    }
}
