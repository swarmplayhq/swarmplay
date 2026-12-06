//! Commands to the SwarmPlay that's running, from `swarmplay --overlay` (and --home,
//! --screenshot): a desktop keyboard shortcut runs one of those, since a program on Wayland can't
//! catch keys while a game has focus. A plain `swarmplay` (the app grid's icon) sends `show` first:
//! one running, even hidden in the background, comes up instead of a second one starting. A Unix
//! socket in the runtime folder.
//! On Windows, a named pipe of this user's (other computers are refused).

use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
#[cfg(unix)]
use std::path::PathBuf;

pub const COMMANDS: [&str; 5] = ["overlay", "home", "screenshot", "record", SHOW];

/// From a second `swarmplay`: the running one's window up (out of the background too), as it was.
pub const SHOW: &str = "show";

/// From Sunshine (src/remote.rs): a device started streaming SwarmPlay ("remote-start <its
/// name>"), or quit it ("remote-end").
pub const REMOTE_START: &str = "remote-start";
pub const REMOTE_END: &str = "remote-end";

/// A command this SwarmPlay answers.
fn known(command: &str) -> bool {
    COMMANDS.contains(&command) || command == REMOTE_END || command == REMOTE_START || command.starts_with("remote-start ")
}

#[cfg(unix)]
fn socket() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("swarmplay.sock")
}

/// Hand `command` to the running SwarmPlay. False: none is running.
#[cfg(unix)]
pub fn send(command: &str) -> bool {
    UnixStream::connect(socket()).and_then(|mut s| s.write_all(command.as_bytes())).is_ok()
}

/// Whether a SwarmPlay answers on the socket (nothing is sent).
#[cfg(unix)]
pub fn running() -> bool {
    UnixStream::connect(socket()).is_ok()
}

/// Listen for commands; `handle` gets each one (on this thread: it posts to the UI).
#[cfg(unix)]
pub fn listen(handle: impl Fn(String) + Send + 'static) {
    let path = socket();
    // Another SwarmPlay answers there: leave it be.
    if UnixStream::connect(&path).is_ok() { return; }
    let _ = std::fs::remove_file(&path);
    let Ok(listener) = UnixListener::bind(&path) else { return };
    std::thread::Builder::new().name("ipc".into()).spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut text = String::new();
            // A device's name is at most 128 bytes (Sunshine's limit).
            let _ = stream.take(256).read_to_string(&mut text);
            let command = text.trim().to_string();
            if known(&command) { handle(command); }
        }
    }).ok();
}

#[cfg(windows)]
mod pipe {
    use std::fs::File;
    use std::io;
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GENERIC_WRITE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, OPEN_EXISTING, PIPE_ACCESS_INBOUND};
    use windows_sys::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, WaitNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT};

    /// One per user, as the runtime folder's socket is.
    fn name() -> Vec<u16> {
        let user: String = std::env::var("USERNAME").unwrap_or_default().chars().filter(|c| c.is_alphanumeric()).collect();
        format!(r"\.\pipe\swarmplay-{user}").encode_utf16().chain([0]).collect()
    }

    /// The running SwarmPlay's end; waits a moment when it's between two clients.
    pub fn connect() -> io::Result<File> {
        let name = name();
        for _ in 0..2 {
            let h = unsafe { CreateFileW(name.as_ptr(), GENERIC_WRITE, 0, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut()) };
            if h != INVALID_HANDLE_VALUE { return Ok(unsafe { File::from_raw_handle(h as _) }); }
            if unsafe { GetLastError() } != ERROR_PIPE_BUSY || unsafe { WaitNamedPipeW(name.as_ptr(), 500) } == 0 { break; }
        }
        Err(io::Error::last_os_error())
    }

    /// The next client, each on a new instance of the pipe; None when the pipe can't be made.
    pub fn accept() -> Option<File> {
        let name = name();
        loop {
            let h = unsafe { CreateNamedPipeW(name.as_ptr(), PIPE_ACCESS_INBOUND, PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, PIPE_UNLIMITED_INSTANCES, 0, 512, 0, std::ptr::null()) };
            if h == INVALID_HANDLE_VALUE { return None; }
            if unsafe { ConnectNamedPipe(h, std::ptr::null_mut()) } != 0 || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED {
                return Some(unsafe { File::from_raw_handle(h as _) });
            }
            unsafe { CloseHandle(h) };
        }
    }
}

/// Hand `command` to the running SwarmPlay. False: none is running.
#[cfg(windows)]
pub fn send(command: &str) -> bool {
    pipe::connect().and_then(|mut s| s.write_all(command.as_bytes())).is_ok()
}

/// Whether a SwarmPlay answers on the pipe (nothing is sent).
#[cfg(windows)]
pub fn running() -> bool {
    pipe::connect().is_ok()
}

/// Listen for commands; `handle` gets each one (on this thread: it posts to the UI).
#[cfg(windows)]
pub fn listen(handle: impl Fn(String) + Send + 'static) {
    // Another SwarmPlay answers there: leave it be.
    if running() { return; }
    std::thread::Builder::new().name("ipc".into()).spawn(move || {
        while let Some(stream) = pipe::accept() {
            let mut text = String::new();
            // A device's name is at most 128 bytes (Sunshine's limit).
            let _ = stream.take(256).read_to_string(&mut text);
            let command = text.trim().to_string();
            if known(&command) { handle(command); }
        }
    }).ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_commands_are_known_and_others_not() {
        assert!(known("home"));
        assert!(known("remote-start iPhone de Ana"));
        assert!(known("remote-start"));
        assert!(known("remote-end"));
        assert!(!known("remote-startx"));
        assert!(!known("quit"));
    }

    #[test]
    fn a_second_start_asks_the_running_one_to_show_itself() {
        assert!(known(SHOW));
        assert!(!known("show me"));
    }
}
