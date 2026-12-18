// Release builds are a GUI app: no console window opens alongside the terminal.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod glyphs;
mod help;
mod hud;
mod icon;
mod input;
mod layout;
mod links;
mod look;
mod palette;
mod post;
mod pty;
mod render;
mod search;
mod sound;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use alacritty_terminal::event::Event as TermEvent;
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Direction as Towards, Point};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::{TermMode, viewport_to_point};
use alacritty_terminal::vte::ansi::Rgb as AnsiRgb;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use winit::window::{CursorIcon, Icon, Theme, Window, WindowId};

use config::{Config, ConfigFile};
use input::MouseAction;
use layout::{Axis, Direction, Divider, Node, Rect};
use pty::{GridSize, Proxy, Session, UserEvent};
use render::{Hit, HudHit, PaneView, Prompt, Renderer, Scene};
use search::Search;
use sound::Sound;

const TITLE: &str = "HACKTERM";
/// How often the status strip (clock, CPU, memory, network) updates.
const STATS_INTERVAL: Duration = Duration::from_secs(1);
/// Time between frames while something on screen is animating.
const FRAME_INTERVAL: Duration = Duration::from_millis(33);
/// Clicks on the same cell within this time count as a double or triple click.
const MULTI_CLICK: Duration = Duration::from_millis(400);
/// How far one press of a resize shortcut moves a divider, as a share of its split.
const RESIZE_STEP: f32 = 0.05;

/// Things the tab and pane shortcuts do.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    NewTab,
    ClosePane,
    NextTab,
    PrevTab,
    GoToTab(usize),
    /// Split the current pane; `None` picks the roomier direction.
    Split(Option<Axis>),
    Focus(Direction),
    Resize(Direction),
    /// Open or close the search bar.
    ToggleSearch,
    /// Move the current tab one place right (`true`) or left.
    MoveTab(bool),
    RenameTab,
    /// Show or hide the keyboard shortcuts.
    ToggleHelp,
    CycleFx,
    CyclePhosphor,
}

impl Action {
    fn parse(name: &str) -> Option<Self> {
        let direction = |name: &str| match name {
            "left" => Some(Direction::Left),
            "right" => Some(Direction::Right),
            "up" => Some(Direction::Up),
            "down" => Some(Direction::Down),
            _ => None,
        };
        Some(match name {
            "new_tab" => Self::NewTab,
            "close_pane" => Self::ClosePane,
            "next_tab" => Self::NextTab,
            "prev_tab" => Self::PrevTab,
            "split_right" => Self::Split(Some(Axis::Horizontal)),
            "split_down" => Self::Split(Some(Axis::Vertical)),
            "split_auto" => Self::Split(None),
            "search" => Self::ToggleSearch,
            "move_tab_left" => Self::MoveTab(false),
            "move_tab_right" => Self::MoveTab(true),
            "rename_tab" => Self::RenameTab,
            "help" => Self::ToggleHelp,
            "cycle_fx" => Self::CycleFx,
            "cycle_phosphor" => Self::CyclePhosphor,
            _ => {
                if let Some(rest) = name.strip_prefix("focus_") {
                    Self::Focus(direction(rest)?)
                } else if let Some(rest) = name.strip_prefix("resize_") {
                    Self::Resize(direction(rest)?)
                } else {
                    return None;
                }
            }
        })
    }
}

/// One shell and the title it has set.
struct Pane {
    session: Session,
    title: String,
}

struct Tab {
    root: Node,
    /// The pane that has the keyboard when this tab is showing.
    active: u64,
    /// A name given by hand; otherwise the tab is named after its program.
    name: Option<String>,
}

/// Something being dragged with the left mouse button.
#[derive(Clone)]
enum Drag {
    /// The divider of the split at `path`, which shares out `area`.
    Divider { path: Vec<bool>, axis: Axis, area: Rect },
    /// The tab now at this position.
    Tab(usize),
}

struct State {
    proxy: EventLoopProxy<UserEvent>,
    panes: HashMap<u64, Pane>,
    tabs: Vec<Tab>,
    /// Index of the tab on screen.
    tab: usize,
    next_pane: u64,
    /// Where the current tab's panes and the gaps between them are.
    rects: Vec<(u64, Rect)>,
    dividers: Vec<Divider>,
    /// The last pane closed; the app should exit.
    quit: bool,

    renderer: Renderer,
    mods: ModifiersState,
    /// Leftover fraction of a line from pixel-precise scrolling.
    scroll_remainder: f64,
    next_stats: Instant,
    next_frame: Instant,

    mouse: PhysicalPosition<f64>,
    /// The pane in which a left-button drag is extending the selection.
    selecting: Option<u64>,
    /// Pane and button held while a program is receiving mouse reports.
    reported: Option<(u64, u8)>,
    /// Cell last reported to the program, so motion is sent once per cell.
    reported_cell: Option<(usize, usize)>,
    /// Time, cell and count of the latest left click.
    last_click: Option<(Instant, (usize, usize), u8)>,
    /// The mouse pointer shape now showing.
    pointer_icon: CursorIcon,

    /// The search bar, while it is open.
    search: Option<Search>,
    /// The new name being typed for the current tab.
    rename: Option<String>,
    /// The shortcuts screen is showing.
    help: bool,
    drag: Option<Drag>,
    /// Where the mouse was at the last step of a tab drag.
    drag_x: f32,
    /// Time and tab of the latest click on a tab label.
    last_tab_click: Option<(Instant, usize)>,
    sound: Sound,

    window: Arc<Window>,
}

impl State {
    /// The terminal picture changed: redraw it on the next frame.
    fn redraw(&mut self) {
        self.renderer.invalidate();
        self.window.request_redraw();
    }

