//! The installer's filesystem calls on Windows, with Linux's guarantees (src/installer.rs):
//!
//! - Every name is opened relative to its folder's pinned handle (`NtCreateFile` with a root
//!   directory), one component at a time from the drive's root, so a folder swapped on the way
//!   can't send the installer elsewhere.
//! - No reparse point (symbolic link, junction, mount point, a cloud placeholder…) is ever
//!   followed: each open passes `FILE_OPEN_REPARSE_POINT` and `OBJ_DONT_REPARSE`, and a name that
//!   turns out to be one is refused (or, when deleting, removed itself, never what it points to).
//! - Files are created with `FILE_CREATE` (never over an existing one), folders are published by
//!   renaming with `ReplaceIfExists` off, and hard-linked sources are refused.
//! - Names Windows would read differently (streams, devices, trailing dots) never get here:
//!   `component` refuses them first.

use super::{component, Dir, FileId, Kind, Stamp, Stat, MAX_ENTRIES};
use anyhow::{bail, ensure, Context, Result};
use std::{
    ffi::c_void,
    fs::File,
    io,
    mem::{size_of, zeroed},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::{AsRawHandle, FromRawHandle}},
    path::{Component, Path, PathBuf, Prefix},
    ptr::{null, null_mut},
};
use windows_sys::Wdk::{
    Foundation::OBJECT_ATTRIBUTES,
    Storage::FileSystem::{NtCreateFile, NtSetInformationFile, FileRenameInformation, FILE_RENAME_INFORMATION, FILE_CREATE, FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_IF, FILE_OPEN_REPARSE_POINT, FILE_SYNCHRONOUS_IO_NONALERT},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, LocalFree, RtlNtStatusToDosError, ERROR_ACCESS_DENIED, ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED, ERROR_NO_MORE_FILES, HANDLE, OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE, UNICODE_STRING},
    Security::{
        Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT},
        EqualSid, GetSecurityDescriptorDacl, GetTokenInformation, TokenOwner, TokenUser, ACL, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION,
        PSECURITY_DESCRIPTOR, PSID, TOKEN_OWNER, TOKEN_QUERY, TOKEN_USER,
    },
    Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetDiskFreeSpaceW, GetFileInformationByHandle, GetFileInformationByHandleEx, GetFinalPathNameByHandleW, GetVolumeInformationByHandleW, GetVolumePathNameW,
        SetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_BASIC_INFO,
        FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE, FILE_DISPOSITION_FLAG_POSIX_SEMANTICS, FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_FULL_DIR_INFO, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_ID_INFO, FILE_LIST_DIRECTORY, FILE_NAME_NORMALIZED, FILE_READ_ATTRIBUTES,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_STANDARD_INFO, FILE_TRAVERSE, FILE_WRITE_ATTRIBUTES, FileBasicInfo, FileDispositionInfo, FileDispositionInfoEx,
        FileFullDirectoryInfo, FileFullDirectoryRestartInfo, FileIdInfo, FileStandardInfo, READ_CONTROL, SYNCHRONIZE, VOLUME_NAME_DOS, WRITE_DAC,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

/// What a folder handle may do: list it, go through it, read its attributes. Never more, so even
/// a folder this user may only read (`C:\Users`) opens on the way down.
const DIR_ACCESS: u32 = FILE_LIST_DIRECTORY | FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
/// Others may read, write and delete what the installer has open, as on Linux: the torrent engine
/// may still hold a download it seeds. Changes are caught by the stamps instead.
const SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
/// The volume keeps owners and permissions (NTFS, ReFS); FAT and exFAT don't.
const FILE_PERSISTENT_ACLS: u32 = 0x8;

fn wide(name: &[u8]) -> Result<Vec<u16>> {
    Ok(std::str::from_utf8(name).context("Non-UTF-8 name")?.encode_utf16().collect())
}

fn last_error() -> io::Error { io::Error::last_os_error() }

