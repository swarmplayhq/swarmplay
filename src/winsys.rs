//! What Windows has where Linux has /proc, process groups, X11 windows and mount points: the
//! processes running (Toolhelp), a game's whole process tree (a Job Object: everything it starts
//! stays in it, and it ends in one call), its windows, the drives (by letter, with their volume's
//! serial number standing in for a filesystem's UUID), and directory junctions for the emulators'
//! `current` folders (Windows makes links only for administrators; junctions need nothing).

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM};

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain([0]).collect()
}

fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    OsString::from_wide(&buf[..end]).to_string_lossy().into_owned()
}

/// A path as Windows' own programs take it: without the `\\?\` that canonicalize puts in front.
pub fn plain(path: &Path) -> PathBuf {
    let s = path.as_os_str().to_string_lossy();
    match s.strip_prefix(r"\\?\UNC\") {
        Some(rest) => PathBuf::from(format!(r"\\{rest}")),
        None => PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s)),
    }
}

// ------------------------------------------------------------------ processes

/// A running process, as Toolhelp lists it.
#[derive(Clone, Debug)]
pub struct Proc {
    pub pid: u32,
    pub parent: u32,
    /// Its program's file name, lower-case ("setup.tmp", "kyty_emulator.exe").
    pub exe: String,
    /// When it started (Windows' 100 ns steps since 1601), 0 when Windows won't say.
    pub created: u64,
}

/// Every process running now.
pub fn processes() -> Vec<Proc> {
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    let mut out = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE { return out; }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut e) != 0;
        while ok {
            out.push(Proc { pid: e.th32ProcessID, parent: e.th32ParentProcessID, exe: from_wide(&e.szExeFile).to_ascii_lowercase(), created: created(e.th32ProcessID) });
            ok = Process32NextW(snap, &mut e) != 0;
        }
        CloseHandle(snap);
    }
    out
}

/// When process `pid` started (100 ns steps since 1601), 0 when Windows won't say.
fn created(pid: u32) -> u64 {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetProcessTimes, PROCESS_QUERY_LIMITED_INFORMATION};
    let Some(h) = Opened::new(pid, PROCESS_QUERY_LIMITED_INFORMATION) else { return 0 };
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut start, mut end, mut kernel, mut user) = (zero, zero, zero, zero);
    if unsafe { GetProcessTimes(h.0, &mut start, &mut end, &mut kernel, &mut user) } == 0 { return 0; }
    ((start.dwHighDateTime as u64) << 32) | start.dwLowDateTime as u64
}

/// A handle to process `pid` with `access`, closed when dropped.
struct Opened(HANDLE);

impl Opened {
    fn new(pid: u32, access: u32) -> Option<Opened> {
        let h = unsafe { windows_sys::Win32::System::Threading::OpenProcess(access, 0, pid) };
        (!h.is_null()).then_some(Opened(h))
    }
}

impl Drop for Opened {
    fn drop(&mut self) { unsafe { CloseHandle(self.0); } }
}

/// The process is still running.
pub fn alive(pid: u32) -> bool {
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    const STILL_ACTIVE: u32 = 259;
    let Some(h) = Opened::new(pid, PROCESS_QUERY_LIMITED_INFORMATION) else { return false };
    let mut code = 0u32;
    unsafe { GetExitCodeProcess(h.0, &mut code) != 0 && code == STILL_ACTIVE }
}

/// End process `pid` at once.
pub fn kill(pid: u32) -> bool {
    use windows_sys::Win32::System::Threading::{TerminateProcess, PROCESS_TERMINATE};
    Opened::new(pid, PROCESS_TERMINATE).is_some_and(|h| unsafe { TerminateProcess(h.0, 1) } != 0)
}

// ------------------------------------------------------------------ job objects

/// A process tree: a game or installer and everything it starts (new processes join their
/// parent's job). Ending the job ends them all, the way a process group is signalled on Linux.
/// Dropping it leaves its processes running.
pub struct Job(HANDLE);

