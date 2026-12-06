//! The Unix extensions the launcher uses, under one name on both systems. On Unix these are std's
//! own (`crate::sys::fs` is `std::os::unix::fs`), so nothing changes there. On Windows they are
//! stand-ins: what Windows has an answer for answers the same way (the read-only bit as a mode, a
//! new process group, reading at an offset), and what it has none for says so (links can't be made,
//! no owner id, no device or inode numbers: 0). Code that depends on those for safety (the
//! installer) is Unix-only until its Windows side exists (docs/WINDOWS.md). Hard links are
//! counted for real on both (`fs::link_count`).

#[cfg(unix)]
pub use std::os::unix::{ffi, process};

#[cfg(unix)]
pub mod fs {
    pub use std::os::unix::fs::*;

    /// How many names (hard links) the file has: its metadata says, on Unix.
    pub fn link_count(meta: &std::fs::Metadata, _path: &std::path::Path) -> std::io::Result<u64> {
        Ok(meta.nlink())
    }
}

#[cfg(windows)]
#[allow(dead_code)]
pub mod fs {
    use std::io;
    use std::path::Path;

    /// Windows makes links only for administrators or in developer mode: never relied on.
    pub fn symlink<P: AsRef<Path>, Q: AsRef<Path>>(_original: P, _link: Q) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "links aren't made on Windows"))
    }

    /// How many names (hard links) the file has. Windows' metadata doesn't carry it: the file
    /// itself is asked (opened without access rights, and a link is never followed).
    pub fn link_count(_meta: &std::fs::Metadata, path: &Path) -> io::Result<u64> {
        use std::os::windows::fs::OpenOptionsExt;
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT};
        let file = std::fs::OpenOptions::new().access_mode(0).custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).open(path)?;
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) } == 0 { return Err(io::Error::last_os_error()); }
        Ok(info.nNumberOfLinks as u64)
    }

    const DIR: u32 = 0o040000;
    const FILE: u32 = 0o100000;
    const LINK: u32 = 0o120000;

    /// A Unix mode from the read-only bit: everything is readable and runnable, writable unless
    /// read-only.
    fn mode_of(readonly: bool) -> u32 { if readonly { 0o555 } else { 0o755 } }

    pub trait PermissionsExt {
        fn mode(&self) -> u32;
        fn set_mode(&mut self, mode: u32);
        fn from_mode(mode: u32) -> Self;
    }

    impl PermissionsExt for std::fs::Permissions {
        fn mode(&self) -> u32 { mode_of(self.readonly()) }
        fn set_mode(&mut self, mode: u32) { self.set_readonly(mode & 0o222 == 0) }
        /// Permissions can only come from a file on Windows: any writable one, then the bit set.
        fn from_mode(mode: u32) -> Self {
            let mut p = std::fs::metadata(std::env::temp_dir()).map(|m| m.permissions())
                .or_else(|_| std::env::current_exe().and_then(std::fs::metadata).map(|m| m.permissions()))
                .expect("a file to take permissions from");
            p.set_readonly(mode & 0o222 == 0);
            p
        }
    }

    pub trait MetadataExt {
        fn mode(&self) -> u32;
        fn uid(&self) -> u32;
        fn dev(&self) -> u64;
        fn ino(&self) -> u64;
        fn size(&self) -> u64;
        fn blocks(&self) -> u64;
        fn mtime(&self) -> i64;
        fn mtime_nsec(&self) -> i64;
        fn ctime(&self) -> i64;
        fn ctime_nsec(&self) -> i64;
    }

    impl MetadataExt for std::fs::Metadata {
        fn mode(&self) -> u32 {
            let kind = if self.is_symlink() { LINK } else if self.is_dir() { DIR } else { FILE };
            kind | mode_of(self.permissions().readonly())
        }
        fn uid(&self) -> u32 { 0 }
        fn dev(&self) -> u64 { 0 }
        fn ino(&self) -> u64 { 0 }
        // No `nlink`: Windows' metadata can't tell, and a stand-in would pass hard links where
        // they're refused. `link_count` asks the file.
        fn size(&self) -> u64 { self.len() }
        fn blocks(&self) -> u64 { self.len().div_ceil(512) }
        fn mtime(&self) -> i64 {
            self.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64)
        }
        fn mtime_nsec(&self) -> i64 {
            self.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.subsec_nanos() as i64)
        }
        /// Windows keeps no "status changed" time: the last change stands in.
        fn ctime(&self) -> i64 { self.mtime() }
        fn ctime_nsec(&self) -> i64 { self.mtime_nsec() }
    }

    pub trait FileExt {
        fn read_at(&self, buf: &mut [u8], offset: u64) -> io::Result<usize>;
        fn read_exact_at(&self, mut buf: &mut [u8], mut offset: u64) -> io::Result<()> {
            while !buf.is_empty() {
                match self.read_at(buf, offset) {
                    Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "failed to fill whole buffer")),
                    Ok(n) => { buf = &mut buf[n..]; offset += n as u64; }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(e),
                }
            }
            Ok(())
        }
    }

    impl FileExt for std::fs::File {
        fn read_at(&self, buf: &mut [u8], offset: u64) -> io::Result<usize> {
            std::os::windows::fs::FileExt::seek_read(self, buf, offset)
        }
    }
}