    fn render(&mut self) {
        let active = self.active_id();
        let scene = Scene {
            panes: self
                .rects
                .iter()
                .filter_map(|(id, rect)| {
                    self.panes.get(id).map(|pane| PaneView {
                        id: *id,
                        rect: *rect,
                        term: &pane.session.term,
                        active: *id == active,
                    })
                })
                .collect(),
            dividers: &self.dividers,
            tabs: self
                .tabs
                .iter()
                .enumerate()
                .map(|(index, tab)| (self.tab_title(tab), index == self.tab))
                .collect(),
            prompt: match (&self.rename, &self.search) {
                (Some(name), _) => Some(Prompt {
                    label: "RENAME TAB ",
                    text: name.clone(),
                    warning: None,
                    hint: "ENTER save  ESC cancel  (empty: name it after its program)",
                }),
                (None, Some(search)) => Some(Prompt {
                    label: "SEARCH ",
                    text: search.query.clone(),
                    warning: (!search.query.is_empty() && search.current.is_none())
                        .then_some("NO MATCH"),
                    hint: "ENTER older  SHIFT+ENTER newer  ESC close",
                }),
                (None, None) => None,
            },
            help: self.help,
        };
        self.renderer.render(&scene);
    }

    // ---- Panes and tabs ----

    /// The pane that has the keyboard.
    fn active_id(&self) -> u64 {
        self.tabs.get(self.tab).map_or(0, |tab| tab.active)
    }

    fn pane_title(&self, id: u64) -> String {
        match self.panes.get(&id) {
            Some(pane) if !pane.title.is_empty() => pane.title.clone(),
            Some(pane) => pane.session.program().to_string(),
            None => String::new(),
        }
    }

    fn tab_title(&self, tab: &Tab) -> String {
        tab.name.clone().unwrap_or_else(|| tab_label(&self.pane_title(tab.active)))
    }

    /// The folder the current pane's shell is in, for new panes to start in.
    fn current_folder(&self) -> Option<PathBuf> {
        self.panes.get(&self.active_id()).and_then(|pane| pane.session.folder())
    }

    fn rect_of(&self, id: u64) -> Rect {
        self.rects
            .iter()
            .find(|(pane, _)| *pane == id)
            .map_or_else(|| self.renderer.content_area(), |(_, rect)| *rect)
    }

    fn mode(&self, id: u64) -> TermMode {
        self.panes.get(&id).map_or(TermMode::NONE, |pane| *pane.session.term.lock().mode())
    }

    /// Starts a shell (or `command`) in a new pane that is not yet in any tab.
    fn spawn_pane(
        &mut self,
        settings: &Config,
        command: &[String],
        size: GridSize,
        folder: Option<PathBuf>,
    ) -> anyhow::Result<u64> {
        let id = self.next_pane;
        let proxy = Proxy { proxy: self.proxy.clone(), pane: id };
        let session = Session::spawn(size, proxy, command, settings, folder)?;
        self.next_pane += 1;
        self.panes.insert(id, Pane { session, title: String::new() });
        Ok(id)
    }

    fn new_tab(&mut self, settings: &Config, command: &[String]) -> anyhow::Result<()> {
        let folder = self.current_folder();
        let id = self.spawn_pane(settings, command, self.renderer.grid_size(), folder)?;
        self.tabs.push(Tab { root: Node::Pane(id), active: id, name: None });
        self.select_tab(self.tabs.len() - 1);
        Ok(())
    }