// The handle is only a kernel object's number: any thread can use it.
unsafe impl Send for Job {}

impl Job {
    pub fn new() -> io::Result<Job> {
        let h = unsafe { windows_sys::Win32::System::JobObjects::CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if h.is_null() { Err(io::Error::last_os_error()) } else { Ok(Job(h)) }
    }

    /// Put a process (just started) into the job.
    pub fn assign(&self, child: &std::process::Child) -> io::Result<()> {
        let ok = unsafe { windows_sys::Win32::System::JobObjects::AssignProcessToJobObject(self.0, child.as_raw_handle() as HANDLE) };
        if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }

    /// The processes in the job that are still running.
    pub fn pids(&self) -> Vec<u32> {
        use windows_sys::Win32::System::JobObjects::{JobObjectBasicProcessIdList, QueryInformationJobObject, JOBOBJECT_BASIC_PROCESS_ID_LIST};
        // Room for the list's header and 1024 ids (pointer-sized), in pointer-aligned memory.
        const ROOM: usize = 1024;
        let mut buf = vec![0usize; ROOM + std::mem::size_of::<JOBOBJECT_BASIC_PROCESS_ID_LIST>() / std::mem::size_of::<usize>()];
        let len = (buf.len() * std::mem::size_of::<usize>()) as u32;
        let ok = unsafe { QueryInformationJobObject(self.0, JobObjectBasicProcessIdList, buf.as_mut_ptr().cast(), len, std::ptr::null_mut()) };
        if ok == 0 { return Vec::new(); }
        let list = buf.as_ptr() as *const JOBOBJECT_BASIC_PROCESS_ID_LIST;
        let ids = unsafe {
            let listed = ((*list).NumberOfProcessIdsInList as usize).min(ROOM);
            std::slice::from_raw_parts(std::ptr::addr_of!((*list).ProcessIdList) as *const usize, listed)
        };
        ids.iter().map(|p| *p as u32).filter(|p| alive(*p)).collect()
    }

    /// End every process in the job.
    pub fn terminate(&self) -> bool {
        unsafe { windows_sys::Win32::System::JobObjects::TerminateJobObject(self.0, 1) != 0 }
    }
}

impl Drop for Job {
    fn drop(&mut self) { unsafe { CloseHandle(self.0); } }
}

/// The games the launcher started, each with its job, by the pid it started: what a process group
/// is on Linux (sessions.rs asks for a group's members by its leader's pid).
static GROUPS: Mutex<Option<HashMap<u32, Job>>> = Mutex::new(None);

/// Start `command` in a job of its own: suspended until it's in the job, so nothing it starts
/// (setup.exe's setup.tmp, a stub that starts the real game) can begin outside it. `flags` are its
/// other creation flags. Returns the job too, or None if it couldn't have one (the launcher itself
/// runs in a job that allows none): then it runs as a process alone.
pub fn start(command: &mut std::process::Command, flags: u32) -> io::Result<(std::process::Child, Option<Job>)> {
    use std::os::windows::process::CommandExt;
    const CREATE_SUSPENDED: u32 = 0x0000_0004;
    let mut child = command.creation_flags(flags | CREATE_SUSPENDED).spawn()?;
    let job = Job::new().ok().filter(|job| job.assign(&child).is_ok());
    if let Err(e) = resume(child.id()) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(e);
    }
    Ok((child, job))
}