/// This process's user, as an SDDL SID string (`S-1-5-21-…`).
fn user_sid() -> io::Result<String> {
    let mut token: HANDLE = null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 { return Err(last_error()); }
    let result = (|| {
        let mut needed = 0u32;
        unsafe { GetTokenInformation(token, TokenUser, null_mut(), 0, &mut needed) };
        let mut buffer = vec![0u64; (needed as usize).div_ceil(8).max(1)];
        if unsafe { GetTokenInformation(token, TokenUser, buffer.as_mut_ptr() as *mut c_void, (buffer.len() * 8) as u32, &mut needed) } == 0 { return Err(last_error()); }
        // SAFETY: the buffer holds the TOKEN_USER asked for, with its SID inside.
        let sid = unsafe { (*(buffer.as_ptr() as *const TOKEN_USER)).User.Sid };
        let mut text: *mut u16 = null_mut();
        if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 { return Err(last_error()); }
        // SAFETY: a NUL-terminated string Windows allocated, freed right after.
        let len = (0..).take_while(|&i| unsafe { *text.add(i) } != 0).count();
        let sid = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) });
        unsafe { LocalFree(text as _) };
        Ok(sid)
    })();
    unsafe { CloseHandle(token) };
    result
}

/// A self-relative security descriptor, in an aligned buffer of our own.
fn descriptor(sddl: &str) -> io::Result<Vec<u64>> {
    let sddl: Vec<u16> = sddl.encode_utf16().chain([0]).collect();
    let (mut sd, mut len): (PSECURITY_DESCRIPTOR, u32) = (null_mut(), 0);
    if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SDDL_REVISION_1, &mut sd, &mut len) } == 0 { return Err(last_error()); }
    let mut out = vec![0u64; (len as usize).div_ceil(8)];
    // SAFETY: Windows allocated `len` bytes at `sd`; a self-relative descriptor holds only offsets.
    unsafe { std::ptr::copy_nonoverlapping(sd as *const u8, out.as_mut_ptr() as *mut u8, len as usize) };
    unsafe { LocalFree(sd as _) };
    Ok(out)
}

/// What the installer makes is private, as Linux's 0700 folders and 0600 files: only this user,
/// the system and administrators may open it, whatever the folder it is in allows (`D:\`'s own lets
/// every signed-in user change what's inside, so inheriting it would let another user rewrite an
/// installed program). Protected, so nothing is inherited from above; a folder's entries are
/// inherited by what is made in it.
struct Private { dir: Vec<u64>, file: Vec<u64> }

fn private() -> io::Result<&'static Private> {
    static PRIVATE: std::sync::OnceLock<Result<Private, i32>> = std::sync::OnceLock::new();
    let made = PRIVATE.get_or_init(|| {
        let make = || -> io::Result<Private> {
            let sid = user_sid()?;
            Ok(Private {
                dir: descriptor(&format!("D:P(A;OICI;FA;;;{sid})(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"))?,
                file: descriptor(&format!("D:P(A;;FA;;;{sid})(A;;FA;;;SY)(A;;FA;;;BA)"))?,
            })
        };
        make().map_err(|e| e.raw_os_error().unwrap_or(ERROR_INVALID_PARAMETER as i32))
    });
    made.as_ref().map_err(|&code| io::Error::from_raw_os_error(code))
}

/// Open `name`, one checked component (or nothing: the folder itself again), relative to the
/// folder `root`, never through a reparse point.
fn open_at(root: &File, name: &[u16], access: u32, disposition: u32, options: u32, share: u32) -> io::Result<File> {
    let bytes = u16::try_from(name.len() * 2).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let security = if disposition == FILE_OPEN { null() } else {
        let private = private()?;
        (if options & FILE_DIRECTORY_FILE != 0 { &private.dir } else { &private.file }).as_ptr() as *const c_void
    };
    let object = UNICODE_STRING { Length: bytes, MaximumLength: bytes, Buffer: name.as_ptr() as *mut u16 };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: root.as_raw_handle() as HANDLE,
        ObjectName: &object,
        // Case-insensitive, as every Windows program opens names.
        Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
        // Only what is made gets it; opening what is there keeps its own.
        SecurityDescriptor: security as _,
        SecurityQualityOfService: null(),
    };
    let mut handle: HANDLE = null_mut();
    // SAFETY: all-zero is a valid IO_STATUS_BLOCK.
    let mut status_block = unsafe { zeroed() };
    // SAFETY: every pointer is to a live local; the name outlives the call.
    let status = unsafe {
        NtCreateFile(&mut handle, access | SYNCHRONIZE, &attributes, &mut status_block, null(), FILE_ATTRIBUTE_NORMAL, share, disposition,
            options | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT, null(), 0)
    };
    if status < 0 { return Err(io::Error::from_raw_os_error(unsafe { RtlNtStatusToDosError(status) } as i32)); }
    // SAFETY: a new handle, owned by the File from here on.
    Ok(unsafe { File::from_raw_handle(handle as _) })
}