#[cfg(windows)]
#[allow(dead_code)]
pub mod ffi {
    use std::ffi::OsStr;

    pub trait OsStrExt {
        fn as_bytes(&self) -> &[u8];
        fn from_bytes(bytes: &[u8]) -> &Self;
    }

    impl OsStrExt for OsStr {
        fn as_bytes(&self) -> &[u8] { self.as_encoded_bytes() }
        /// Names are UTF-8 on Windows; anything else becomes an empty name, which nothing opens.
        fn from_bytes(bytes: &[u8]) -> &Self {
            std::str::from_utf8(bytes).map_or(OsStr::new(""), OsStr::new)
        }
    }
}

#[cfg(windows)]
#[allow(dead_code)]
pub mod process {
    use std::process::Command;

    pub trait CommandExt {
        fn process_group(&mut self, pgroup: i32) -> &mut Command;
        fn exec(&mut self) -> std::io::Error;
    }

    impl CommandExt for Command {
        /// Its own process group, as on Unix: Ctrl+C in a console doesn't reach the game.
        fn process_group(&mut self, _pgroup: i32) -> &mut Command {
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            std::os::windows::process::CommandExt::creation_flags(self, CREATE_NEW_PROCESS_GROUP)
        }
        /// Windows can't replace a running program: the new one starts and this one ends.
        fn exec(&mut self) -> std::io::Error {
            match self.spawn() {
                Ok(_) => std::process::exit(0),
                Err(e) => e,
            }
        }
    }

    pub trait ExitStatusExt {
        fn signal(&self) -> Option<i32>;
        fn from_raw(raw: i32) -> Self;
    }

    impl ExitStatusExt for std::process::ExitStatus {
        fn signal(&self) -> Option<i32> { None }
        /// A Unix wait status (the code in its second byte) as Windows' exit code.
        fn from_raw(raw: i32) -> Self { std::os::windows::process::ExitStatusExt::from_raw((raw >> 8) as u32) }
    }
}

/// `libc` as the launcher calls it: the crate itself on Unix. On Windows, what the C library there
/// has, and stand-ins for the few POSIX calls the shared code makes (no owner ids, free space from
/// Windows, local time, ending a process). Linux-only modules don't use this; they're gated.
#[cfg(unix)]
pub use ::libc;

#[cfg(windows)]
#[allow(dead_code)]
#[allow(non_camel_case_types, clippy::missing_safety_doc)]
pub mod libc {
    pub use ::libc::*;

    pub type uid_t = u32;
    pub type pid_t = i32;

    /// Windows has no user ids: everything is the current user's, as Unix's check expects.
    pub unsafe fn geteuid() -> uid_t { 0 }
    pub unsafe fn getuid() -> uid_t { 0 }

    /// `access`'s mode for "can write" (the C library's own value).
    pub const W_OK: c_int = 2;

