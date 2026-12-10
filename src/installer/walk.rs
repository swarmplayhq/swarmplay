//! zip, 7z and tar (plain or gzip) for the installer on Windows, where there is no system
//! libarchive. Read from the installer's own pinned handles (each volume in order, a split 7z's
//! `.001`, `.002`, … as one stream), never by name, and handed to `Archive` the way libarchive
//! hands entries on Linux: a header, then its bytes read or skipped. The paths, kinds and sizes
//! are checked there exactly as on Linux; nothing here writes anything.
//!
//! The readers walk an archive from start to end themselves (7z's solid blocks can only be read
//! that way), so each runs on a thread of its own and `Walk` turns that into header, read, skip.

use super::{Raw, RawKind};
use anyhow::{bail, ensure, Context, Result};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    os::windows::fs::FileExt,
    sync::mpsc::{self, Receiver, SyncSender},
};
use tr::tr;

/// The archive's volumes as one stream: each read at its own offset, never through the
/// handles' shared position.
struct Joined { files: Vec<File>, ends: Vec<u64>, pos: u64 }

impl Joined {
    fn new(files: &[File]) -> Result<Self> {
        let mut ends = Vec::new();
        let mut end = 0u64;
        let mut own = Vec::new();
        for file in files {
            end = end.checked_add(file.metadata()?.len()).context("Archive size overflow")?;
            ends.push(end);
            own.push(file.try_clone()?);
        }
        Ok(Self { files: own, ends, pos: 0 })
    }
    fn len(&self) -> u64 { self.ends.last().copied().unwrap_or(0) }
}

impl Read for Joined {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() { return Ok(0); }
        let Some(i) = self.ends.iter().position(|&end| self.pos < end) else { return Ok(0) };
        let start = if i == 0 { 0 } else { self.ends[i - 1] };
        let room = (self.ends[i] - self.pos).min(buf.len() as u64) as usize;
        let n = self.files[i].seek_read(&mut buf[..room], self.pos - start)?;
        // A volume shorter than it was: the stamps will say it changed; stop here.
        if n == 0 { return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "archive volume shrank while reading")); }
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for Joined {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let pos = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(n) => self.len().checked_add_signed(n),
            SeekFrom::Current(n) => self.pos.checked_add_signed(n),
        };
        self.pos = pos.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before the start of the archive"))?;
        Ok(self.pos)
    }
}

enum Format { Zip, SevenZ, Tar, TarGz }

fn format(head: &[u8]) -> Result<Format> {
    let at = |i: usize, magic: &[u8]| head.get(i..i + magic.len()) == Some(magic);
    Ok(if at(0, b"7z\xbc\xaf\x27\x1c") { Format::SevenZ }
        else if at(0, b"\x1f\x8b") { Format::TarGz }
        else if at(257, b"ustar") { Format::Tar }
        // bzip2, xz, zstd and lz4 tarballs: Linux releases; Windows has no reader for them here.
        else if at(0, b"BZh") || at(0, b"\xfd7zXZ\x00") || at(0, b"\x28\xb5\x2f\xfd") || at(0, b"\x04\x22\x4d\x18") {
            bail!(tr!("This archive format can't be installed on Windows"))
        }
        // Anything else is read as a zip, which may have a program before it (zip finds its
        // directory from the end): if it isn't one, opening it says so.
        else { Format::Zip })
}

enum Cmd { Read, Head(usize), Skip }
enum Msg { Header(Raw), Chunk(Vec<u8>), Done, End, Failed(anyhow::Error) }

/// The reader thread's end of an entry: send its header, then do what `Walk` asks with its bytes.
struct Visit<'a> { tx: &'a SyncSender<Msg>, rx: &'a Receiver<Cmd> }

/// `Walk` is gone (the install failed or was cancelled): the thread stops here.
fn gone() -> anyhow::Error { anyhow::anyhow!("archive reader stopped") }

impl Visit<'_> {
    fn entry(&self, raw: Raw, data: &mut dyn Read) -> Result<()> {
        self.tx.send(Msg::Header(raw)).map_err(|_| gone())?;
        let max = match self.rx.recv().map_err(|_| gone())? {
            Cmd::Skip => return Ok(()),
            Cmd::Read => usize::MAX,
            Cmd::Head(max) => max,
        };
        let mut sent = 0usize;
        let mut buf = vec![0u8; 256 * 1024];
        while sent < max {
            let room = buf.len().min(max - sent);
            let n = data.read(&mut buf[..room]).context(tr!("Extract archive data (corruption, password, or missing volume)"))?;
            if n == 0 { break; }
            sent += n;
            self.tx.send(Msg::Chunk(buf[..n].to_vec())).map_err(|_| gone())?;
        }
        self.tx.send(Msg::Done).map_err(|_| gone())?;
        Ok(())
    }
}