/// One of `GetFileInformationByHandleEx`'s fixed-size answers.
fn info<T>(file: &File, class: i32) -> io::Result<T> {
    // SAFETY: T is one of windows-sys's plain C structs, for which all-zero is valid.
    let mut value: T = unsafe { zeroed() };
    let ok = unsafe { GetFileInformationByHandleEx(file.as_raw_handle() as HANDLE, class, &mut value as *mut T as *mut c_void, size_of::<T>() as u32) };
    if ok == 0 { return Err(last_error()); }
    Ok(value)
}

fn attributes(file: &File) -> io::Result<u32> { Ok(info::<FILE_BASIC_INFO>(file, FileBasicInfo)?.FileAttributes) }

fn reparse(attributes: u32) -> bool { attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 }

impl Dir {
    pub(super) fn absolute(path: &Path, create: bool) -> Result<Self> {
        ensure!(path.is_absolute(), "Absolute path required");
        let unsafe_path = || anyhow::anyhow!("Unsafe filesystem path: {}", path.display());
        let mut parts = path.components();
        // A drive letter's own path; a share (`\\server\…`), a device or a volume GUID isn't one.
        let letter = match parts.next() {
            Some(Component::Prefix(p)) => match p.kind() { Prefix::Disk(l) | Prefix::VerbatimDisk(l) => l, _ => return Err(unsafe_path()) },
            _ => return Err(unsafe_path()),
        };
        ensure!(parts.next() == Some(Component::RootDir), unsafe_path());
        ensure!(letter.is_ascii_alphabetic(), unsafe_path());
        let root = format!(r"\\?\{}:\", letter as char);
        let file = std::fs::OpenOptions::new().access_mode(DIR_ACCESS).share_mode(SHARE_ALL)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).open(&root)
            .with_context(|| format!("Open {root}"))?;
        let mut dir = Self(file);
        for part in parts {
            let Component::Normal(name) = part else { return Err(unsafe_path()) };
            let name = name.to_str().ok_or_else(unsafe_path)?;
            dir = dir.child(name.as_bytes(), create)?;
        }
        Ok(dir)
    }
    pub(super) fn child(&self, name: &[u8], create: bool) -> Result<Self> {
        let name = wide(component(name)?.as_bytes())?;
        let disposition = if create { FILE_OPEN_IF } else { FILE_OPEN };
        let file = open_at(&self.0, &name, DIR_ACCESS, disposition, FILE_DIRECTORY_FILE, SHARE_ALL)
            .map_err(|e| anyhow::anyhow!("Open directory without following links: {e}"))?;
        // A junction or folder link opens as itself, never as its target: refused here.
        ensure!(!reparse(attributes(&file)?), "Open directory without following links: it is a link");
        Ok(Self(file))
    }
    pub(super) fn read(&self, path: &str) -> Result<File> {
        let (parent, name) = self.parent(path, false)?;
        let file = open_at(&parent.0, &wide(name.as_bytes())?, FILE_GENERIC_READ, FILE_OPEN, FILE_NON_DIRECTORY_FILE, SHARE_ALL)
            .map_err(|e| anyhow::anyhow!("Open source {path}: {e}"))?;
        super::regular(&file)?;
        Ok(file)
    }
    pub(super) fn new_file(&self, path: &str) -> Result<File> {
        let (parent, name) = self.parent(path, true)?;
        open_at(&parent.0, &wide(name.as_bytes())?, FILE_GENERIC_WRITE | FILE_READ_ATTRIBUTES, FILE_CREATE, FILE_NON_DIRECTORY_FILE, FILE_SHARE_READ | FILE_SHARE_DELETE)
            .map_err(|e| anyhow::anyhow!("Create private output {path}: {e}"))
    }
    /// Never reached: `Archive::entry` refuses links on Windows before anything is written.
    pub(super) fn symlink(&self, path: &str, _target: &str) -> Result<()> {
        bail!("Create symlink {path}: links aren't made on Windows")
    }
    pub(super) fn names(&self) -> Result<Vec<String>> {
        let mut names = Vec::new();
        // u64s: the entries are 8-byte aligned.
        let mut buffer = vec![0u64; 8 * 1024];
        let mut class = FileFullDirectoryRestartInfo;
        loop {
            let ok = unsafe { GetFileInformationByHandleEx(self.0.as_raw_handle() as HANDLE, class, buffer.as_mut_ptr() as *mut c_void, (buffer.len() * 8) as u32) };
            if ok == 0 {
                let error = last_error();
                if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) { break; }
                return Err(error.into());
            }
            class = FileFullDirectoryInfo;
            let bytes = buffer.as_ptr() as *const u8;
            let mut offset = 0usize;
            loop {
                ensure!(offset + size_of::<FILE_FULL_DIR_INFO>() <= buffer.len() * 8, "Folder listing out of bounds");
                // SAFETY: Windows filled the buffer with a chain of FILE_FULL_DIR_INFO entries,
                // each within it; read unaligned, as the name's length is in bytes.
                let entry = unsafe { std::ptr::read_unaligned(bytes.add(offset) as *const FILE_FULL_DIR_INFO) };
                let at = offset + std::mem::offset_of!(FILE_FULL_DIR_INFO, FileName);
                ensure!(at + entry.FileNameLength as usize <= buffer.len() * 8, "Folder listing out of bounds");
                let units: Vec<u16> = (0..entry.FileNameLength as usize / 2)
                    .map(|i| unsafe { std::ptr::read_unaligned(bytes.add(at + i * 2) as *const u16) }).collect();
                let name = String::from_utf16(&units).map_err(|_| anyhow::anyhow!("Non-UTF-8 filenames are unsupported"))?;
                if name != "." && name != ".." {
                    ensure!(names.len() < MAX_ENTRIES, "Too many source entries");
                    component(name.as_bytes())?;
                    names.push(name);
                }
                if entry.NextEntryOffset == 0 { break; }
                offset += entry.NextEntryOffset as usize;
            }
        }
        names.sort();
        Ok(names)
    }
    pub(super) fn metadata(&self, name: &str) -> Result<Stat> {
        let name = wide(component(name.as_bytes())?.as_bytes())?;
        let file = open_at(&self.0, &name, FILE_READ_ATTRIBUTES, FILE_OPEN, 0, SHARE_ALL)
            .map_err(|e| anyhow::anyhow!("Inspect source: {e}"))?;
        let attrs = attributes(&file)?;
        let kind = if reparse(attrs) { Kind::Other } else if attrs & FILE_ATTRIBUTE_DIRECTORY != 0 { Kind::Dir } else { Kind::File };
        let links = info::<FILE_STANDARD_INFO>(&file, FileStandardInfo)?.NumberOfLinks as u64;
        Ok(Stat { kind, links, id: file_id(&file)?, exec: false })
    }
    /// A new folder, never one already there.
    pub(super) fn make_dir(&self, name: &[u8]) -> Result<()> {
        let name = wide(component(name)?.as_bytes())?;
        open_at(&self.0, &name, FILE_READ_ATTRIBUTES, FILE_CREATE, FILE_DIRECTORY_FILE, SHARE_ALL)?;
        Ok(())
    }
    /// Move `name` to `new` in `to`; never over something already there.
    pub(super) fn rename(&self, name: &[u8], to: &Dir, new: &[u8]) -> Result<()> { self.rename_to(name, Some(to), new, false) }
    /// Rename `name` to `new` in this folder, replacing it (the records' own file only).
    pub(super) fn replace(&self, name: &[u8], new: &[u8]) -> Result<()> { self.rename_to(name, None, new, true) }

    fn rename_to(&self, name: &[u8], to: Option<&Dir>, new: &[u8], replace: bool) -> Result<()> {
        let name = wide(component(name)?.as_bytes())?;
        let new = wide(component(new)?.as_bytes())?;
        // The name itself is renamed, a link included, as Linux's rename does.
        let file = open_at(&self.0, &name, DELETE | FILE_READ_ATTRIBUTES, FILE_OPEN, 0, SHARE_ALL)?;
        let at = std::mem::offset_of!(FILE_RENAME_INFORMATION, FileName);
        let size = (at + new.len() * 2).max(size_of::<FILE_RENAME_INFORMATION>());
        let mut buffer = vec![0u64; size.div_ceil(8)];
        let info = buffer.as_mut_ptr() as *mut FILE_RENAME_INFORMATION;
        // SAFETY: the u64 buffer is aligned for the struct and holds it and the name after it.
        unsafe {
            (*info).Anonymous.ReplaceIfExists = replace;
            // Always a root folder, so the bare name is in it. Win32's SetFileInformationByHandle
            // would turn a name without one into a path under the current directory instead.
            (*info).RootDirectory = to.unwrap_or(self).0.as_raw_handle() as HANDLE;
            (*info).FileNameLength = (new.len() * 2) as u32;
            std::ptr::copy_nonoverlapping(new.as_ptr(), (buffer.as_mut_ptr() as *mut u8).add(at) as *mut u16, new.len());
        }
        // SAFETY: all-zero is a valid IO_STATUS_BLOCK; the buffer outlives the call.
        let mut status_block = unsafe { zeroed() };
        let status = unsafe { NtSetInformationFile(file.as_raw_handle() as HANDLE, &mut status_block, buffer.as_ptr() as *const c_void, size as u32, FileRenameInformation) };
        if status < 0 { return Err(io::Error::from_raw_os_error(unsafe { RtlNtStatusToDosError(status) } as i32).into()); }
        Ok(())
    }
    /// Remove an empty folder, or a file or link (a link is removed, never followed).
    pub(super) fn remove(&self, name: &[u8], dir: bool) -> Result<()> {
        let name = wide(component(name)?.as_bytes())?;
        let file = open_at(&self.0, &name, DELETE | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES, FILE_OPEN, if dir { FILE_DIRECTORY_FILE } else { 0 }, SHARE_ALL)?;
        let handle = file.as_raw_handle() as HANDLE;
        // POSIX semantics: gone at once, even while another program holds it open (a scanner).
        let posix = FILE_DISPOSITION_INFO_EX { Flags: FILE_DISPOSITION_FLAG_DELETE | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE };
        if unsafe { SetFileInformationByHandle(handle, FileDispositionInfoEx, &posix as *const _ as *const c_void, size_of::<FILE_DISPOSITION_INFO_EX>() as u32) } != 0 { return Ok(()); }
        let error = last_error();
        // FAT and exFAT (and older Windows) have no POSIX deletes: the classic one, the
        // read-only flag cleared first if it's set.
        let unsupported = [ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED, ERROR_INVALID_FUNCTION, ERROR_ACCESS_DENIED].map(|e| e as i32);
        ensure!(error.raw_os_error().is_some_and(|e| unsupported.contains(&e)), "{error}");
        let mut basic = info::<FILE_BASIC_INFO>(&file, FileBasicInfo)?;
        if basic.FileAttributes & FILE_ATTRIBUTE_READONLY != 0 {
            basic.FileAttributes &= !FILE_ATTRIBUTE_READONLY;
            if basic.FileAttributes == 0 { basic.FileAttributes = FILE_ATTRIBUTE_NORMAL; }
            unsafe { SetFileInformationByHandle(handle, FileBasicInfo, &basic as *const _ as *const c_void, size_of::<FILE_BASIC_INFO>() as u32) };
        }
        let classic = FILE_DISPOSITION_INFO { DeleteFile: true };
        let ok = unsafe { SetFileInformationByHandle(handle, FileDispositionInfo, &classic as *const _ as *const c_void, size_of::<FILE_DISPOSITION_INFO>() as u32) };
        ensure!(ok != 0, "{}", last_error());
        Ok(())
    }
    /// Bytes free for this user, and the size of a cluster (an exFAT drive's can be 128 KiB).
    pub(super) fn free(&self) -> Result<(u64, u64)> {
        let path: Vec<u16> = self.real_path()?.as_os_str().encode_wide().chain([0]).collect();
        let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
        ensure!(unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut avail, &mut total, &mut free) } != 0, "{}", last_error());
        let mut root = vec![0u16; path.len() + 1];
        let mut cluster = 4096u64;
        if unsafe { GetVolumePathNameW(path.as_ptr(), root.as_mut_ptr(), root.len() as u32) } != 0 {
            let (mut sectors, mut bytes, mut free_clusters, mut clusters) = (0u32, 0u32, 0u32, 0u32);
            if unsafe { GetDiskFreeSpaceW(root.as_ptr(), &mut sectors, &mut bytes, &mut free_clusters, &mut clusters) } != 0 {
                cluster = (sectors as u64 * bytes as u64).max(512);
            }
        }
        Ok((avail, cluster))
    }
    /// Where the folder really is (`\\?\D:\…`), from its handle.
    pub(super) fn real_path(&self) -> Result<PathBuf> {
        let mut buffer = vec![0u16; 512];
        loop {
            let n = unsafe { GetFinalPathNameByHandleW(self.0.as_raw_handle() as HANDLE, buffer.as_mut_ptr(), buffer.len() as u32, FILE_NAME_NORMALIZED | VOLUME_NAME_DOS) } as usize;
            ensure!(n > 0, "Locate folder: {}", last_error());
            if n < buffer.len() {
                buffer.truncate(n);
                return Ok(PathBuf::from(String::from_utf16(&buffer).context("Non-UTF-16 folder path")?));
            }
            buffer.resize(n + 1, 0);
        }
    }
    /// Where the folder is (for the PKG extractor, which Windows doesn't run).
    pub(super) fn fd_path(&self) -> Result<PathBuf> { self.real_path() }
    /// A path naming `name` in this folder, for unrar, which opens the next volumes by name: the
    /// pinned folder's own path, as its handle says. Outside the pinned-handle guarantee (Linux's
    /// `/proc/self/fd/N/name` at least pins the folder): swapping a volume or a folder on the way
    /// after inspection takes write access to the user's own download, whose owner could rewrite
    /// the archive itself; the extracted names and sizes are still checked.
    pub(super) fn path_of(&self, name: &str) -> Result<String> {
        component(name.as_bytes())?;
        Ok(self.real_path()?.join(name).to_str().context("Non-UTF-8 path")?.to_string())
    }
    /// Whether this user owns the folder: its owner is this user (or the owner this user's new
    /// files get, the Administrators group when SwarmPlay runs as administrator). A drive with no
    /// owners at all (FAT, exFAT) has nothing to tell: anyone may write there, as Linux shows such
    /// a drive as its user's own.
    pub(super) fn owned(&self) -> Result<bool> {
        if !self.acls() { return Ok(true); }
        let file = open_at(&self.0, &[], READ_CONTROL, FILE_OPEN, 0, SHARE_ALL)?;
        let (mut owner, mut descriptor): (PSID, PSECURITY_DESCRIPTOR) = (null_mut(), null_mut());
        let error = unsafe { GetSecurityInfo(file.as_raw_handle() as HANDLE, SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION, &mut owner, null_mut(), null_mut(), null_mut(), &mut descriptor) };
        ensure!(error == 0, "Read the folder's owner: {}", io::Error::from_raw_os_error(error as i32));
        let result = (|| -> Result<bool> {
            ensure!(!owner.is_null(), "The folder has no owner");
            let mut token: HANDLE = null_mut();
            ensure!(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } != 0, "{}", last_error());
            let token_info = |class| -> Result<Vec<u64>> {
                let mut needed = 0u32;
                unsafe { GetTokenInformation(token, class, null_mut(), 0, &mut needed) };
                let mut buffer = vec![0u64; (needed as usize).div_ceil(8).max(1)];
                ensure!(unsafe { GetTokenInformation(token, class, buffer.as_mut_ptr() as *mut c_void, (buffer.len() * 8) as u32, &mut needed) } != 0, "{}", last_error());
                Ok(buffer)
            };
            let mine = (|| -> Result<bool> {
                let user = token_info(TokenUser)?;
                let default_owner = token_info(TokenOwner)?;
                // SAFETY: each buffer holds the struct its class asked for, with the SID inside.
                let user = unsafe { (*(user.as_ptr() as *const TOKEN_USER)).User.Sid };
                let default_owner = unsafe { (*(default_owner.as_ptr() as *const TOKEN_OWNER)).Owner };
                Ok(unsafe { EqualSid(owner, user) } != 0 || unsafe { EqualSid(owner, default_owner) } != 0)
            })();
            unsafe { CloseHandle(token) };
            mine
        })();
        unsafe { LocalFree(descriptor as _) };
        result
    }
    /// Whether the volume keeps owners and permissions (NTFS, ReFS: yes; FAT, exFAT: no).
    fn acls(&self) -> bool {
        let mut flags = 0u32;
        let known = unsafe { GetVolumeInformationByHandleW(self.0.as_raw_handle() as HANDLE, null_mut(), 0, null_mut(), null_mut(), &mut flags, null_mut(), 0) } != 0;
        !known || flags & FILE_PERSISTENT_ACLS != 0
    }
    /// Only this user (and the system and administrators) may open it, as Linux's 0700; what is in
    /// it inherits that. A drive without permissions (FAT, exFAT) has nothing to set.
    pub(super) fn make_private(&self) -> Result<()> {
        if !self.acls() { return Ok(()); }
        let private = private()?;
        let (mut present, mut defaulted, mut dacl): (i32, i32, *mut ACL) = (0, 0, null_mut());
        // SAFETY: a valid self-relative descriptor of our own; the DACL points into it.
        ensure!(unsafe { GetSecurityDescriptorDacl(private.dir.as_ptr() as PSECURITY_DESCRIPTOR, &mut present, &mut dacl, &mut defaulted) } != 0 && present != 0, "{}", last_error());
        let file = open_at(&self.0, &[], WRITE_DAC | READ_CONTROL, FILE_OPEN, 0, SHARE_ALL)?;
        let error = unsafe { SetSecurityInfo(file.as_raw_handle() as HANDLE, SE_FILE_OBJECT, DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION, null_mut(), null_mut(), dacl, null()) };
        ensure!(error == 0, "Cannot make installation records private: {}", io::Error::from_raw_os_error(error as i32));
        Ok(())
    }
    /// Nothing to do: NTFS journals names itself, and flushing a folder takes a handle that may write
    /// to it, which the installer never opens.
    pub(super) fn sync(&self) -> Result<()> { Ok(()) }
}

