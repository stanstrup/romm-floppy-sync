//! Backs up the drive, so that saved games are never lost.
//!
//! "current" mirrors the drive. When a file has changed, its previous version moves to
//! "older/<date and time>". Nothing in the backup is ever deleted.

use crate::files::{exists, join, replace, walk, write_new, MANIFEST, PART};
use crate::Job;
use anyhow::{bail, Context, Result};
use std::fs;
use std::path::Path;

#[derive(Debug, Default, Clone, PartialEq, serde::Serialize)]
pub struct Summary {
    pub new: usize,
    pub changed: Vec<String>,
    pub unchanged: usize,
}

/// Compares contents, because neither the Gotek nor the Pi has a clock and file dates cannot
/// be trusted.
pub fn run(root: &Path, dest: &Path, job: &Job) -> Result<Summary> {
    // Checked before anything is created: a network drive that is not connected must not end up
    // as a folder on this computer.
    if !dest.is_dir() {
        bail!("The backup folder {} is not available, so nothing was changed.", dest.display());
    }
    let (real_dest, real_root) = (fs::canonicalize(dest)?, fs::canonicalize(root)?);
    if real_dest.starts_with(&real_root) || real_root.starts_with(&real_dest) {
        bail!("The backup folder and the drive are inside each other. Choose another backup folder.");
    }
    let skip = |rel: &str| {
        rel.ends_with(PART) || rel == MANIFEST || rel.eq_ignore_ascii_case("image_a.cfg")
    };
    let files = walk(root, &skip)?;
    let older = dest.join("older").join(chrono::Local::now().format("%Y-%m-%d_%H%M%S").to_string());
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
        let target = join(&dest.join("current"), rel);
        let mut save = || -> Result<()> {
            if !exists(&target) {
                write_new(&target, &data)?;
                out.new += 1;
            } else if fs::read(&target)? == data {
                out.unchanged += 1;
            } else {
                // Keep the previous version first, then swap in the new one.
                let kept = join(&older, rel);
                fs::create_dir_all(kept.parent().context("no folder")?)?;
                write_new(&kept, &fs::read(&target)?)?;
                replace(&target, &data)?;
                out.changed.push(rel.clone());
            }
            Ok(())
        };
        save().context("The backup failed, so nothing was changed on the drive")?;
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
