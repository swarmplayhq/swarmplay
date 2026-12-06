//! src/installer.rs on Windows, until its Windows side exists (docs/WINDOWS.md, phase 3). The
//! Linux installer walks every path through pinned directory descriptors and O_NOFOLLOW, which
//! Windows has no such calls for; a download is never unpacked here by anything less careful, so
//! installing one says it isn't available yet. The records (the same `installs/jobs.json`) and the
//! installs made by something else (a repack's own installer) work as on Linux.

use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tr::tr;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum State { Inspecting, Extracting, Validating, Installed, Failed, Cancelled }

impl State {
    pub fn active(self) -> bool { matches!(self, Self::Inspecting | Self::Extracting | Self::Validating) }
    pub fn label(self) -> String {
        match self {
            Self::Inspecting => tr!("Inspecting"), Self::Extracting => tr!("Extracting"),
            Self::Validating => tr!("Validating"), Self::Installed => tr!("Installed"),
            Self::Failed => tr!("Failed"), Self::Cancelled => tr!("Cancelled"),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Record {
    pub key: String, pub topic: i64, pub name: String, pub state: State,
    pub done: u64, pub total: u64, pub error: String, pub path: Option<PathBuf>,
    #[serde(default)] pub title_id: String,
    #[serde(default)] pub more: Vec<PathBuf>,
}

impl Record {
    pub fn progress(&self) -> f32 {
        if self.state == State::Installed { 1.0 }
        else if self.total == 0 { 0.0 }
        else { (self.done as f64 / self.total as f64).clamp(0.0, 1.0) as f32 }
    }
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct Request {
    pub key: String, pub topic: i64, pub name: String, pub source: PathBuf,
    pub destination: PathBuf, pub expected_ids: Vec<String>,
    pub skip: BTreeSet<String>,
    pub platform: crate::platform::Platform,
}

pub struct Manager { jobs: Mutex<Vec<Record>>, store: PathBuf }

#[derive(Serialize, Deserialize)]
struct Saved { version: u32, jobs: Vec<Record> }

impl Manager {
    pub fn load() -> Self {
        let store = crate::util::config_dir().join("installs");
        let mut jobs: Vec<Record> = std::fs::read(store.join("jobs.json")).ok()
            .and_then(|b| serde_json::from_slice::<Saved>(&b).ok())
            .filter(|s| s.version == 1 && s.jobs.len() <= 10_000)
            .map(|s| s.jobs).unwrap_or_default();
        for job in jobs.iter_mut().filter(|j| j.state.active()) {
            if job.path.is_some() { job.state = State::Installed; job.done = job.total; }
            else { job.state = State::Failed; job.error = tr!("Interrupted; retry"); }
        }
        Self { jobs: Mutex::new(jobs), store }
    }

    fn save(&self, jobs: &[Record]) -> Result<()> {
        std::fs::create_dir_all(&self.store)?;
        let tmp = self.store.join(format!(".jobs-{}.tmp", std::process::id()));
        std::fs::write(&tmp, serde_json::to_vec(&Saved { version: 1, jobs: jobs.to_vec() })?)?;
        std::fs::rename(&tmp, self.store.join("jobs.json"))?;
        Ok(())
    }

    pub fn snapshot(&self) -> Vec<Record> { self.jobs.lock().unwrap().clone() }

    pub fn start(&self, _request: Request) -> Result<()> {
        bail!(tr!("Installing downloads isn't available on Windows yet"))
    }

    pub fn uninstall(&self, _key: &str) -> Result<PathBuf> {
        bail!(tr!("Deleting installed games isn't available on Windows yet"))
    }

    pub fn forget(&self, key: &str) -> Result<()> {
        let mut jobs = self.jobs.lock().unwrap();
        let before = jobs.len();
        jobs.retain(|j| j.key != key || j.state.active() || j.state == State::Installed);
        if jobs.len() != before { self.save(&jobs)?; }
        Ok(())
    }

    pub fn cancel(&self, _key: &str) -> Result<()> {
        bail!(tr!("Installation is not active (publication may have completed)"))
    }

    pub fn shutdown(&mut self) {}

    pub fn moved(&self, from: &Path, to: &Path) -> Result<()> {
        ensure!(to.is_absolute(), "Not an absolute folder: {}", to.display());
        let mut jobs = self.jobs.lock().unwrap();
        let mut changed = false;
        for job in jobs.iter_mut().filter(|j| j.path.as_deref() == Some(from)) { job.path = Some(to.to_path_buf()); changed = true; }
        if changed { self.save(&jobs)?; }
        Ok(())
    }

    pub fn outside_begin(&self, key: &str, topic: i64, name: &str, total: u64) -> Result<()> {
        let mut jobs = self.jobs.lock().unwrap();
        ensure!(!jobs.iter().any(|j| j.state.active()), tr!("Another installation is active"));
        jobs.retain(|j| j.key != key);
        jobs.push(Record { key: key.into(), topic, name: name.into(), state: State::Inspecting, done: 0, total,
            error: String::new(), path: None, title_id: String::new(), more: Vec::new() });
        self.save(&jobs)
    }

    pub fn outside_progress(&self, key: &str, state: State, done: u64) {
        let mut jobs = self.jobs.lock().unwrap();
        let Some(job) = jobs.iter_mut().find(|j| j.key == key) else { return };
        let changed = job.state != state;
        job.state = state;
        job.done = done.min(job.total);
        if changed { let _ = self.save(&jobs); }
    }

    pub fn outside_end(&self, key: &str, result: std::result::Result<PathBuf, String>, cancelled: bool) -> Result<()> {
        let mut jobs = self.jobs.lock().unwrap();
        let job = jobs.iter_mut().find(|j| j.key == key).context("Unknown installation")?;
        match result {
            Ok(path) => { job.state = State::Installed; job.done = job.total; job.path = Some(path); job.error.clear(); }
            Err(_) if cancelled => job.state = State::Cancelled,
            Err(error) => { job.state = State::Failed; job.error = error; }
        }
        self.save(&jobs)
    }
}