    fn select_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        let before = self.active_id();
        self.tab = index;
        self.selecting = None;
        self.rename = None;
        self.relayout();
        self.report_focus_change(before);
    }

    fn focus_pane(&mut self, id: u64) {
        let before = self.active_id();
        let Some(tab) = self.tabs.get_mut(self.tab) else { return };
        if !tab.root.contains(id) {
            return;
        }
        tab.active = id;
        self.sync_title();
        self.report_focus_change(before);
        self.redraw();
    }

    /// Tells programs that asked for it that the keyboard moved to another pane.
    fn report_focus_change(&mut self, before: u64) {
        let now = self.active_id();
        if before == now {
            return;
        }
        self.search = None;
        for (id, sequence) in [(before, &b"\x1b[O"[..]), (now, &b"\x1b[I"[..])] {
            if self.mode(id).contains(TermMode::FOCUS_IN_OUT) {
                self.panes[&id].session.write(sequence);
            }
        }
    }

    /// Puts a new pane beside (`Horizontal`) or below (`Vertical`) the current one.
    fn split(&mut self, axis: Option<Axis>, settings: &Config) -> anyhow::Result<()> {
        let target = self.active_id();
        let Some(size) = self.panes.get(&target).map(|pane| pane.session.size()) else {
            return Ok(());
        };
        let rect = self.rect_of(target);
        let axis = axis.unwrap_or(if rect.w >= rect.h { Axis::Horizontal } else { Axis::Vertical });
        // Refuse to split a pane into slivers.
        let roomy = match axis {
            Axis::Horizontal => size.cols >= 12,
            Axis::Vertical => size.rows >= 5,
        };
        if !roomy {
            return Ok(());
        }
        let folder = self.current_folder();
        let id = self.spawn_pane(settings, &[], size, folder)?;
        let tab = &mut self.tabs[self.tab];
        tab.root.split(target, axis, id);
        tab.active = id;
        self.relayout();
        self.report_focus_change(target);
        Ok(())
    }

    /// Ends a pane's shell and gives its space to its neighbours. Closing the
    /// last pane of a tab closes the tab; closing the last tab quits.
    fn close_pane(&mut self, id: u64) {
        let Some(pane) = self.panes.remove(&id) else { return };
        pane.session.shutdown();
        if self.selecting == Some(id) {
            self.selecting = None;
        }
        if self.reported.is_some_and(|(pane, _)| pane == id) {
            self.reported = None;
        }
        if self.search.as_ref().is_some_and(|search| search.pane == id) {
            self.search = None;
        }

        let Some(index) = self.tabs.iter().position(|tab| tab.root.contains(id)) else { return };
        let tab = &mut self.tabs[index];
        let position = tab.root.panes().iter().position(|pane| *pane == id).unwrap_or(0);
        match std::mem::replace(&mut tab.root, Node::Pane(id)).remove(id) {
            Some(root) => {
                tab.root = root;
                if tab.active == id {
                    // The keyboard goes to the pane before the one closed.
                    let rest = tab.root.panes();
                    tab.active = rest[position.saturating_sub(1).min(rest.len() - 1)];
                }
            }
            None => {
                self.tabs.remove(index);
                if self.tabs.is_empty() {
                    self.quit = true;
                    return;
                }
                if index < self.tab {
                    self.tab -= 1;
                }
                self.tab = self.tab.min(self.tabs.len() - 1);
            }
        }
        self.relayout();
    }

    /// Works out where the current tab's panes go and resizes their shells to fit.
    fn relayout(&mut self) {
        self.rects.clear();
        self.dividers.clear();
        let Some(tab) = self.tabs.get(self.tab) else { return };
        tab.root.arrange(
            self.renderer.content_area(),
            self.renderer.pane_gap(),
            &mut self.rects,
            &mut self.dividers,
        );
        for (id, rect) in &self.rects {
            if let Some(pane) = self.panes.get_mut(id) {
                pane.session.resize(self.renderer.grid_size_for(*rect));
            }
        }
        self.sync_title();
        self.redraw();
    }

    /// The window title follows the pane that has the keyboard.
    fn sync_title(&self) {
        match self.panes.get(&self.active_id()) {
            Some(pane) if !pane.title.is_empty() => self.window.set_title(&pane.title),
            _ => self.window.set_title(TITLE),
        }
    }

    fn perform(&mut self, action: Action, settings: &Config) {
        let count = self.tabs.len().max(1);
        let result = match action {
            Action::NewTab => self.new_tab(settings, &[]),
            Action::Split(axis) => self.split(axis, settings),
            Action::ClosePane => {
                self.close_pane(self.active_id());
                Ok(())
            }
            Action::NextTab => {
                self.select_tab((self.tab + 1) % count);
                Ok(())
            }
            Action::PrevTab => {
                self.select_tab((self.tab + count - 1) % count);
                Ok(())
            }
            Action::GoToTab(index) => {
                self.select_tab(index);
                Ok(())
            }
            Action::Focus(direction) => {
                if let Some(id) = layout::neighbour(&self.rects, self.active_id(), direction) {
                    self.focus_pane(id);
                }
                Ok(())
            }
            Action::MoveTab(right) => {
                let target = if right { self.tab + 1 } else { self.tab.wrapping_sub(1) };
                if target < self.tabs.len() {
                    self.tabs.swap(self.tab, target);
                    self.tab = target;
                    self.redraw();
                }
                Ok(())
            }
            Action::RenameTab => {
                self.start_rename();
                Ok(())
            }
            Action::ToggleHelp => {
                self.toggle_help();
                Ok(())
            }
            Action::CycleFx => {
                self.renderer.cycle_fx();
                self.window.request_redraw();
                Ok(())
            }
            Action::CyclePhosphor => {
                self.renderer.cycle_phosphor();
                self.window.request_redraw();
                Ok(())
            }
            Action::ToggleSearch => {
                self.search = match self.search.take() {
                    Some(_) => None,
                    None => Some(Search::new(self.active_id())),
                };
                self.redraw();
                Ok(())
            }
            Action::Resize(direction) => {
                let id = self.active_id();
                if self.tabs[self.tab].root.resize(id, direction, RESIZE_STEP) {
                    self.relayout();
                }
                Ok(())
            }
        };
        if let Err(err) = result {
            log::error!("could not start a shell: {err:#}");
        }
    }

    fn toggle_help(&mut self) {
        self.help = !self.help;
        self.redraw();
    }

    /// Starts typing a new name for the current tab into the status strip.
    fn start_rename(&mut self) {
        let Some(tab) = self.tabs.get(self.tab) else { return };
        self.search = None;
        self.rename = Some(tab.name.clone().unwrap_or_default());
        self.redraw();
    }

    /// A key pressed while a tab is being renamed.
    fn on_rename_key(&mut self, event: &KeyEvent) {
        let Some(mut name) = self.rename.take() else { return };
        let (ctrl, alt) = (self.mods.control_key(), self.mods.alt_key());
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {}
            Key::Named(NamedKey::Enter) => {
                if let Some(tab) = self.tabs.get_mut(self.tab) {
                    let name = name.trim();
                    tab.name = (!name.is_empty()).then(|| name.to_string());
                }
            }
            Key::Named(NamedKey::Backspace) => {
                name.pop();
                self.rename = Some(name);
            }
            _ => {
                if !ctrl && !alt {
                    let typed = event.text.as_deref().unwrap_or("");
                    name.extend(typed.chars().filter(|c| !c.is_control()));
                }
                self.rename = Some(name);
            }
        }
        self.redraw();
    }

    // ---- Input to the current pane ----

    /// Sends typed or pasted bytes to the current pane's shell and returns it
    /// to the live screen.
    fn send(&mut self, bytes: Vec<u8>) {
        let Some(pane) = self.panes.get(&self.active_id()) else { return };
        {
            let mut term = pane.session.term.lock();
            term.selection = None;
            term.scroll_display(Scroll::Bottom);
        }
        pane.session.write(bytes);
        self.redraw();
    }

    /// Copies the current pane's selection. Returns false when nothing is selected.
    fn copy(&mut self) -> bool {
        let text = self
            .panes
            .get(&self.active_id())
            .and_then(|pane| pane.session.term.lock().selection_to_string())
            .filter(|text| !text.is_empty());
        let Some(text) = text else { return false };
        set_clipboard(text);
        true
    }

    fn clear_selection(&mut self) {
        if let Some(pane) = self.panes.get(&self.active_id()) {
            pane.session.term.lock().selection = None;
        }
        self.redraw();
    }

    fn paste(&mut self) {
        let Some(text) = get_clipboard().filter(|text| !text.is_empty()) else { return };
        let bytes = input::paste_bytes(&text, self.mode(self.active_id()));
        self.send(bytes);
    }

    // ---- Keyboard ----

    fn on_key(&mut self, event: KeyEvent, settings: &Config) {
        // Any key ends the start-up readout.
        if self.renderer.skip_boot() {
            self.window.request_redraw();
        }

        let (ctrl, shift, alt) =
            (self.mods.control_key(), self.mods.shift_key(), self.mods.alt_key());
        let code = match event.physical_key {
            PhysicalKey::Code(code) => Some(code),
            PhysicalKey::Unidentified(_) => None,
        };
        let arrow = match code {
            Some(KeyCode::ArrowLeft) => Some(Direction::Left),
            Some(KeyCode::ArrowRight) => Some(Direction::Right),
            Some(KeyCode::ArrowUp) => Some(Direction::Up),
            Some(KeyCode::ArrowDown) => Some(Direction::Down),
            _ => None,
        };

        // The shortcuts screen closes on any key (but not on a modifier alone).
        if self.help {
            let modifier = matches!(
                event.logical_key,
                Key::Named(NamedKey::Control | NamedKey::Shift | NamedKey::Alt | NamedKey::Super)
            );
            if !modifier {
                self.toggle_help();
            }
            return;
        }
        if self.rename.is_some() {
            self.on_rename_key(&event);
            return;
        }

        // Ctrl+Shift+F opens and closes search; while it is open the
        // keyboard edits the query.
        if ctrl && shift && !alt && code == Some(KeyCode::KeyF) {
            self.perform(Action::ToggleSearch, settings);
            return;
        }
        if self.search.is_some() {
            self.on_search_key(&event, code);
            return;
        }

        let mut action = None;
        if ctrl && shift && !alt {
            match code {
                // Ctrl+Shift+E cycles the effects level, Ctrl+Shift+P the phosphor.
                Some(KeyCode::KeyE) => {
                    self.renderer.cycle_fx();
                    self.window.request_redraw();
                    return;
                }
                Some(KeyCode::KeyP) => {
                    self.renderer.cycle_phosphor();
                    self.window.request_redraw();
                    return;
                }
                Some(KeyCode::KeyC) => {
                    self.copy();
                    return;
                }
                Some(KeyCode::KeyV) => {
                    self.paste();
                    return;
                }
                Some(KeyCode::KeyT) => action = Some(Action::NewTab),
                Some(KeyCode::KeyW) => action = Some(Action::ClosePane),
                Some(KeyCode::Tab) => action = Some(Action::PrevTab),
                Some(KeyCode::KeyR) => action = Some(Action::RenameTab),
                Some(KeyCode::Slash) => action = Some(Action::ToggleHelp),
                Some(KeyCode::PageUp) => action = Some(Action::MoveTab(false)),
                Some(KeyCode::PageDown) => action = Some(Action::MoveTab(true)),
                _ => {}
            }
        } else if ctrl && !shift && !alt {
            match code {
                // Ctrl+C copies when text is selected; otherwise it interrupts as usual.
                Some(KeyCode::KeyC) if self.copy() => {
                    self.clear_selection();
                    return;
                }
                Some(KeyCode::KeyV) => {
                    self.paste();
                    return;
                }
                Some(KeyCode::Tab) => action = Some(Action::NextTab),
                _ => {}
            }
        } else if ctrl && alt && !shift {
            // Ctrl+Alt+1..9 jump to a tab.
            const DIGITS: [KeyCode; 9] = [
                KeyCode::Digit1,
                KeyCode::Digit2,
                KeyCode::Digit3,
                KeyCode::Digit4,
                KeyCode::Digit5,
                KeyCode::Digit6,
                KeyCode::Digit7,
                KeyCode::Digit8,
                KeyCode::Digit9,
            ];
            let index = code.and_then(|code| DIGITS.iter().position(|digit| *digit == code));
            action = index.filter(|index| *index < self.tabs.len()).map(Action::GoToTab);
        } else if alt && !ctrl {
            // Alt+Shift+Plus/Minus/D split. With more than one pane showing,
            // Alt+arrows move between panes and Alt+Shift+arrows resize them;
            // with a single pane those keys go to the program as usual.
            let split_view = self.rects.len() > 1;
            action = match (code, arrow, shift) {
                (Some(KeyCode::Equal), _, true) => Some(Action::Split(Some(Axis::Horizontal))),
                (Some(KeyCode::Minus), _, true) => Some(Action::Split(Some(Axis::Vertical))),
                (Some(KeyCode::KeyD), _, true) => Some(Action::Split(None)),
                (_, Some(direction), true) if split_view => Some(Action::Resize(direction)),
                (_, Some(direction), false) if split_view => Some(Action::Focus(direction)),
                _ => None,
            };
        } else if shift && !ctrl && !alt {
            match event.logical_key {
                Key::Named(NamedKey::Insert) => {
                    self.paste();
                    return;
                }
                // Shift+PageUp/PageDown page through scrollback.
                Key::Named(NamedKey::PageUp) => {
                    self.scroll(self.active_id(), Scroll::PageUp);
                    return;
                }
                Key::Named(NamedKey::PageDown) => {
                    self.scroll(self.active_id(), Scroll::PageDown);
                    return;
                }
                _ => {}
            }
        }
        if let Some(action) = action {
            self.perform(action, settings);
            return;
        }

        if let Some(bytes) = input::key_to_bytes(&event, self.mods, self.mode(self.active_id())) {
            self.sound.key();
            self.send(bytes);
        }
    }

    /// A key pressed while the search bar is open.
    fn on_search_key(&mut self, event: &KeyEvent, code: Option<KeyCode>) {
        let Some(mut search) = self.search.take() else { return };
        // The search closes if its pane has gone.
        let Some(pane) = self.panes.get(&search.pane) else { return };
        let (ctrl, shift, alt) =
            (self.mods.control_key(), self.mods.shift_key(), self.mods.alt_key());
        let mut open = true;
        {
            let mut term = pane.session.term.lock();
            let mut typed = String::new();
            match &event.logical_key {
                // The match stays selected after closing, ready to copy.
                Key::Named(NamedKey::Escape) => open = false,
                Key::Named(NamedKey::Enter) => {
                    search.step(&mut *term, if shift { Towards::Right } else { Towards::Left });
                }
                Key::Named(NamedKey::Backspace) => {
                    search.query.pop();
                    search.refresh(&mut *term);
                }
                _ if ctrl && !alt && code == Some(KeyCode::KeyV) => {
                    let pasted = get_clipboard().unwrap_or_default();
                    typed.push_str(pasted.lines().next().unwrap_or(""));
                }
                _ if !ctrl && !alt => typed.push_str(event.text.as_deref().unwrap_or("")),
                _ => {}
            }
            typed.retain(|c| !c.is_control());
            if !typed.is_empty() {
                search.query.push_str(&typed);
                search.refresh(&mut *term);
            }
        }
        if open {
            self.search = Some(search);
        }
        self.redraw();
    }

    fn scroll(&mut self, id: u64, scroll: Scroll) {
        if let Some(pane) = self.panes.get(&id) {
            pane.session.term.lock().scroll_display(scroll);
        }
        self.redraw();
    }

    // ---- Mouse ----

    /// The mouse position in the picture.
    fn pointer(&self) -> (f32, f32) {
        self.renderer.scene_pos(self.mouse.x, self.mouse.y)
    }

    /// The pane the mouse is over, counting half of each gap as the pane beside it.
    fn pane_under_mouse(&self) -> Option<u64> {
        let (x, y) = self.pointer();
        let reach = self.renderer.pane_gap() / 2.0;
        self.rects
            .iter()
            .find(|(_, rect)| {
                x >= rect.x - reach
                    && x < rect.x + rect.w + reach
                    && y >= rect.y - reach
                    && y < rect.y + rect.h + reach
            })
            .map(|(id, _)| *id)
    }

    /// The cell of pane `id` nearest the mouse.
    fn hit(&self, id: u64) -> Hit {
        let (x, y) = self.pointer();
        self.renderer.hit_in(self.rect_of(id), x, y)
    }

    /// The web link under the mouse, if any.
    fn link_under_mouse(&self) -> Option<String> {
        let id = self.pane_under_mouse()?;
        let hit = self.hit(id);
        if hit.above || hit.below {
            return None;
        }
        let term = self.panes.get(&id)?.session.term.lock();
        links::link_at(&*term, grid_point(&*term, hit))
    }

    /// Shows a hand over a link while Ctrl is held, the text cursor otherwise.
    fn update_pointer(&mut self) {
        let (x, y) = self.pointer();
        let divider = self.dividers.iter().find(|divider| divider.rect.contains(x, y));
        let icon = if self.renderer.hud_at(x, y).is_some() {
            CursorIcon::Pointer
        } else if self.help {
            CursorIcon::Default
        } else if let Some(divider) = divider {
            match divider.axis {
                Axis::Horizontal => CursorIcon::ColResize,
                Axis::Vertical => CursorIcon::RowResize,
            }
        } else if self.mods.control_key()
            && self.selecting.is_none()
            && self.link_under_mouse().is_some()
        {
            CursorIcon::Pointer
        } else {
            CursorIcon::Text
        };
        if icon != self.pointer_icon {
            self.pointer_icon = icon;
            self.window.set_cursor(icon);
        }
    }

    /// True when the program in a pane has asked to receive mouse events.
    /// Holding Shift hands the mouse back to the terminal for selecting.
    fn mouse_reporting(&self, id: u64) -> bool {
        self.mode(id).intersects(TermMode::MOUSE_MODE) && !self.mods.shift_key()
    }

    fn report_mouse(&mut self, id: u64, button: u8, action: MouseAction, hit: Hit) {
        let report =
            input::mouse_report(self.mode(id), button, action, hit.col, hit.row, self.mods);
        if let (Some(bytes), Some(pane)) = (report, self.panes.get(&id)) {
            pane.session.write(bytes);
        }
    }

    /// A click on a tab label: switch to it, and start a drag to reorder.
    /// A double click renames it.
    fn click_tab(&mut self, index: usize, x: f32) {
        let now = Instant::now();
        let double = self
            .last_tab_click
            .is_some_and(|(at, tab)| tab == index && now.duration_since(at) < MULTI_CLICK);
        self.last_tab_click = Some((now, index));
        self.select_tab(index);
        if double {
            self.start_rename();
        } else {
            self.drag = Some(Drag::Tab(index));
            self.drag_x = x;
        }
    }

    /// The mouse moved with something held.
    fn on_drag(&mut self, drag: Drag) {
        let (x, y) = self.pointer();
        match drag {
            Drag::Divider { path, axis, area } => {
                // Put the middle of the gap under the mouse.
                let gap = self.renderer.pane_gap();
                let share = match axis {
                    Axis::Horizontal => (x - area.x - gap / 2.0) / (area.w - gap).max(1.0),
                    Axis::Vertical => (y - area.y - gap / 2.0) / (area.h - gap).max(1.0),
                };
                let Some(tab) = self.tabs.get_mut(self.tab) else { return };
                if tab.root.set_ratio(&path, share) {
                    self.relayout();
                }
            }
            Drag::Tab(from) => {
                let before = std::mem::replace(&mut self.drag_x, x);
                let Some(HudHit::Tab(over)) = self.renderer.hud_at(x, y) else { return };
                // Labels differ in width, so only move the tab while the
                // mouse is travelling towards its new place; otherwise it
                // could flip back and forth under a still pointer.
                let towards = (over > from && x > before) || (over < from && x < before);
                if towards && from < self.tabs.len() && over < self.tabs.len() {
                    let tab = self.tabs.remove(from);
                    self.tabs.insert(over, tab);
                    self.tab = over;
                    self.drag = Some(Drag::Tab(over));
                    self.redraw();
                }
            }
        }
    }

    fn on_mouse_button(&mut self, button: MouseButton, pressed: bool) {
        if !pressed {
            if button == MouseButton::Left && self.drag.take().is_some() {
                return;
            }
            // A release goes to whichever pane was sent the press.
            if let Some((id, code)) = self.reported.take() {
                let hit = self.hit(id);
                self.report_mouse(id, code, MouseAction::Release, hit);
                return;
            }
        }

        if pressed {
            // A click anywhere closes the shortcuts screen.
            if self.help {
                self.toggle_help();
                return;
            }
            let (x, y) = self.pointer();
            if button == MouseButton::Left {
                // The title bar: tabs and the look and help buttons.
                match self.renderer.hud_at(x, y) {
                    Some(HudHit::Tab(index)) => return self.click_tab(index, x),
                    Some(HudHit::Fx) => {
                        self.renderer.cycle_fx();
                        return self.window.request_redraw();
                    }
                    Some(HudHit::Phosphor) => {
                        self.renderer.cycle_phosphor();
                        return self.window.request_redraw();
                    }
                    Some(HudHit::Help) => return self.toggle_help(),
                    None => {}
                }
                // A divider between panes: start dragging it.
                if let Some(divider) = self.dividers.iter().find(|d| d.rect.contains(x, y)) {
                    self.drag = Some(Drag::Divider {
                        path: divider.path.clone(),
                        axis: divider.axis,
                        area: divider.area,
                    });
                    return;
                }
            }
            // Clicking a pane gives it the keyboard.
            match self.pane_under_mouse() {
                Some(id) => self.focus_pane(id),
                None if button == MouseButton::Left => return,
                None => {}
            }
        }

        let id = self.active_id();
        let hit = self.hit(id);
        // Ctrl+click opens a link.
        if pressed
            && button == MouseButton::Left
            && self.mods.control_key()
            && !self.mouse_reporting(id)
        {
            if let Some(url) = self.link_under_mouse() {
                links::open(&url);
                return;
            }
        }
        if pressed && self.mouse_reporting(id) {
            let code = match button {
                MouseButton::Left => input::MOUSE_LEFT,
                MouseButton::Middle => input::MOUSE_MIDDLE,
                MouseButton::Right => input::MOUSE_RIGHT,
                _ => return,
            };
            self.reported = Some((id, code));
            self.report_mouse(id, code, MouseAction::Press, hit);
            return;
        }

        match (button, pressed) {
            (MouseButton::Left, true) => {
                let cell = (hit.col, hit.row);
                let now = Instant::now();
                let count = match self.last_click {
                    Some((at, last_cell, count))
                        if last_cell == cell && now.duration_since(at) < MULTI_CLICK =>
                    {
                        count % 3 + 1
                    }
                    _ => 1,
                };
                self.last_click = Some((now, cell, count));

                // Single click selects by character, double by word, triple by line.
                let kind = match count {
                    1 => SelectionType::Simple,
                    2 => SelectionType::Semantic,
                    _ => SelectionType::Lines,
                };
                if let Some(pane) = self.panes.get(&id) {
                    let mut term = pane.session.term.lock();
                    let point = grid_point(&*term, hit);
                    term.selection = Some(Selection::new(kind, point, hit.side));
                    self.selecting = Some(id);
                }
                self.redraw();
            }
            (MouseButton::Left, false) => {
                // A click without a drag selects nothing.
                if let Some(pane) = self.selecting.take().and_then(|id| self.panes.get(&id)) {
                    let mut term = pane.session.term.lock();
                    if term.selection.as_ref().is_some_and(Selection::is_empty) {
                        term.selection = None;
                    }
                }
            }
            // Right click copies the selection, or pastes when there is none.
            (MouseButton::Right, true) => {
                if self.copy() {
                    self.clear_selection();
                } else {
                    self.paste();
                }
            }
            (MouseButton::Middle, true) => self.paste(),
            _ => {}
        }
    }

    fn on_mouse_move(&mut self, position: PhysicalPosition<f64>) {
        self.mouse = position;
        if let Some(drag) = self.drag.clone() {
            self.on_drag(drag);
            return;
        }
        self.update_pointer();

        if let Some(id) = self.selecting {
            let hit = self.hit(id);
            if let Some(pane) = self.panes.get(&id) {
                let mut term = pane.session.term.lock();
                // Dragging past the top or bottom edge scrolls through history.
                if hit.above || hit.below {
                    term.scroll_display(Scroll::Delta(if hit.above { 1 } else { -1 }));
                }
                let point = grid_point(&*term, hit);
                if let Some(selection) = &mut term.selection {
                    selection.update(point, hit.side);
                }
            }
            self.redraw();
            return;
        }

        // Motion goes to the current pane while the mouse is over it, or
        // while a button pressed in it is still held.
        let id = self.active_id();
        let held = self.reported.filter(|(pane, _)| *pane == id).map(|(_, button)| button);
        if held.is_none() && self.pane_under_mouse() != Some(id) {
            return;
        }
        if self.mouse_reporting(id) {
            let mode = self.mode(id);
            let wanted = mode.contains(TermMode::MOUSE_MOTION)
                || (mode.contains(TermMode::MOUSE_DRAG) && held.is_some());
            let hit = self.hit(id);
            let cell = (hit.col, hit.row);
            if wanted && self.reported_cell != Some(cell) {
                self.reported_cell = Some(cell);
                self.report_mouse(id, held.unwrap_or(input::MOUSE_NONE), MouseAction::Motion, hit);
            }
        }
    }

    fn on_wheel(&mut self, delta: MouseScrollDelta) {
        // The wheel scrolls the pane under the mouse.
        let id = self.pane_under_mouse().unwrap_or_else(|| self.active_id());
        let Some(cell_h) = self.panes.get(&id).map(|pane| pane.session.size().cell_h) else {
            return;
        };
        let lines = match delta {
            MouseScrollDelta::LineDelta(_, y) => y as f64 * 3.0,
            MouseScrollDelta::PixelDelta(pos) => pos.y / cell_h.max(1) as f64,
        } + self.scroll_remainder;
        let whole = lines.trunc();
        self.scroll_remainder = lines - whole;
        let whole = whole as i32;
        if whole == 0 {
            return;
        }
        let steps = whole.unsigned_abs() as usize;
        let mode = self.mode(id);

        if self.mouse_reporting(id) {
            let button = if whole > 0 { input::MOUSE_WHEEL_UP } else { input::MOUSE_WHEEL_DOWN };
            let hit = self.hit(id);
            for _ in 0..steps {
                self.report_mouse(id, button, MouseAction::Press, hit);
            }
        } else if mode.contains(TermMode::ALT_SCREEN) {
            // Full-screen apps have no scrollback; send arrow keys instead.
            if mode.contains(TermMode::ALTERNATE_SCROLL) {
                let key: &[u8] = match (whole > 0, mode.contains(TermMode::APP_CURSOR)) {
                    (true, true) => b"\x1bOA",
                    (true, false) => b"\x1b[A",
                    (false, true) => b"\x1bOB",
                    (false, false) => b"\x1b[B",
                };
                self.panes[&id].session.write(key.repeat(steps));
            }
        } else {
            self.scroll(id, Scroll::Delta(whole));
        }
    }

    fn on_focus(&mut self, focused: bool) {
        self.renderer.set_focused(focused);
        let id = self.active_id();
        if self.mode(id).contains(TermMode::FOCUS_IN_OUT) {
            self.panes[&id].session.write(if focused { &b"\x1b[I"[..] } else { &b"\x1b[O"[..] });
        }
        self.window.request_redraw();
    }

    // ---- Events from the shells ----

    fn on_term_event(&mut self, id: u64, event: TermEvent) {
        if matches!(event, TermEvent::ChildExit(_) | TermEvent::Exit) {
            self.close_pane(id);
            return;
        }
        let Some(pane) = self.panes.get_mut(&id) else { return };
        match event {
            TermEvent::Bell => self.sound.bell(),
            TermEvent::Wakeup => {
                // Output in a tab that is not showing needs no redraw.
                if self.rects.iter().any(|(shown, _)| *shown == id) {
                    self.redraw();
                }
            }
            TermEvent::Title(title) => {
                pane.title = title;
                self.sync_title();
                self.redraw();
            }
            TermEvent::ResetTitle => {
                pane.title.clear();
                self.sync_title();
                self.redraw();
            }
            TermEvent::PtyWrite(text) => pane.session.write(text.into_bytes()),
            // Programs asking to copy to, or read from, the clipboard (OSC 52).
            TermEvent::ClipboardStore(_, text) => set_clipboard(text),
            TermEvent::ClipboardLoad(_, format) => {
                if let Some(text) = get_clipboard() {
                    pane.session.write(format(&text).into_bytes());
                }
            }
            TermEvent::ColorRequest(index, format) => {
                let color = pane.session.term.lock().colors()[index].unwrap_or_else(|| {
                    let [r, g, b] = palette::default_color(index);
                    AnsiRgb { r, g, b }
                });
                pane.session.write(format(color).into_bytes());
            }
            TermEvent::TextAreaSizeRequest(format) => {
                let size = pane.session.size().window_size();
                pane.session.write(format(size).into_bytes());
            }
            _ => {}
        }
    }
}