/// Which file this is: the volume's serial and the file's id (128-bit on ReFS), or on drives
/// without those ids (FAT, exFAT) the classic serial and index.
pub(super) fn file_id(file: &File) -> Result<FileId> {
    if let Ok(id) = info::<FILE_ID_INFO>(file, FileIdInfo) {
        return Ok((id.VolumeSerialNumber, u128::from_le_bytes(id.FileId.Identifier)));
    }
    let mut classic: BY_HANDLE_FILE_INFORMATION = unsafe { zeroed() };
    ensure!(unsafe { GetFileInformationByHandle(file.as_raw_handle() as HANDLE, &mut classic) } != 0, "{}", last_error());
    Ok((classic.dwVolumeSerialNumber as u64, (classic.nFileIndexHigh as u128) << 32 | classic.nFileIndexLow as u128))
}

/// A regular file with one name, not a link: what the installer reads.
pub(super) fn single_regular(file: &File) -> Result<bool> {
    let attrs = attributes(file)?;
    let standard = info::<FILE_STANDARD_INFO>(file, FileStandardInfo)?;
    Ok(!reparse(attrs) && attrs & FILE_ATTRIBUTE_DIRECTORY == 0 && !standard.Directory && standard.NumberOfLinks == 1)
}

impl Stamp {
    /// Windows keeps the last write and the last change (of attributes or names too), each in
    /// 100 ns steps.
    pub(super) fn of(file: &File) -> Result<Self> {
        let (dev, ino) = file_id(file)?;
        let basic = info::<FILE_BASIC_INFO>(file, FileBasicInfo)?;
        let standard = info::<FILE_STANDARD_INFO>(file, FileStandardInfo)?;
        Ok(Self { dev, ino, len: standard.EndOfFile as u64, mtime: basic.LastWriteTime, ns: 0, ctime: basic.ChangeTime, cns: 0 })
    }
}