/// Let a process started suspended run: each of its threads resumed (it has one then).
fn resume(pid: u32) -> io::Result<()> {
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32};
    use windows_sys::Win32::System::Threading::{OpenThread, ResumeThread, THREAD_SUSPEND_RESUME};
    let mut resumed = 0;
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snap == INVALID_HANDLE_VALUE { return Err(io::Error::last_os_error()); }
        let mut e: THREADENTRY32 = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
        let mut ok = Thread32First(snap, &mut e) != 0;
        while ok {
            if e.th32OwnerProcessID == pid {
                let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, e.th32ThreadID);
                if !thread.is_null() {
                    if ResumeThread(thread) != u32::MAX { resumed += 1; }
                    CloseHandle(thread);
                }
            }
            ok = Thread32Next(snap, &mut e) != 0;
        }
        CloseHandle(snap);
    }
    if resumed > 0 { Ok(()) } else { Err(io::Error::other("the program started but couldn't be let run")) }
}

/// Start a game as a group led by its pid (see `start`): its process tree ends as one.
pub fn start_group(command: &mut std::process::Command, flags: u32) -> io::Result<std::process::Child> {
    let (child, job) = start(command, flags)?;
    if let Some(job) = job {
        GROUPS.lock().unwrap().get_or_insert_with(HashMap::new).insert(child.id(), job);
    }
    Ok(child)
}

/// The processes `pid` started, and theirs, from one look at what runs (`all`): what's left of an
/// installer outside its job (one Windows elevated, or with no job at all). Windows keeps a dead
/// parent's id in its children, and ids are used again: a process counts only if it started after
/// the parent it names (an older one's parent was another process of that id). Processes Windows
/// won't give a start time for aren't counted.
pub fn descendants(pid: u32, all: &[Proc]) -> Vec<u32> {
    let started = |pid: u32| all.iter().find(|p| p.pid == pid).map_or(0, |p| p.created);
    let mut found = vec![(pid, started(pid))];
    if found[0].1 == 0 { return Vec::new(); }
    let mut i = 0;
    while i < found.len() {
        let (parent, since) = found[i];
        let children: Vec<(u32, u64)> = all.iter()
            .filter(|p| p.parent == parent && p.pid != parent && p.created != 0 && p.created >= since && !found.iter().any(|(f, _)| *f == p.pid))
            .map(|p| (p.pid, p.created)).collect();
        found.extend(children);
        i += 1;
    }
    found.into_iter().skip(1).map(|(p, _)| p).collect()
}

/// The running processes of the group `leader` leads (none if it isn't a tracked group).
pub fn group_members(leader: u32) -> Vec<u32> {
    GROUPS.lock().unwrap().as_ref().and_then(|g| g.get(&leader)).map(Job::pids).unwrap_or_default()
}

/// The tracked group `pid` is in.
pub fn group_of(pid: u32) -> Option<u32> {
    let groups = GROUPS.lock().unwrap();
    groups.as_ref()?.iter().find(|(_, job)| job.pids().contains(&pid)).map(|(leader, _)| *leader)
}

/// End group `leader` (or the one process, if it isn't a tracked group).
pub fn end_group(leader: u32) {
    let ended = GROUPS.lock().unwrap().as_ref().and_then(|g| g.get(&leader)).map(Job::terminate);
    if ended != Some(true) { kill(leader); }
}

/// The group ended: its job goes.
pub fn forget_group(leader: u32) {
    if let Some(g) = GROUPS.lock().unwrap().as_mut() { g.remove(&leader); }
}

// ------------------------------------------------------------------ windows

/// The visible top-level windows of these processes, in Windows' order (front first).
pub fn windows_of(pids: &[u32]) -> Vec<HWND> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindow, GetWindowThreadProcessId, IsWindowVisible, GW_OWNER};
    struct Find<'a> { pids: &'a [u32], found: Vec<HWND> }
    unsafe extern "system" fn each(hwnd: HWND, data: LPARAM) -> i32 {
        let find = &mut *(data as *mut Find);
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if find.pids.contains(&pid) && IsWindowVisible(hwnd) != 0 && GetWindow(hwnd, GW_OWNER).is_null() {
            find.found.push(hwnd);
        }
        1
    }
    let mut find = Find { pids, found: Vec::new() };
    unsafe { EnumWindows(Some(each), &mut find as *mut Find as LPARAM); }
    find.found
}

