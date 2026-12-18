//! The shell process and the emulation core that interprets its output.

use std::borrow::Cow;
use std::sync::Arc;

use alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop as PtyLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::tty;
use winit::event_loop::EventLoopProxy;

use crate::config;

/// Events delivered to the window's event loop from other threads.
#[derive(Debug)]
pub enum UserEvent {
    /// Something happened in the pane with this id.
    Term(u64, TermEvent),
}

/// Forwards one pane's emulation-core events to the window thread.
#[derive(Clone)]
pub struct Proxy {
    pub proxy: EventLoopProxy<UserEvent>,
    pub pane: u64,
}

impl EventListener for Proxy {
    fn send_event(&self, event: TermEvent) {
        let _ = self.proxy.send_event(UserEvent::Term(self.pane, event));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridSize {
    pub cols: usize,
    pub rows: usize,
    pub cell_w: u16,
    pub cell_h: u16,
}

impl GridSize {
    pub fn window_size(&self) -> WindowSize {
        WindowSize {
            num_lines: self.rows as u16,
            num_cols: self.cols as u16,
            cell_width: self.cell_w,
            cell_height: self.cell_h,
        }
    }
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

pub struct Session {
    pub term: Arc<FairMutex<Term<Proxy>>>,
    sender: EventLoopSender,
    size: GridSize,
    program: String,
}

impl Session {
    /// Starts a program in a new pseudo-terminal: `command` (program then
    /// arguments) if given, else the shell from the settings, else the
    /// default shell.
    pub fn spawn(
        size: GridSize,
        proxy: Proxy,
        command: &[String],
        settings: &config::Config,
    ) -> anyhow::Result<Self> {
        tty::setup_env();

        let (program, args) = match command.split_first() {
            Some((program, args)) => (program.clone(), args.to_vec()),
            None if !settings.shell.program.is_empty() => {
                (settings.shell.program.clone(), settings.shell.args.clone())
            }
            None => (default_shell(), Vec::new()),
        };
        let shell = tty::Shell::new(program.clone(), args);
        let working_directory = match settings.shell.working_directory.as_str() {
            "" => std::env::current_dir().ok(),
            dir => Some(dir.into()),
        };
        #[allow(unused_mut)]
        let mut options = tty::Options {
            shell: Some(shell),
            working_directory,
            ..Default::default()
        };
        #[cfg(windows)]
        {
            options.escape_args = true;
        }
        let pty = tty::new(&options, size.window_size(), 0)?;

        let config = term_config(settings.terminal.scrollback);
        let term = Arc::new(FairMutex::new(Term::new(config, &size, proxy.clone())));

        let pty_loop = PtyLoop::new(term.clone(), proxy, pty, false, false)?;
        let sender = pty_loop.channel();
        pty_loop.spawn();

        Ok(Self { term, sender, size, program })
    }

    /// The program running in this session.
    pub fn program(&self) -> &str {
        &self.program
    }

    pub fn size(&self) -> GridSize {
        self.size
    }

    pub fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        let bytes = bytes.into();
        if !bytes.is_empty() {
            let _ = self.sender.send(Msg::Input(bytes));
        }
    }

    pub fn resize(&mut self, size: GridSize) {
        if size == self.size {
            return;
        }
        self.size = size;
        self.term.lock().resize(size);
        let _ = self.sender.send(Msg::Resize(size.window_size()));
    }

    pub fn set_scrollback(&self, lines: usize) {
        self.term.lock().set_options(term_config(lines));
    }

    pub fn shutdown(&self) {
        let _ = self.sender.send(Msg::Shutdown);
    }
}

fn term_config(scrollback: usize) -> Config {
    Config { scrolling_history: scrollback, ..Default::default() }
}

/// PowerShell 7 when it is installed, otherwise Windows PowerShell.
fn default_shell() -> String {
    if cfg!(windows) {
        let on_path = |exe: &str| {
            std::env::var_os("PATH")
                .map(|paths| std::env::split_paths(&paths).any(|dir| dir.join(exe).is_file()))
                .unwrap_or(false)
        };
        if on_path("pwsh.exe") {
            "pwsh.exe".into()
        } else {
            "powershell.exe".into()
        }
    } else {
        std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into())
    }
}