/// Windows runs programs by their name (`.exe`), not by a flag.
pub(super) fn make_executable(_file: &File) -> Result<()> { Ok(()) }

/// A file's DACL as SDDL (`D:P(A;OICI;FA;;;SY)…`), for tests: well-known groups show as their
/// two-letter names (AU, BU, WD), whatever the system's language.
#[cfg(test)]
pub(super) fn dacl_sddl(path: &Path) -> String {
    use windows_sys::Win32::Security::Authorization::ConvertSecurityDescriptorToStringSecurityDescriptorW;
    let file = std::fs::OpenOptions::new().access_mode(READ_CONTROL).custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).open(path).unwrap();
    let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
    let error = unsafe { GetSecurityInfo(file.as_raw_handle() as HANDLE, SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, null_mut(), null_mut(), null_mut(), null_mut(), &mut descriptor) };
    assert_eq!(error, 0);
    let mut text: *mut u16 = null_mut();
    assert_ne!(unsafe { ConvertSecurityDescriptorToStringSecurityDescriptorW(descriptor, SDDL_REVISION_1, DACL_SECURITY_INFORMATION, &mut text, null_mut()) }, 0);
    let len = (0..).take_while(|&i| unsafe { *text.add(i) } != 0).count();
    let sddl = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) });
    unsafe { LocalFree(text as _); LocalFree(descriptor as _) };
    sddl
}