    /// Unix's `tm`, with the offset from UTC Windows' own leaves out.
    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct tm {
        pub tm_sec: c_int, pub tm_min: c_int, pub tm_hour: c_int, pub tm_mday: c_int, pub tm_mon: c_int,
        pub tm_year: c_int, pub tm_wday: c_int, pub tm_yday: c_int, pub tm_isdst: c_int,
        pub tm_gmtoff: c_long,
    }

    /// Days since 1970-01-01 of a calendar date (proleptic Gregorian).
    fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
        era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
    }

    pub unsafe fn localtime_r(time: *const time_t, result: *mut tm) -> *mut tm {
        let mut w: ::libc::tm = std::mem::zeroed();
        if localtime_s(&mut w, time) != 0 { return std::ptr::null_mut(); }
        let as_utc = days_from_civil(w.tm_year as i64 + 1900, w.tm_mon as i64 + 1, w.tm_mday as i64) * 86_400
            + (w.tm_hour * 3600 + w.tm_min * 60 + w.tm_sec) as i64;
        result.write(tm {
            tm_sec: w.tm_sec, tm_min: w.tm_min, tm_hour: w.tm_hour, tm_mday: w.tm_mday, tm_mon: w.tm_mon,
            tm_year: w.tm_year, tm_wday: w.tm_wday, tm_yday: w.tm_yday, tm_isdst: w.tm_isdst,
            tm_gmtoff: (as_utc - *time as i64) as c_long,
        });
        result
    }

    /// File types as Unix numbers them (the C library's are another type, and lack links).
    pub type mode_t = u32;
    pub const S_IFMT: mode_t = 0o170000;
    pub const S_IFDIR: mode_t = 0o040000;
    pub const S_IFREG: mode_t = 0o100000;
    pub const S_IFLNK: mode_t = 0o120000;

    /// The fields the launcher reads, in bytes (the block size is 1).
    #[derive(Clone, Copy)]
    pub struct statvfs {
        pub f_bsize: u64,
        pub f_frsize: u64,
        pub f_blocks: u64,
        pub f_bfree: u64,
        pub f_bavail: u64,
    }

    pub unsafe fn statvfs(path: *const c_char, buf: *mut statvfs) -> c_int {
        use std::os::windows::ffi::OsStrExt;
        let Ok(path) = std::ffi::CStr::from_ptr(path).to_str() else { return -1 };
        let wide: Vec<u16> = std::ffi::OsStr::new(path).encode_wide().chain([0]).collect();
        let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
        if windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, &mut total, &mut free) == 0 { return -1; }
        buf.write(statvfs { f_bsize: 1, f_frsize: 1, f_blocks: total, f_bfree: free, f_bavail: avail });
        0
    }

    pub const SIGKILL: c_int = 9;
    pub const SIGHUP: c_int = 1;
    pub const SIGSTOP: c_int = 19;
    pub const SIGCONT: c_int = 18;

    /// Ending a process (SIGTERM, SIGKILL, SIGINT: Windows has one way, at once); 0 asks whether
    /// it's there. Others (stop, continue) aren't on Windows. A negative id (a group) ends its leader.
    pub unsafe fn kill(pid: pid_t, sig: c_int) -> c_int {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE};
        let ending = matches!(sig, SIGTERM | SIGKILL | SIGINT);
        if !ending && sig != 0 { return -1; }
        let access = if ending { PROCESS_TERMINATE } else { PROCESS_QUERY_LIMITED_INFORMATION };
        let handle = OpenProcess(access, 0, pid.unsigned_abs());
        if handle.is_null() { return -1; }
        let ok = !ending || TerminateProcess(handle, 1) != 0;
        CloseHandle(handle);
        if ok { 0 } else { -1 }
    }

    pub unsafe fn killpg(pgrp: pid_t, sig: c_int) -> c_int { kill(pgrp, sig) }

    pub const _SC_CLK_TCK: c_int = 2;
    pub unsafe fn sysconf(name: c_int) -> c_long { if name == _SC_CLK_TCK { 100 } else { -1 } }
}