/// The grid position (including scrollback) under a hit.
fn grid_point<T>(term: &alacritty_terminal::Term<T>, hit: Hit) -> Point {
    let hit_point = Point::new(
        hit.row.min(term.screen_lines() - 1),
        Column(hit.col.min(term.columns() - 1)),
    );
    viewport_to_point(term.grid().display_offset(), hit_point)
}

/// A pane title cut down for a tab: a program's path becomes its name.
fn tab_label(title: &str) -> String {
    let path = std::path::Path::new(title);
    let is_program = path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
    match path.file_stem().and_then(|stem| stem.to_str()) {
        Some(stem) if is_program => stem.to_string(),
        _ => title.to_string(),
    }
}

fn get_clipboard() -> Option<String> {
    arboard::Clipboard::new().and_then(|mut clipboard| clipboard.get_text()).ok()
}

fn set_clipboard(text: String) {
    if let Err(err) = arboard::Clipboard::new().and_then(|mut clipboard| clipboard.set_text(text)) {
        log::warn!("could not copy to the clipboard: {err}");
    }
}

struct App {
    proxy: EventLoopProxy<UserEvent>,
    /// Program and arguments to run in the first pane instead of the shell (`-e`).
    command: Vec<String>,
    settings: ConfigFile,
    state: Option<State>,
}