fn zip(source: Joined, visit: &Visit) -> Result<()> {
    let mut archive = zip::ZipArchive::new(source).context(tr!("Open archive (unsupported format, missing volume, or password protection)"))?;
    for i in 0..archive.len() {
        ensure!(!archive.by_index_raw(i).context(tr!("Read archive header"))?.encrypted(), tr!("Password-protected archives are unsupported"));
        let mut file = archive.by_index(i).context(tr!("Read archive header"))?;
        let path = file.name().context("Non-UTF-8 archive path is unsupported")?.into_owned();
        let mode = file.unix_mode();
        let kind = if file.is_dir() { RawKind::Directory }
            else if file.is_symlink() { RawKind::Symlink(None) }
            else if mode.is_some_and(|m| !matches!(m & 0o170000, 0 | 0o100000)) { RawKind::Refused(tr!("Archive special files are forbidden")) }
            else { RawKind::File };
        let raw = Raw { path, kind, size: Some(file.size()), exec: mode.is_some_and(|m| m & 0o111 != 0) };
        visit.entry(raw, &mut file)?;
    }
    Ok(())
}

fn seven(source: Joined, visit: &Visit) -> Result<()> {
    // Headers and each decoder's dictionary stay under 1 GiB (the library's own default is far
    // larger): a crafted archive can't ask for more memory than an install may take.
    const MEMORY_LIMIT_KB: usize = 1024 * 1024;
    let mut reader = sevenz_rust2::ArchiveReader::new_with_memory_limit(source, sevenz_rust2::Password::empty(), MEMORY_LIMIT_KB)
        .map_err(|e| anyhow::anyhow!("{}: {e}", tr!("Open archive (unsupported format, missing volume, or password protection)")))?;
    // The callback's own error, kept: 7z's error type can only carry text.
    let mut failed = None;
    let walked = reader.for_each_entries(|entry, data| {
        let raw = (|| -> Result<Raw> {
            ensure!(!entry.is_anti_item, "Archive deletion entries are unsupported");
            const REPARSE: u32 = 0x400;
            // 7-Zip keeps a Unix mode in the high half when bit 0x8000 says so.
            let unix = (entry.has_windows_attributes && entry.windows_attributes & 0x8000 != 0).then(|| entry.windows_attributes >> 16);
            let kind = if entry.is_directory { RawKind::Directory }
                else if entry.has_windows_attributes && entry.windows_attributes & REPARSE != 0 || unix.is_some_and(|m| m & 0o170000 == 0o120000) { RawKind::Symlink(None) }
                else if unix.is_some_and(|m| !matches!(m & 0o170000, 0 | 0o100000)) { RawKind::Refused(tr!("Archive special files are forbidden")) }
                else { RawKind::File };
            Ok(Raw { path: entry.name.clone(), kind, size: Some(entry.size), exec: unix.is_some_and(|m| m & 0o111 != 0) })
        })();
        match raw.and_then(|raw| visit.entry(raw, data)) {
            Ok(()) => Ok(true),
            Err(e) => { let text = format!("{e:#}"); failed = Some(e); Err(sevenz_rust2::Error::Other(text.into())) }
        }
    });
    match (walked, failed) {
        (_, Some(e)) => Err(e),
        (Err(e), None) => Err(anyhow::anyhow!("{}: {e}", tr!("Extract archive data (corruption, password, or missing volume)"))),
        (Ok(()), None) => Ok(()),
    }
}

