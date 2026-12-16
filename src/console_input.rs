//! Windows console input-mode repair, layered over crossterm's raw mode.
//!
//! Failure shape (the `/model` pick typing `[A` and refusing to close): when
//! the console input buffer carries `ENABLE_VIRTUAL_TERMINAL_INPUT` — the
//! default on ConPTY-connected terminals — `ReadConsoleInput` hands the app
//! the terminal's VT input stream as one `INPUT_RECORD` **per byte** instead
//! of translated key events. crossterm 0.28's record parser then drops the
//! `0x1b` (ESC) byte records (`ToUnicodeEx` on a synthetic VK yields nothing)
//! while the sequence tail survives as literal `Char`s. The visible damage:
//! an arrow key types `[A` into a pick filter, and Esc never fires at all —
//! a modal the user cannot leave.
//!
//! Clearing the flag restores conhost's own translation: arrows, Esc and
//! mouse arrive as VK-based key/mouse records — the path console apps have
//! always used. Known cost: bracketed-paste markers are no longer visible to
//! the app, so multi-line paste submits per line, and terminal focus reports
//! may not surface.

use std::io;

/// [`crossterm::terminal::enable_raw_mode`] plus the Windows input repair.
///
/// Every raw-mode entry point must go through here (run loop, session
/// picker): `disable_raw_mode` restores the original console mode — which
/// carries the flag — so a later plain `enable_raw_mode` re-arms the
/// byte-record behavior.
pub fn enable_raw_mode() -> io::Result<()> {
    crossterm::terminal::enable_raw_mode()?;
    #[cfg(windows)]
    clear_virtual_terminal_input();
    Ok(())
}

/// Drop `ENABLE_VIRTUAL_TERMINAL_INPUT` from the stdin buffer so conhost
/// translates VT input back into key events. A no-op on failure (non-console
/// stdin, e.g. piped smoke runs) — those handles never had the flag.
#[cfg(windows)]
fn clear_virtual_terminal_input() {
    const STD_INPUT_HANDLE: u32 = -10i32 as u32;
    const ENABLE_VIRTUAL_TERMINAL_INPUT: u32 = 0x0200;
    // SAFETY: plain kernel32 console calls; handles come from the OS and no
    // caller-supplied pointers are dereferenced.
    unsafe {
        let handle = GetStdHandle(STD_INPUT_HANDLE);
        if handle.is_null() || handle == -1isize as *mut core::ffi::c_void {
            return;
        }
        let mut mode = 0u32;
        if GetConsoleMode(handle, &mut mode) != 0 && mode & ENABLE_VIRTUAL_TERMINAL_INPUT != 0 {
            let _ = SetConsoleMode(handle, mode & !ENABLE_VIRTUAL_TERMINAL_INPUT);
        }
    }
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetStdHandle(n_std_handle: u32) -> *mut core::ffi::c_void;
    fn GetConsoleMode(console_handle: *mut core::ffi::c_void, mode: *mut u32) -> i32;
    fn SetConsoleMode(console_handle: *mut core::ffi::c_void, mode: u32) -> i32;
}