impl App {
    fn start(&self, event_loop: &ActiveEventLoop) -> anyhow::Result<State> {
        let attributes = Window::default_attributes()
            .with_title(TITLE)
            .with_theme(Some(Theme::Dark))
            .with_window_icon(Icon::from_rgba(icon::rgba(64), 64, 64).ok())
            .with_inner_size(LogicalSize::new(1100.0, 700.0))
            // `HACKTERM_INACTIVE=1` opens the window without taking the
            // keyboard, so an automated run cannot swallow someone's typing.
            .with_active(std::env::var_os("HACKTERM_INACTIVE").is_none());
        let window = Arc::new(event_loop.create_window(attributes)?);
        window.set_cursor(CursorIcon::Text);
        // Lets input methods and the emoji panel deliver composed text.
        window.set_ime_allowed(true);

        let settings = &self.settings.config;
        let mut renderer =
            pollster::block_on(Renderer::new(window.clone(), event_loop, settings))?;
        renderer.apply_config(settings, self.settings.error.is_some());
        let now = Instant::now();
        let mut state = State {
            proxy: self.proxy.clone(),
            panes: HashMap::new(),
            tabs: Vec::new(),
            tab: 0,
            next_pane: 1,
            rects: Vec::new(),
            dividers: Vec::new(),
            quit: false,
            renderer,
            mods: ModifiersState::empty(),
            scroll_remainder: 0.0,
            next_stats: now + STATS_INTERVAL,
            next_frame: now,
            mouse: PhysicalPosition::new(0.0, 0.0),
            selecting: None,
            reported: None,
            reported_cell: None,
            last_click: None,
            pointer_icon: CursorIcon::Text,
            search: None,
            rename: None,
            help: false,
            drag: None,
            drag_x: 0.0,
            last_tab_click: None,
            sound: Sound::new(settings.sound),
            window,
        };
        state.new_tab(settings, &self.command)?;
        if settings.look.boot {
            let shell = state.pane_title(state.active_id());
            state.renderer.start_boot(&shell);
        }

        // `HACKTERM_ACTIONS=split_right,new_tab,...` runs tab and pane
        // actions at start-up, to open with a layout already in place.
        if let Ok(names) = std::env::var("HACKTERM_ACTIONS") {
            for name in names.split(',').map(str::trim).filter(|name| !name.is_empty()) {
                match Action::parse(name) {
                    Some(action) => state.perform(action, settings),
                    None => log::warn!("unknown action `{name}` in HACKTERM_ACTIONS"),
                }
            }
        }
        Ok(state)
    }

