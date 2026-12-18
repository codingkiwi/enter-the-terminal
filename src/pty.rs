//! The shell process and the emulation core that interprets its output.

use std::borrow::Cow;
use std::path::PathBuf;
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
    /// Process id of the program, when known.
    pid: Option<u32>,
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
        folder: Option<PathBuf>,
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
        // `folder` (the folder of the pane this one was opened from) wins
        // over the settings, which win over where the app was started.
        let working_directory = folder.filter(|dir| dir.is_dir()).or_else(|| {
            match settings.shell.working_directory.as_str() {
                "" => std::env::current_dir().ok(),
                dir => Some(dir.into()),
            }
        });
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
        #[cfg(windows)]
        let pid = pty.child_watcher().pid().map(|pid| pid.get());
        #[cfg(not(windows))]
        let pid = Some(pty.child().id());

        let config = term_config(settings.terminal.scrollback);
        let term = Arc::new(FairMutex::new(Term::new(config, &size, proxy.clone())));

        let pty_loop = PtyLoop::new(term.clone(), proxy, pty, false, false)?;
        let sender = pty_loop.channel();
        pty_loop.spawn();

        Ok(Self { term, sender, size, program, pid })
    }

    /// The program running in this session.
    pub fn program(&self) -> &str {
        &self.program
    }

    /// The folder the program is currently in, if it can be read.
    pub fn folder(&self) -> Option<PathBuf> {
        folder_of(self.pid?)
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

/// The current folder of a running process.
fn folder_of(pid: u32) -> Option<PathBuf> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let pid = Pid::from_u32(pid);
    let mut system = System::new().ok()?;
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing().with_cwd(UpdateKind::Always),
    );
    system.process(pid)?.cwd().map(PathBuf::from)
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

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn reads_the_folder_another_program_is_in() {
        let folder = std::env::temp_dir().canonicalize().unwrap();
        let mut child = std::process::Command::new("cmd")
            .args(["/c", "ping", "-n", "4", "127.0.0.1"])
            .current_dir(&folder)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let found = folder_of(child.id());
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(found.and_then(|path| path.canonicalize().ok()), Some(folder));
    }
}