fn tar(source: Box<dyn Read>, visit: &Visit) -> Result<()> {
    use tar::EntryType;
    let mut archive = tar::Archive::new(source);
    for entry in archive.entries().context(tr!("Read archive header"))? {
        let mut entry = entry.context(tr!("Read archive header"))?;
        let header = entry.header();
        let kind = match header.entry_type() {
            EntryType::Regular | EntryType::Continuous => RawKind::File,
            EntryType::Directory => RawKind::Directory,
            EntryType::Symlink => RawKind::Symlink(None),
            EntryType::Link => RawKind::Refused(tr!("Archive hardlinks are unsupported")),
            // Extended headers describe the entry after them (the tar reader applies them).
            EntryType::XGlobalHeader | EntryType::XHeader | EntryType::GNULongName | EntryType::GNULongLink => continue,
            _ => RawKind::Refused(tr!("Archive special files are forbidden")),
        };
        let exec = header.mode().is_ok_and(|m| m & 0o111 != 0);
        // The entry's size, a PAX record's over the header's (files over 8 GiB need one).
        let size = entry.size();
        let path = String::from_utf8(entry.path_bytes().into_owned()).context("Non-UTF-8 archive path is unsupported")?;
        visit.entry(Raw { path, kind, size: Some(size), exec }, &mut entry)?;
    }
    Ok(())
}

/// One archive being read on its thread; see the module's comment.
pub(super) struct Walk { tx: SyncSender<Cmd>, rx: Receiver<Msg>, pending: bool }

impl Walk {
    pub(super) fn open(files: &[File]) -> Result<Self> {
        let mut source = Joined::new(files)?;
        let mut head = vec![0u8; 512];
        let mut got = 0;
        while got < head.len() {
            match source.read(&mut head[got..])? { 0 => break, n => got += n }
        }
        head.truncate(got);
        source.seek(SeekFrom::Start(0))?;
        let format = format(&head)?;
        let (cmd_tx, cmd_rx) = mpsc::sync_channel::<Cmd>(1);
        let (msg_tx, msg_rx) = mpsc::sync_channel::<Msg>(4);
        std::thread::Builder::new().name("swarmplay-archive".into()).spawn(move || {
            let visit = Visit { tx: &msg_tx, rx: &cmd_rx };
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match format {
                Format::Zip => zip(source, &visit),
                Format::SevenZ => seven(source, &visit),
                Format::Tar => tar(Box::new(source), &visit),
                Format::TarGz => tar(Box::new(flate2::read::MultiGzDecoder::new(source)), &visit),
            }));
            let _ = msg_tx.send(match result {
                Ok(Ok(())) => Msg::End,
                Ok(Err(e)) => Msg::Failed(e),
                Err(_) => Msg::Failed(anyhow::anyhow!("Archive reader panicked")),
            });
        }).context("Start the archive reader")?;
        Ok(Self { tx: cmd_tx, rx: msg_rx, pending: false })
    }

    fn receive(&self) -> Result<Msg> { self.rx.recv().map_err(|_| anyhow::anyhow!("Archive reader stopped unexpectedly")) }

    /// The next entry's header, None at the end.
    pub(super) fn next(&mut self) -> Result<Option<Raw>> {
        // An entry neither read nor skipped is skipped.
        if self.pending { self.skip()?; }
        match self.receive()? {
            Msg::Header(raw) => { self.pending = true; Ok(Some(raw)) }
            Msg::End => Ok(None),
            Msg::Failed(e) => Err(e),
            Msg::Chunk(_) | Msg::Done => bail!("Archive reader out of step"),
        }
    }

    fn data(&mut self, cmd: Cmd, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
        ensure!(self.pending, "No archive entry to read");
        self.pending = false;
        self.tx.send(cmd).map_err(|_| anyhow::anyhow!("Archive reader stopped unexpectedly"))?;
        loop {
            match self.receive()? {
                Msg::Chunk(chunk) => sink(&chunk)?,
                Msg::Done => return Ok(()),
                Msg::Failed(e) => return Err(e),
                Msg::Header(_) | Msg::End => bail!("Archive reader out of step"),
            }
        }
    }

    /// Pass the current entry's bytes to `sink`, in order.
    pub(super) fn read(&mut self, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> { self.data(Cmd::Read, sink) }

    pub(super) fn skip(&mut self) -> Result<()> {
        ensure!(self.pending, "No archive entry to skip");
        self.pending = false;
        self.tx.send(Cmd::Skip).map_err(|_| anyhow::anyhow!("Archive reader stopped unexpectedly"))
    }

    /// The first `max` bytes of the current entry, which is then done with.
    pub(super) fn head(&mut self, max: usize) -> Result<Vec<u8>> {
        let mut head = Vec::new();
        self.data(Cmd::Head(max), &mut |chunk| { head.extend_from_slice(chunk); Ok(()) })?;
        head.truncate(max);
        Ok(head)
    }
}