/// Bring a window to the front (restored if it was minimised). Returns whether it is in front.
///
/// Windows lets only the program in front (or the one the user last typed into) take the front:
/// with a game there and the controller as the only input, a plain request fails. So the request
/// is made again with the launcher's input joined to the front window's thread, and if that isn't
/// enough, after a press of Alt (which counts as the user's input to this program).
pub fn activate(hwnd: HWND) -> bool {
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{keybd_event, KEYEVENTF_KEYUP, VK_MENU};
    use windows_sys::Win32::UI::WindowsAndMessaging::{BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE};
    unsafe {
        if IsIconic(hwnd) != 0 { ShowWindow(hwnd, SW_RESTORE); }
        let in_front = || GetForegroundWindow() == hwnd;
        if SetForegroundWindow(hwnd) != 0 && in_front() { return true; }
        let front = GetForegroundWindow();
        let (me, theirs) = (GetCurrentThreadId(), GetWindowThreadProcessId(front, std::ptr::null_mut()));
        let joined = theirs != 0 && theirs != me && AttachThreadInput(me, theirs, 1) != 0;
        BringWindowToTop(hwnd);
        SetForegroundWindow(hwnd);
        if joined { AttachThreadInput(me, theirs, 0); }
        if in_front() { return true; }
        // Last resort: the game in front may see a lone Alt press.
        keybd_event(VK_MENU as u8, 0, 0, 0);
        keybd_event(VK_MENU as u8, 0, KEYEVENTF_KEYUP, 0);
        SetForegroundWindow(hwnd);
        in_front()
    }
}

/// Ask a window to close, as its close button does.
pub fn close(hwnd: HWND) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
    unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0); }
}

/// The process whose window is in front (0: none).
pub fn foreground_pid() -> u32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut pid = 0u32;
    unsafe {
        let hwnd = GetForegroundWindow();
        if !hwnd.is_null() { GetWindowThreadProcessId(hwnd, &mut pid); }
    }
    pid
}

// ------------------------------------------------------------------ drives

/// A drive with a letter.
#[derive(Clone, Debug, PartialEq)]
pub struct Drive {
    /// "D:\".
    pub root: PathBuf,
    /// Its volume's name, "" when it has none.
    pub label: String,
    /// Its volume's serial number: the drive whatever letter it gets.
    pub serial: u32,
    pub removable: bool,
}

/// The volume (root folder, serial, name) `path` is on, or None if Windows can't tell.
fn volume(path: &Path) -> Option<(PathBuf, u32, String)> {
    use windows_sys::Win32::Storage::FileSystem::{GetVolumeInformationW, GetVolumePathNameW};
    let dir = path.ancestors().find(|p| p.exists())?;
    let mut root = [0u16; 1024];
    if unsafe { GetVolumePathNameW(wide(dir.as_os_str()).as_ptr(), root.as_mut_ptr(), root.len() as u32) } == 0 { return None; }
    let (mut name, mut serial) = ([0u16; 261], 0u32);
    let ok = unsafe { GetVolumeInformationW(root.as_ptr(), name.as_mut_ptr(), name.len() as u32, &mut serial, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), 0) };
    (ok != 0).then(|| (plain(Path::new(&from_wide(&root))), serial, from_wide(&name)))
}

/// The serial number of the volume `path` is on (0: unknown), what a device number is on Linux.
pub fn volume_id(path: &Path) -> u64 {
    volume(path).map_or(0, |(_, serial, _)| serial as u64)
}

/// The root folder of the volume `path` is on ("C:\"), or "" if Windows can't tell.
pub fn volume_root(path: &Path) -> PathBuf {
    volume(path).map(|(root, _, _)| root).unwrap_or_default()
}

