//! Backs up the drive, so that saved games are never lost.
//!
//! "current" mirrors the drive. When a file has changed, its previous version moves to
//! "older/<date and time>". Nothing in the backup is ever deleted.

use crate::files::{exists, join, replace, walk, write_new, MANIFEST, PART};
use crate::plan::Manifest;
use crate::romm::sha1_hex;
use crate::Job;
use anyhow::{bail, Context, Result};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Default, Clone, PartialEq, serde::Serialize)]
pub struct Summary {
    pub new: usize,
    pub changed: Vec<String>,
    pub unchanged: usize,
}

/// A new folder for replaced versions, named after the time. Made when something goes in it.
fn older_now(dest: &Path) -> PathBuf {
    let name = chrono::Local::now().format("%Y-%m-%d_%H%M%S").to_string();
    let names = std::iter::once(name.clone()).chain((2..).map(|n| format!("{name}-{n}")));
    names.map(|n| dest.join("older").join(n)).find(|d| !exists(d)).unwrap()
}

#[derive(PartialEq)]
enum Saved {
    New,
    Same,
    Changed,
}

/// Put one file in "current", after moving a different version there to `older`.
fn save(dest: &Path, older: &Path, rel: &str, data: &[u8]) -> Result<Saved> {
    let target = join(&dest.join("current"), rel);
    if !exists(&target) {
        write_new(&target, data)?;
        return Ok(Saved::New);
    }
    let old = fs::read(&target)?;
    if old == data {
        return Ok(Saved::Same);
    }
    // Keep the previous version first, then swap in the new one.
    write_new(&join(older, rel), &old)?;
    replace(&target, data)?;
    Ok(Saved::Changed)
}

/// The checks before anything is written. A network drive that is not connected must not end up
/// as a folder on this computer.
fn check_folders(root: &Path, dest: &Path) -> Result<()> {
    if !dest.is_dir() {
        bail!("The backup folder {} is not available, so nothing was changed.", dest.display());
    }
    let (real_dest, real_root) = (fs::canonicalize(dest)?, fs::canonicalize(root)?);
    if real_dest.starts_with(&real_root) || real_root.starts_with(&real_dest) {
        bail!("The backup folder and the drive are inside each other. Choose another backup folder.");
    }
    Ok(())
}

/// Compares contents, because neither the Gotek nor the Pi has a clock and file dates cannot
/// be trusted. Files in `leave` are not backed up.
pub fn run(root: &Path, dest: &Path, leave: &HashSet<String>, job: &Job) -> Result<Summary> {
    check_folders(root, dest)?;
    let lists = Manifest::load(root).lists;
    let skip = |rel: &str| {
        rel.ends_with(PART) || rel == MANIFEST || rel.eq_ignore_ascii_case("image_a.cfg") || leave.contains(rel)
    };
    let files = walk(root, &skip)?;
    let older = older_now(dest);
    let (mut out, mut unreadable) = (Summary::default(), vec![]);
    for (i, rel) in files.iter().enumerate() {
        job.check()?;
        job.progress(i, files.len(), rel.as_str());
        let data = match fs::read(join(root, rel)) {
            Ok(d) => d,
            Err(e) => {
                job.warn(format!("Cannot read {rel}: {e}"));
                unreadable.push(rel);
                continue;
            }
        };
        if lists.get(rel) == Some(&sha1_hex(&data)) {
            continue; // a swap list this program made, and can make again
        }
        match save(dest, &older, rel, &data).context("The backup failed, so nothing was changed on the drive")? {
            Saved::New => out.new += 1,
            Saved::Same => out.unchanged += 1,
            Saved::Changed => out.changed.push(rel.clone()),
        }
    }
    job.progress(files.len(), files.len(), "");
    if !unreadable.is_empty() {
        bail!(
            "{} files on the drive could not be read; it may be failing. Earlier backups of them \
             were kept, and nothing was changed on the drive.",
            unreadable.len()
        );
    }
    Ok(out)
}

