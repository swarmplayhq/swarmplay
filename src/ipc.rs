//! Commands to the SwarmPlay that's running, from `swarmplay --overlay` (and --home,
//! --screenshot): a desktop keyboard shortcut runs one of those, since a program on Wayland can't
//! catch keys while a game has focus. A plain `swarmplay` (the app grid's icon) sends `show` first:
//! one running, even hidden in the background, comes up instead of a second one starting. A Unix
//! socket in the runtime folder.

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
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

fn socket() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("swarmplay.sock")
}

/// Hand `command` to the running SwarmPlay. False: none is running.
pub fn send(command: &str) -> bool {
    UnixStream::connect(socket()).and_then(|mut s| s.write_all(command.as_bytes())).is_ok()
}

/// Whether a SwarmPlay answers on the socket (nothing is sent).
pub fn running() -> bool {
    UnixStream::connect(socket()).is_ok()
}

/// Listen for commands; `handle` gets each one (on this thread: it posts to the UI).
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