/// The fixed and removable drives with a letter (not CD drives, network shares or empty card readers).
pub fn drives() -> Vec<Drive> {
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    const REMOVABLE: u32 = 2;
    const FIXED: u32 = 3;
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8).filter(|i| mask & (1 << i) != 0).filter_map(|i| {
        let root = PathBuf::from(format!("{}:\\", (b'A' + i) as char));
        let kind = unsafe { GetDriveTypeW(wide(root.as_os_str()).as_ptr()) };
        if kind != REMOVABLE && kind != FIXED { return None; }
        let (_, serial, label) = volume(&root)?;
        Some(Drive { root, label, serial, removable: kind == REMOVABLE })
    }).collect()
}

/// The drive Windows runs from ("C:\").
pub fn system_root() -> PathBuf {
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    PathBuf::from(format!("{}\\", drive.trim_end_matches('\\')))
}

// ------------------------------------------------------------------ junctions

/// Make `link` a junction to the folder `target` (an absolute path). Windows makes links only for
/// administrators; a junction is the folder link anyone can make, and programs follow it as the
/// folder itself. Removing it (`remove_dir`) leaves the folder.
pub fn junction(target: &Path, link: &Path) -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT};
    use windows_sys::Win32::System::IO::DeviceIoControl;
    const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
    const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
    let target = plain(&std::path::absolute(target)?);
    let substitute: Vec<u16> = OsStr::new(r"\??\").encode_wide().chain(target.as_os_str().encode_wide()).collect();
    let print: Vec<u16> = target.as_os_str().encode_wide().collect();
    // REPARSE_DATA_BUFFER for a mount point: tag, data length, reserved, then the names' offsets
    // and lengths (bytes) and both names, each ending in a 0.
    let (sub_bytes, print_bytes) = (substitute.len() * 2, print.len() * 2);
    let path_bytes = sub_bytes + 2 + print_bytes + 2;
    let data_len = 8 + path_bytes;
    let mut buf: Vec<u8> = Vec::with_capacity(8 + data_len);
    buf.extend(IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
    buf.extend((data_len as u16).to_le_bytes());
    buf.extend(0u16.to_le_bytes());
    buf.extend(0u16.to_le_bytes());
    buf.extend((sub_bytes as u16).to_le_bytes());
    buf.extend(((sub_bytes + 2) as u16).to_le_bytes());
    buf.extend((print_bytes as u16).to_le_bytes());
    for c in substitute.iter().chain([&0]).chain(print.iter()).chain([&0]) { buf.extend(c.to_le_bytes()); }
    std::fs::create_dir(link)?;
    let made = (|| {
        let dir = std::fs::OpenOptions::new().write(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS).open(link)?;
        let mut returned = 0u32;
        let ok = unsafe { DeviceIoControl(dir.as_raw_handle() as HANDLE, FSCTL_SET_REPARSE_POINT, buf.as_ptr().cast(), buf.len() as u32, std::ptr::null_mut(), 0, &mut returned, std::ptr::null_mut()) };
        if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    })();
    if made.is_err() { let _ = std::fs::remove_dir(link); }
    made
}

/// Point the junction `link` at `target` instead (made if it isn't there).
pub fn repoint(target: &Path, link: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(link) {
        Ok(m) if m.file_type().is_symlink() || m.is_dir() => std::fs::remove_dir(link)?,
        Ok(_) => std::fs::remove_file(link)?,
        Err(_) => {}
    }
    junction(target, link)
}

/// Copy the folder `from` into `to`, file by file, leaving whatever `to` already has (what
/// `cp -an` does). Links aren't followed. Returns whether everything was copied.
pub fn copy_missing(from: &Path, to: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(from) else { return false };
    if std::fs::create_dir_all(to).is_err() { return false; }
    let mut ok = true;
    for e in entries.flatten() {
        let (src, dst) = (e.path(), to.join(e.file_name()));
        match e.file_type() {
            Ok(t) if t.is_symlink() => {}
            Ok(t) if t.is_dir() => ok &= copy_missing(&src, &dst),
            Ok(t) if t.is_file() => if std::fs::symlink_metadata(&dst).is_err() { ok &= std::fs::copy(&src, &dst).is_ok(); },
            _ => {}
        }
    }
    ok
}

/// Start no console window for a console program (an emulator, its `--help`): its window is
/// its own, or none.
pub fn no_console(command: &mut std::process::Command) -> &mut std::process::Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW)
}