/// True if the backup holds the same contents for this file.
pub fn has_identical(root: &Path, dest: &Path, rel: &str) -> bool {
    let saved = fs::read(join(&dest.join("current"), rel));
    matches!((fs::read(join(root, rel)), saved), (Ok(a), Ok(b)) if a == b)
}

/// Copy files that are missing, for example to restore a backup or to set up a new card.
pub fn copy_missing(from: &Path, to: &Path, job: &Job) -> Result<usize> {
    let files = walk(from, &|rel| rel.ends_with(PART) || rel == MANIFEST)?;
    let mut copied = 0;
    for (i, rel) in files.iter().enumerate() {
        job.check()?;
        job.progress(i, files.len(), rel.as_str());
        let target = join(to, rel);
        if !exists(&target) {
            let data = fs::read(join(from, rel)).with_context(|| format!("Cannot read {rel}"))?;
            write_new(&target, &data).with_context(|| format!("Cannot write {rel}"))?;
            copied += 1;
        }
    }
    Ok(copied)
}

/// Another version of a file on the drive, from the backup.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Version {
    /// "current", or the folder in "older": the time at which this version was replaced.
    pub from: String,
    /// Where it is in that folder. The game may have moved since.
    pub rel: String,
    /// The file as it came from RomM, without anything saved.
    pub original: bool,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct History {
    pub rel: String,
    /// Newest first. Never the version that is on the drive now.
    pub versions: Vec<Version>,
}

fn folder(dest: &Path, from: &str) -> PathBuf {
    if from == "current" { dest.join(from) } else { dest.join("older").join(from) }
}

/// The versions in the backup of a file, or of each file in an unpacked zip. `places` is where it
/// may have been before, and `sha1` belongs to the original.
pub fn history(root: &Path, dest: &Path, rel: &str, places: &[String], sha1: &str) -> Result<Vec<History>> {
    if !dest.is_dir() {
        bail!("The backup folder {} is not available.", dest.display());
    }
    let mut times: Vec<String> = match fs::read_dir(dest.join("older")) {
        Ok(d) => d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect(),
        Err(_) => vec![],
    };
    times.sort_by(|a, b| b.cmp(a));
    times.insert(0, "current".into());
    let path = join(root, rel);
    let inside: Vec<String> = if path.is_dir() {
        walk(&path, &|f| f.ends_with(PART))?.into_iter().map(|f| format!("/{f}")).collect()
    } else {
        vec![String::new()]
    };
    let mut out = vec![];
    for tail in inside {
        let now = fs::read(join(root, &format!("{rel}{tail}"))).with_context(|| format!("Cannot read {rel}{tail}"))?;
        let mut seen = HashSet::from([sha1_hex(&now)]);
        let mut versions = vec![];
        for from in &times {
            for place in std::iter::once(rel).chain(places.iter().map(String::as_str).filter(|p| *p != rel)) {
                let at = format!("{place}{tail}");
                let Ok(data) = fs::read(join(&folder(dest, from), &at)) else { continue };
                // Saving does not change the size. Another size elsewhere is another disk.
                if place != rel && data.len() != now.len() {
                    continue;
                }
                let hash = sha1_hex(&data);
                let original = hash.eq_ignore_ascii_case(sha1);
                if seen.insert(hash) {
                    versions.push(Version { from: from.clone(), rel: at, original });
                }
            }
        }
        out.push(History { rel: format!("{rel}{tail}"), versions });
    }
    Ok(out)
}

/// Put a version from [`history`] on the drive. What is there now goes to the backup first.
pub fn restore(root: &Path, dest: &Path, rel: &str, version: &Version) -> Result<()> {
    check_folders(root, dest)?;
    let old = fs::read(join(&folder(dest, &version.from), &version.rel)).context("Cannot read the backup")?;
    let target = join(root, rel);
    let now = fs::read(&target).with_context(|| format!("Cannot read {rel}"))?;
    save(dest, &older_now(dest), rel, &now).context("The backup failed, so nothing was changed on the drive")?;
    replace(&target, &old).context("Cannot write to the drive")?;
    if fs::read(&target)? != old {
        bail!("{rel} was not written correctly. The drive may be failing.");
    }
    Ok(())
}
