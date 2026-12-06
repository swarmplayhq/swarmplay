//! The installer's filesystem calls on Linux: pinned directory descriptors, `*at` calls and
//! O_NOFOLLOW, so no link is ever followed, even in an ancestor (src/installer.rs).

use super::{component, regular, system_resolved, Dir, FileId, Kind, Stamp, Stat, MAX_ENTRIES};
use crate::sys::libc;
use anyhow::{bail, ensure, Result};
use std::{
    ffi::CString,
    fs::{self, File},
    os::{fd::{AsRawFd, FromRawFd}, unix::{ffi::OsStrExt, fs::MetadataExt}},
    path::{Component, Path, PathBuf},
};

impl Dir {
    pub(super) fn absolute(path: &Path, create: bool) -> Result<Self> {
        ensure!(path.is_absolute(), "Absolute path required");
        ensure!(path.components().all(|c| matches!(c, Component::RootDir | Component::Normal(_))), "Unsafe filesystem path: {}", path.display());
        let path = &system_resolved(path)?;
        let root = CString::new("/").unwrap();
        let fd = unsafe { libc::open(root.as_ptr(), libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_RDONLY) };
        ensure!(fd >= 0, "Open root: {}", std::io::Error::last_os_error());
        let mut dir = Self(unsafe { File::from_raw_fd(fd) });
        for part in path.components() {
            match part {
                Component::RootDir => (),
                Component::Normal(name) => { dir = dir.child(name.as_bytes(), create)?; },
                _ => bail!("Unsafe filesystem path: {}", path.display()),
            }
        }
        Ok(dir)
    }
    pub(super) fn child(&self, name: &[u8], create: bool) -> Result<Self> {
        let name = component(name)?;
        if create {
            let r = unsafe { libc::mkdirat(self.0.as_raw_fd(), name.as_ptr(), 0o700) };
            if r != 0 && std::io::Error::last_os_error().raw_os_error() != Some(libc::EEXIST) {
                return Err(std::io::Error::last_os_error().into());
            }
        }
        let fd = unsafe { libc::openat(self.0.as_raw_fd(), name.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
        ensure!(fd >= 0, "Open directory without following links: {}", std::io::Error::last_os_error());
        Ok(Self(unsafe { File::from_raw_fd(fd) }))
    }
    pub(super) fn read(&self, path: &str) -> Result<File> {
        let (parent, name) = self.parent(path, false)?;
        // O_NONBLOCK prevents an attacker-swapped FIFO from blocking before fstat.
        let fd = unsafe { libc::openat(parent.0.as_raw_fd(), name.as_ptr(), libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK) };
        ensure!(fd >= 0, "Open source {path}: {}", std::io::Error::last_os_error());
        let file = unsafe { File::from_raw_fd(fd) };
        regular(&file)?;
        Ok(file)
    }
    pub(super) fn new_file(&self, path: &str) -> Result<File> {
        let (parent, name) = self.parent(path, true)?;
        let fd = unsafe { libc::openat(parent.0.as_raw_fd(), name.as_ptr(), libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0o600) };
        ensure!(fd >= 0, "Create private output {path}: {}", std::io::Error::last_os_error());
        Ok(unsafe { File::from_raw_fd(fd) })
    }
    pub(super) fn symlink(&self, path: &str, target: &str) -> Result<()> {
        let (parent, name) = self.parent(path, true)?;
        let target = CString::new(target)?;
        let r = unsafe { libc::symlinkat(target.as_ptr(), parent.0.as_raw_fd(), name.as_ptr()) };
        ensure!(r == 0, "Create symlink {path}: {}", std::io::Error::last_os_error());
        Ok(())
    }
    pub(super) fn names(&self) -> Result<Vec<String>> {
        let mut names = Vec::new();
        for entry in fs::read_dir(format!("/proc/self/fd/{}", self.0.as_raw_fd()))? {
            ensure!(names.len() < MAX_ENTRIES, "Too many source entries");
            let name = entry?.file_name().into_string().map_err(|_| anyhow::anyhow!("Non-UTF-8 filenames are unsupported"))?;
            component(name.as_bytes())?;
            names.push(name);
        }
        names.sort();
        Ok(names)
    }
    pub(super) fn metadata(&self, name: &str) -> Result<Stat> {
        let name = component(name.as_bytes())?;
        let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
        let r = unsafe { libc::fstatat(self.0.as_raw_fd(), name.as_ptr(), st.as_mut_ptr(), libc::AT_SYMLINK_NOFOLLOW) };
        ensure!(r == 0, "Inspect source: {}", std::io::Error::last_os_error());
        let st = unsafe { st.assume_init() };
        let kind = match st.st_mode & libc::S_IFMT { libc::S_IFDIR => Kind::Dir, libc::S_IFREG => Kind::File, _ => Kind::Other };
        Ok(Stat { kind, links: st.st_nlink as u64, id: (st.st_dev as u64, st.st_ino as u128), exec: st.st_mode & 0o100 != 0 })
    }
    /// A new folder, never one already there.
    pub(super) fn make_dir(&self, name: &[u8]) -> Result<()> {
        let name = component(name)?;
        let r = unsafe { libc::mkdirat(self.0.as_raw_fd(), name.as_ptr(), 0o700) };
        ensure!(r == 0, "{}", std::io::Error::last_os_error());
        Ok(())
    }
    /// Move `name` to `new` in `to`; never over something already there.
    pub(super) fn rename(&self, name: &[u8], to: &Dir, new: &[u8]) -> Result<()> {
        let (name, new) = (component(name)?, component(new)?);
        let r = unsafe { libc::renameat2(self.0.as_raw_fd(), name.as_ptr(), to.0.as_raw_fd(), new.as_ptr(), libc::RENAME_NOREPLACE) };
        ensure!(r == 0, "{}", std::io::Error::last_os_error());
        Ok(())
    }
    /// Rename `name` to `new` in this folder, replacing it (the records' own file only).
    pub(super) fn replace(&self, name: &[u8], new: &[u8]) -> Result<()> {
        let (name, new) = (component(name)?, component(new)?);
        let r = unsafe { libc::renameat(self.0.as_raw_fd(), name.as_ptr(), self.0.as_raw_fd(), new.as_ptr()) };
        ensure!(r == 0, "{}", std::io::Error::last_os_error());
        Ok(())
    }
    /// Remove an empty folder, or a file or link (a link is removed, never followed).
    pub(super) fn remove(&self, name: &[u8], dir: bool) -> Result<()> {
        let name = component(name)?;
        let r = unsafe { libc::unlinkat(self.0.as_raw_fd(), name.as_ptr(), if dir { libc::AT_REMOVEDIR } else { 0 }) };
        ensure!(r == 0, "{}", std::io::Error::last_os_error());
        Ok(())
    }
    /// Bytes free for this user, and the size of a block.
    pub(super) fn free(&self) -> Result<(u64, u64)> {
        let mut v = std::mem::MaybeUninit::<libc::statvfs>::uninit();
        let r = unsafe { libc::fstatvfs(self.0.as_raw_fd(), v.as_mut_ptr()) };
        ensure!(r == 0, "{}", std::io::Error::last_os_error());
        let v = unsafe { v.assume_init() };
        let free = (v.f_bavail as u64).checked_mul(v.f_frsize as u64).ok_or_else(|| anyhow::anyhow!("Disk capacity overflow"))?;
        Ok((free, v.f_frsize as u64))
    }
    /// Where the folder really is, links resolved.
    pub(super) fn real_path(&self) -> Result<PathBuf> {
        Ok(fs::canonicalize(format!("/proc/self/fd/{}", self.0.as_raw_fd()))?)
    }
    /// Where the folder is, as the descriptor's own link names it (for the PKG extractor).
    pub(super) fn fd_path(&self) -> Result<PathBuf> {
        Ok(fs::read_link(format!("/proc/self/fd/{}", self.0.as_raw_fd()))?)
    }
    /// A path naming `name` in this folder through its descriptor, for unrar, which opens the
    /// next volumes by name.
    pub(super) fn path_of(&self, name: &str) -> Result<String> { Ok(format!("/proc/self/fd/{}/{name}", self.0.as_raw_fd())) }
    /// Whether this user owns the folder.
    pub(super) fn owned(&self) -> Result<bool> { Ok(self.0.metadata()?.uid() == unsafe { libc::geteuid() }) }
    /// Only its owner may read or change it.
    pub(super) fn make_private(&self) -> Result<()> {
        ensure!(unsafe { libc::fchmod(self.0.as_raw_fd(), 0o700) } == 0, "Cannot make installation records private");
        Ok(())
    }
    /// Make the folder's new names durable.
    pub(super) fn sync(&self) -> Result<()> { Ok(self.0.sync_all()?) }
}

/// Which file this is: device and inode.
pub(super) fn file_id(file: &File) -> Result<FileId> {
    let m = file.metadata()?;
    Ok((m.dev(), m.ino() as u128))
}

/// A regular file with one name: what the installer reads.
pub(super) fn single_regular(file: &File) -> Result<bool> {
    let meta = file.metadata()?;
    Ok(meta.is_file() && meta.nlink() == 1)
}

impl Stamp {
    pub(super) fn of(file: &File) -> Result<Self> {
        let m = file.metadata()?;
        Ok(Self { dev: m.dev(), ino: m.ino() as u128, len: m.len(), mtime: m.mtime(), ns: m.mtime_nsec(), ctime: m.ctime(), cns: m.ctime_nsec() })
    }
}

/// Rename a path to another, never over something there (a PS4 update beside its game).
pub(super) fn rename_path(from: &Path, to: &Path) -> Result<()> {
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    let r = unsafe { libc::renameat2(libc::AT_FDCWD, from.as_ptr(), libc::AT_FDCWD, to.as_ptr(), libc::RENAME_NOREPLACE) };
    ensure!(r == 0, "{}", std::io::Error::last_os_error());
    Ok(())
}

/// Making a game's programs runnable: torrents and archives often drop the flag.
pub(super) fn make_executable(file: &File) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    file.set_permissions(fs::Permissions::from_mode(0o700))?;
    Ok(())
}