/// Its own process group and no console window: how games start (Ctrl+C in a console the launcher
/// was started from doesn't reach them). For `start`/`start_group`.
pub const DETACHED: u32 = 0x0000_0200 | 0x0800_0000;

/// "Error 740": the program asks for administrator rights, which a started program can't get
/// without Windows asking (the launcher doesn't start it elevated).
pub fn needs_admin(e: &io::Error) -> bool {
    e.raw_os_error() == Some(740)
}

/// "Error 1223": the person said No to Windows' administrator prompt (UAC).
pub fn declined(e: &io::Error) -> bool {
    e.raw_os_error() == Some(1223)
}

/// A program Windows started with administrator rights (after the person accepted its prompt).
/// It can't join a Job Object of ours nor be ended by us: it's waited on, nothing more.
pub struct Elevated(HANDLE);

unsafe impl Send for Elevated {}

impl Elevated {
    pub fn running(&self) -> bool {
        use windows_sys::Win32::Foundation::WAIT_TIMEOUT;
        use windows_sys::Win32::System::Threading::WaitForSingleObject;
        unsafe { WaitForSingleObject(self.0, 0) == WAIT_TIMEOUT }
    }
}

impl Drop for Elevated {
    fn drop(&mut self) { unsafe { CloseHandle(self.0); } }
}