    /// Runs the timers: the status strip once a second, and steady frames
    /// while the picture is animating. Otherwise the app sleeps until input.
    fn tick(&mut self, event_loop: &ActiveEventLoop) {
        let Some(state) = &mut self.state else { return };
        let now = Instant::now();

        if now >= state.next_stats {
            state.next_stats = now + STATS_INTERVAL;
            state.renderer.refresh_stats();
            // Pick up a saved settings file.
            if self.settings.poll() {
                let settings = &self.settings.config;
                state.renderer.apply_config(settings, self.settings.error.is_some());
                state.sound.configure(settings.sound);
                for pane in state.panes.values() {
                    pane.session.set_scrollback(settings.terminal.scrollback);
                }
                state.relayout();
            }
            state.window.request_redraw();
        }
        let mut deadline = state.next_stats;

        if state.renderer.animating() {
            if now >= state.next_frame {
                state.next_frame = now + FRAME_INTERVAL;
                state.window.request_redraw();
            }
            deadline = deadline.min(state.next_frame);
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }
        match self.start(event_loop) {
            Ok(state) => self.state = Some(state),
            Err(err) => {
                log::error!("startup failed: {err:#}");
                event_loop.exit();
            }
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        let Some(state) = &mut self.state else { return };
        let UserEvent::Term(id, event) = event;
        state.on_term_event(id, event);
        if state.quit {
            event_loop.exit();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.tick(event_loop);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(state) = &mut self.state else { return };
        let settings = &self.settings.config;
        match event {
            WindowEvent::CloseRequested => {
                for pane in state.panes.values() {
                    pane.session.shutdown();
                }
                state.quit = true;
            }
            WindowEvent::Resized(size) => {
                state.renderer.resize(size.width, size.height);
                state.relayout();
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                state.renderer.set_scale(scale_factor as f32);
                state.relayout();
            }
            WindowEvent::RedrawRequested => state.render(),
            WindowEvent::Focused(focused) => state.on_focus(focused),
            WindowEvent::ModifiersChanged(mods) => {
                state.mods = mods.state();
                state.update_pointer();
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                state.on_key(event, settings);
            }
            WindowEvent::Ime(Ime::Commit(text)) => state.send(text.into_bytes()),
            WindowEvent::CursorMoved { position, .. } => state.on_mouse_move(position),
            WindowEvent::MouseInput { state: button_state, button, .. } => {
                state.on_mouse_button(button, button_state == ElementState::Pressed);
            }
            WindowEvent::MouseWheel { delta, .. } => state.on_wheel(delta),
            _ => {}
        }
        if state.quit {
            event_loop.exit();
        }
    }
}

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn,fontdb=error"))
        .init();

    // hackterm [--config <file>] [-e <program> [args...]]
    const USAGE: &str = "usage: hackterm [--config <file>] [-e <program> [args...]]";
    let mut args = std::env::args().skip(1);
    let mut command = Vec::new();
    let mut config_path = config::default_path();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            // Runs a program instead of the default shell; takes the rest of the line.
            "-e" | "--command" => {
                command = args.by_ref().collect();
                anyhow::ensure!(!command.is_empty(), "`-e` needs a program\n{USAGE}");
            }
            "--config" => {
                let path = args
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("`--config` needs a file\n{USAGE}"))?;
                config_path = Some(path.into());
            }
            other => anyhow::bail!("unknown argument `{other}`\n{USAGE}"),
        }
    }
    let settings = ConfigFile::open(config_path);

    let event_loop = EventLoop::<UserEvent>::with_user_event().build()?;
    let mut app = App { proxy: event_loop.create_proxy(), command, settings, state: None };
    event_loop.run_app(&mut app)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_names() {
        assert_eq!(Action::parse("new_tab"), Some(Action::NewTab));
        assert_eq!(Action::parse("split_down"), Some(Action::Split(Some(Axis::Vertical))));
        assert_eq!(Action::parse("focus_left"), Some(Action::Focus(Direction::Left)));
        assert_eq!(Action::parse("resize_up"), Some(Action::Resize(Direction::Up)));
        assert_eq!(Action::parse("focus_sideways"), None);
        assert_eq!(Action::parse("explode"), None);
    }

    #[test]
    fn tab_labels_name_the_program() {
        assert_eq!(tab_label(r"C:\Windows\System32\cmd.exe"), "cmd");
        assert_eq!(tab_label("powershell.EXE"), "powershell");
        assert_eq!(tab_label("~/projects/site"), "~/projects/site");
        assert_eq!(tab_label("Claude Code"), "Claude Code");
    }
}
