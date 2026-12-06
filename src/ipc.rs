//! Commands to the SwarmPlay that's running, from `swarmplay --overlay` (and --home,
//! --screenshot): a desktop keyboard shortcut runs one of those, since a program on Wayland can't
//! catch keys while a game has focus. A plain `swarmplay` (the app grid's icon) sends `show` first:
//! one running, even hidden in the background, comes up instead of a second one starting. A Unix
//! socket in the runtime folder.
//! On Windows, a named pipe of this user's (other computers are refused).

#[cfg_attr(windows, allow(unused_imports))]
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
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GENERIC_WRITE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, OPEN_EXISTING, PIPE_ACCESS_INBOUND};
    use windows_sys::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, WaitNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT};

    /// `\\.\pipe\swarmplay-<user>`: one per user, as the runtime folder's socket is.
    pub fn name(user: &str) -> Vec<u16> {
        let user: String = user.chars().filter(|c| c.is_alphanumeric()).collect();
        format!(r"\\.\pipe\swarmplay-{user}").encode_utf16().chain([0]).collect()
    }

    /// The running SwarmPlay's end; waits a moment when it's between two clients.
    pub fn connect(name: &[u16]) -> io::Result<File> {
        for _ in 0..2 {
            let h = unsafe { CreateFileW(name.as_ptr(), GENERIC_WRITE, 0, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut()) };
            if h != INVALID_HANDLE_VALUE { return Ok(unsafe { File::from_raw_handle(h as _) }); }
            if unsafe { GetLastError() } != ERROR_PIPE_BUSY || unsafe { WaitNamedPipeW(name.as_ptr(), 500) } == 0 { break; }
        }
        Err(io::Error::last_os_error())
    }

    /// A new instance of the pipe for the next client. `first`: only when no other program has
    /// the name (FILE_FLAG_FIRST_PIPE_INSTANCE), so nothing else can sit in front of SwarmPlay's.
    pub fn create(name: &[u16], first: bool) -> Option<File> {
        let access = PIPE_ACCESS_INBOUND | if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { 0 };
        let h = unsafe { CreateNamedPipeW(name.as_ptr(), access, PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, PIPE_UNLIMITED_INSTANCES, 0, 512, 0, std::ptr::null()) };
        (h != INVALID_HANDLE_VALUE).then(|| unsafe { File::from_raw_handle(h as _) })
    }

    /// Waits for a client on `pipe`; false when none came (the instance is then useless). A client
    /// may have come, written and gone already (as `send` does): its text is still in the pipe.
    pub fn accept(pipe: &File) -> bool {
        use std::os::windows::io::AsRawHandle;
        let h = pipe.as_raw_handle() as _;
        unsafe { ConnectNamedPipe(h, std::ptr::null_mut()) != 0 || matches!(GetLastError(), ERROR_PIPE_CONNECTED | ERROR_NO_DATA) }
    }

    /// Serve the pipe from its first instance: each client's text (up to 256 bytes) to `handle`.
    pub fn serve(name: Vec<u16>, mut pipe: File, handle: impl Fn(String)) {
        use std::io::Read;
        loop {
            let connected = accept(&pipe);
            // The next instance before reading, so a client right behind this one finds it.
            let Some(next) = create(&name, false) else { return };
            if connected {
                let mut text = String::new();
                // A device's name is at most 128 bytes (Sunshine's limit).
                let _ = (&pipe).take(256).read_to_string(&mut text);
                handle(text.trim().to_string());
            }
            pipe = next;
        }
    }
}

#[cfg(windows)]
fn pipe_name() -> Vec<u16> {
    pipe::name(&std::env::var("USERNAME").unwrap_or_default())
}

/// Hand `command` to the running SwarmPlay. False: none is running.
#[cfg(windows)]
pub fn send(command: &str) -> bool {
    pipe::connect(&pipe_name()).and_then(|mut s| s.write_all(command.as_bytes())).is_ok()
}

/// Whether a SwarmPlay answers on the pipe (nothing is sent).
#[cfg(windows)]
pub fn running() -> bool {
    pipe::connect(&pipe_name()).is_ok()
}

/// Listen for commands; `handle` gets each one (on this thread: it posts to the UI).
#[cfg(windows)]
pub fn listen(handle: impl Fn(String) + Send + 'static) {
    let name = pipe_name();
    // Another SwarmPlay (or anything else) has the name: leave it be.
    let Some(first) = pipe::create(&name, true) else { return };
    std::thread::Builder::new().name("ipc".into()).spawn(move || {
        pipe::serve(name, first, |command| if known(&command) { handle(command) });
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

    /// On a name of its own, so a SwarmPlay running on this PC isn't disturbed.
    #[test]
    #[cfg(windows)]
    fn the_pipe_carries_commands_and_only_one_program_serves_it() {
        let name = pipe::name(&format!("test{}", std::process::id()));
        assert!(pipe::connect(&name).is_err(), "nothing serves it yet");
        let first = pipe::create(&name, true).expect("the first instance");
        assert!(pipe::create(&name, true).is_none(), "a second server is refused");
        let (tx, rx) = std::sync::mpsc::channel();
        let served = name.clone();
        std::thread::spawn(move || pipe::serve(served, first, move |text| { let _ = tx.send(text); }));
        for command in ["home", "remote-start iPhone de Ana"] {
            pipe::connect(&name).unwrap().write_all(command.as_bytes()).unwrap();
            assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap(), command);
        }
        // `running()` connects and sends nothing: an empty text, which no command matches.
        drop(pipe::connect(&name).unwrap());
        assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap(), "");
    }
}