/// Start `exe` with `params` (one command line string) in `dir` with the "runas" verb: Windows asks
/// the person for administrator rights, and the program runs with them. Err(1223) is a No.
pub fn start_elevated(exe: &Path, params: &str, dir: &Path) -> io::Result<Elevated> {
    use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let (verb, file, params, dir) = (wide(OsStr::new("runas")), wide(exe.as_os_str()), wide(OsStr::new(params)), wide(dir.as_os_str()));
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = params.as_ptr();
    info.lpDirectory = dir.as_ptr();
    info.nShow = SW_SHOWNORMAL;
    if unsafe { ShellExecuteExW(&mut info) } == 0 { return Err(io::Error::last_os_error()); }
    if info.hProcess.is_null() { return Err(io::Error::other("Windows gave no process to wait for")); }
    Ok(Elevated(info.hProcess))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn a_job_ends_a_whole_process_tree() {
        // cmd starts a second cmd that waits: both are in the job, and both end with it.
        let mut child = Command::new("cmd").args(["/c", "start", "/b", "cmd", "/c", "ping -n 30 127.0.0.1 >nul & ping -n 30 127.0.0.1 >nul"])
            .stdout(std::process::Stdio::null()).spawn().unwrap();
        let job = Job::new().unwrap();
        job.assign(&child).unwrap();
        let start = std::time::Instant::now();
        while job.pids().len() < 2 && start.elapsed().as_secs() < 10 { std::thread::sleep(std::time::Duration::from_millis(50)); }
        let pids = job.pids();
        assert!(pids.len() >= 2, "the child and what it started: {pids:?}");
        assert!(job.terminate());
        let _ = child.wait();
        let start = std::time::Instant::now();
        while pids.iter().any(|p| alive(*p)) && start.elapsed().as_secs() < 10 { std::thread::sleep(std::time::Duration::from_millis(50)); }
        assert!(pids.iter().all(|p| !alive(*p)), "every process of the tree ended");
        assert!(job.pids().is_empty());
    }

    #[test]
    fn a_program_runs_in_its_job_from_its_first_instruction() {
        // Started suspended, joined to its job, then let run: it runs to its end (its exit code).
        let (mut child, job) = start(Command::new("cmd").args(["/c", "exit 7"]).stdout(std::process::Stdio::null()), DETACHED).unwrap();
        assert!(job.is_some(), "it has a job");
        assert_eq!(child.wait().unwrap().code(), Some(7));
        // Something it starts is in the job with it.
        let (mut child, job) = start(Command::new("cmd").args(["/c", "ping -n 30 127.0.0.1 >nul"]).stdout(std::process::Stdio::null()), DETACHED).unwrap();
        let job = job.unwrap();
        let begun = std::time::Instant::now();
        while job.pids().len() < 2 && begun.elapsed().as_secs() < 10 { std::thread::sleep(std::time::Duration::from_millis(50)); }
        assert!(job.pids().len() >= 2, "cmd and its ping: {:?}", job.pids());
        assert!(job.terminate());
        let _ = child.wait();
    }

    #[test]
    fn what_a_process_started_is_found_by_its_parents() {
        let p = |pid, parent, created| Proc { pid, parent, exe: String::new(), created };
        // 15 names 10 as its parent but is older than 10: its parent was an earlier process with
        // that id. 16 started under 15, so isn't 10's either. 17: no start time, not counted.
        let all = [p(10, 1, 100), p(11, 10, 110), p(12, 11, 120), p(13, 1, 90), p(14, 12, 130), p(10, 10, 100),
            p(15, 10, 50), p(16, 15, 60), p(17, 10, 0)];
        let mut found = descendants(10, &all);
        found.sort();
        assert_eq!(found, vec![11, 12, 14]);
        assert!(descendants(99, &all).is_empty(), "a process not running has none");
    }

    #[test]
    fn this_process_is_listed_and_alive() {
        let me = std::process::id();
        assert!(processes().iter().any(|p| p.pid == me && p.exe.ends_with(".exe")));
        assert!(alive(me));
        assert!(!alive(u32::MAX - 3));
    }

    #[test]
    fn the_system_drive_is_listed() {
        let system = system_root();
        let all = drives();
        assert!(all.iter().any(|d| d.root == system && !d.removable && d.serial != 0), "{all:?}");
        assert_eq!(volume_root(&std::env::temp_dir()).to_string_lossy().len(), 3);
        assert_ne!(volume_id(&std::env::temp_dir()), 0);
        assert_eq!(plain(Path::new(r"\\?\C:\Games")), PathBuf::from(r"C:\Games"));
    }

    #[test]
    fn a_junction_is_followed_and_repointed() {
        let t = tempfile::tempdir().unwrap();
        let (a, b, link) = (t.path().join("a"), t.path().join("b"), t.path().join("current"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("which"), "a").unwrap();
        std::fs::write(b.join("which"), "b").unwrap();
        junction(&a, &link).unwrap();
        assert_eq!(std::fs::read_to_string(link.join("which")).unwrap(), "a");
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        repoint(&b, &link).unwrap();
        assert_eq!(std::fs::read_to_string(link.join("which")).unwrap(), "b");
        // Removing the folder that holds the junction leaves what it points to.
        std::fs::remove_dir_all(t.path().join("current")).unwrap();
        assert!(b.join("which").is_file());
    }

    #[test]
    fn copying_leaves_what_is_there() {
        let t = tempfile::tempdir().unwrap();
        let (from, to) = (t.path().join("from"), t.path().join("to"));
        std::fs::create_dir_all(from.join("sub")).unwrap();
        std::fs::write(from.join("a"), "new").unwrap();
        std::fs::write(from.join("sub/b"), "b").unwrap();
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(to.join("a"), "old").unwrap();
        assert!(copy_missing(&from, &to));
        assert_eq!(std::fs::read_to_string(to.join("a")).unwrap(), "old");
        assert_eq!(std::fs::read_to_string(to.join("sub/b")).unwrap(), "b");
    }
}
