//! Programs Forge starts in the background run without a window.
//!
//! The service runs with no console of its own, so on Windows every console
//! program it starts (git, cmd, gh, docker, tesseract…) would otherwise open
//! a black window that flashes up and closes. Call [`NoWindow::no_window`]
//! on every `Command` the service runs; programs meant to be seen (Explorer,
//! a browser, the Forge window) don't need it.

/// Start a command without a console window, on Windows.
pub trait NoWindow {
    fn no_window(&mut self) -> &mut Self;
}

/// `CREATE_NO_WINDOW`.
#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

impl NoWindow for std::process::Command {
    fn no_window(&mut self) -> &mut Self {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            self.creation_flags(CREATE_NO_WINDOW);
        }
        self
    }
}

impl NoWindow for tokio::process::Command {
    fn no_window(&mut self) -> &mut Self {
        #[cfg(windows)]
        self.creation_flags(CREATE_NO_WINDOW);
        self
    }
}
