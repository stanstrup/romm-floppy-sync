//! Finds the saved versions of one game in the backup.

use crate::backup::{self, History, Version};
use crate::mode::{Layout, Mode};
use crate::picks::Picks;
use crate::plan::{self, Index};
use crate::romm::Rom;
use anyhow::{bail, Result};
use std::path::{Path, PathBuf};

pub struct Saves {
    root: PathBuf,
    dest: PathBuf,
    /// Path below the root of the drive, earlier places, and RomM's checksum.
    files: Vec<(String, Vec<String>, String)>,
}

impl Saves {
    pub fn find(mode: Mode, layout: Layout, root: &Path, dest: &Path, roms: &[Rom], picks: &Picks, game: i64) -> Result<Saves> {
        if !root.is_dir() {
            bail!("{} is not there. Is the drive still connected?", root.display());
        }
        let mut index = Index::scan(mode, root, Some(dest))?;
        let plan = plan::make(mode, layout, roms, picks, &mut index);
        let ticked = plan.kept.iter().map(|k| k.file_id).collect();
        let places = plan::places(mode, roms, &ticked);
        let files = plan.kept.iter().filter(|k| k.rom_id == game).map(|k| {
            let rel = index.from_root(&k.rel);
            let earlier = places.get(&k.file_id).into_iter().flatten().map(|p| index.from_root(p)).collect();
            let sha1 = plan.manifest.files.get(&rel).cloned().unwrap_or_default();
            (rel, earlier, sha1)
        });
        Ok(Saves { root: root.into(), dest: dest.into(), files: files.collect() })
    }

    /// Other versions of the game's disks that are in the backup.
    pub fn history(&self) -> Result<Vec<History>> {
        let all: Result<Vec<_>> = self.files.iter()
            .map(|(rel, places, sha1)| backup::history(&self.root, &self.dest, rel, places, sha1)).collect();
        Ok(all?.into_iter().flatten().collect())
    }

    /// Put a version on the drive, but only what the backup really has for this game.
    pub fn restore(&self, rel: &str, version: &Version) -> Result<()> {
        if !self.history()?.iter().any(|h| h.rel == rel && h.versions.contains(version)) {
            bail!("This version is not in the backup any more.");
        }
        backup::restore(&self.root, &self.dest, rel, version)
    }
}
