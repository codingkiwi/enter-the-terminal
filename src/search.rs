//! Finding text in a pane's screen and scrollback.

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Boundary, Direction, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::search::{Match, RegexSearch};

/// An open search: what is being looked for and the match now shown.
pub struct Search {
    /// The pane being searched.
    pub pane: u64,
    pub query: String,
    pub current: Option<Match>,
}

impl Search {
    pub fn new(pane: u64) -> Self {
        Self { pane, query: String::new(), current: None }
    }

    /// Looks again after the query changed. The match already shown stays if
    /// it still fits; otherwise the nearest one above it is taken, starting
    /// from the bottom of the screen.
    pub fn refresh<T: EventListener>(&mut self, term: &mut Term<T>) {
        let Some(start) = self.current.as_ref().map(|found| *found.start()) else {
            let bottom = Point::new(term.bottommost_line(), term.last_column());
            return self.run(term, bottom, Direction::Left);
        };
        self.run(term, start, Direction::Right);
        if self.current.as_ref().is_none_or(|found| *found.start() != start) {
            self.run(term, start, Direction::Left);
        }
    }

    /// Moves to the next match: `Left` is further back in history, `Right`
    /// is towards the newest output. Wraps around at either end.
    pub fn step<T: EventListener>(&mut self, term: &mut Term<T>, direction: Direction) {
        let Some(found) = &self.current else { return self.refresh(term) };
        let origin = match direction {
            Direction::Left => found.start().sub(term, Boundary::None, 1),
            Direction::Right => found.end().add(term, Boundary::None, 1),
        };
        self.run(term, origin, direction);
    }

    fn run<T: EventListener>(&mut self, term: &mut Term<T>, origin: Point, direction: Direction) {
        self.current = None;
        term.selection = None;
        if self.query.is_empty() {
            return;
        }
        let Ok(mut regex) = RegexSearch::new(&escape(&self.query)) else { return };
        // The whole match has to lie on the far side of the origin.
        let side = match direction {
            Direction::Left => Side::Right,
            Direction::Right => Side::Left,
        };
        let Some(found) = term.search_next(&mut regex, origin, direction, side, None) else {
            return;
        };

        // The match is shown as the selection, so it can be copied as usual.
        let mut selection = Selection::new(SelectionType::Simple, *found.start(), Side::Left);
        selection.update(*found.end(), Side::Right);
        term.selection = Some(selection);
        term.scroll_to_point(*found.start());
        self.current = Some(found);
    }
}

/// The query as a pattern that matches it literally. Lower-case queries
/// ignore case; one with a capital letter must match exactly.
fn escape(query: &str) -> String {
    let mut pattern = String::with_capacity(query.len() * 2);
    for c in query.chars() {
        if r"\.+*?()|[]{}^$#&-~".contains(c) {
            pattern.push('\\');
        }
        pattern.push(c);
    }
    pattern
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::index::{Column, Line};
    use alacritty_terminal::term::Config;
    use alacritty_terminal::vte::ansi::Processor;

    use super::*;
    use crate::pty::GridSize;

    fn term(text: &str) -> Term<VoidListener> {
        let size = GridSize { cols: 20, rows: 4, cell_w: 8, cell_h: 16 };
        let mut term = Term::new(Config::default(), &size, VoidListener);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, text.as_bytes());
        term
    }

    fn start(search: &Search) -> (i32, usize) {
        let point = search.current.as_ref().expect("a match").start();
        (point.line.0, point.column.0)
    }

    #[test]
    fn finds_the_newest_match_first_then_walks_back_and_wraps() {
        let mut term = term("alpha Beta\r\nbeta gamma\r\nlast beta");
        let mut search = Search::new(1);
        search.query = "beta".into();
        search.refresh(&mut term);
        assert_eq!(start(&search), (2, 5));
        search.step(&mut term, Direction::Left);
        assert_eq!(start(&search), (1, 0));
        search.step(&mut term, Direction::Left);
        assert_eq!(start(&search), (0, 6));
        search.step(&mut term, Direction::Left);
        assert_eq!(start(&search), (2, 5));
        search.step(&mut term, Direction::Right);
        assert_eq!(start(&search), (0, 6));
        // The match is selected so it can be copied.
        assert_eq!(term.selection_to_string().as_deref(), Some("Beta"));
    }

    #[test]
    fn typing_more_keeps_the_match_in_place() {
        let mut term = term("cargo build\r\ncargo test");
        let mut search = Search::new(1);
        search.query = "cargo".into();
        search.refresh(&mut term);
        search.step(&mut term, Direction::Left);
        assert_eq!(start(&search), (0, 0));
        search.query.push_str(" b");
        search.refresh(&mut term);
        assert_eq!(start(&search), (0, 0));
        assert_eq!(search.current.as_ref().unwrap().end(), &Point::new(Line(0), Column(6)));
    }

    #[test]
    fn capitals_make_the_search_exact_and_symbols_are_literal() {
        let mut term = term("a.b axb A.B");
        let mut search = Search::new(1);
        search.query = "a.b".into();
        search.refresh(&mut term);
        assert_eq!(start(&search), (0, 8));
        search.step(&mut term, Direction::Left);
        assert_eq!(start(&search), (0, 0));

        search.query = "A.B".into();
        search.current = None;
        search.refresh(&mut term);
        assert_eq!(start(&search), (0, 8));
        search.step(&mut term, Direction::Left);
        assert_eq!(start(&search), (0, 8));
    }

    #[test]
    fn no_match_clears_the_selection() {
        let mut term = term("hello");
        let mut search = Search::new(1);
        search.query = "hello".into();
        search.refresh(&mut term);
        assert!(search.current.is_some());
        search.query = "hellox".into();
        search.refresh(&mut term);
        assert!(search.current.is_none());
        assert!(term.selection.is_none());
    }
}
