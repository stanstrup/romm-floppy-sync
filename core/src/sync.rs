//! The sync itself: backup, deletions the user asked for, and new games.

use crate::files::{exists, install, join, rename_new, walk, write_new};
use crate::mode::{Layout, Mode};
use crate::names::{game_folders, suffix};
use crate::picks::Picks;
use crate::plan::{self, is_below, Index, Manifest, Move, Plan, Removable};
use crate::romm::{sha1_hex, Rom, RomFile, Romm};
use crate::{backup, swaplist, testkit, Job};
use anyhow::{bail, Context, Result};
use regex::Regex;
use serde::Serialize;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

const FF_CFG: &str = "\
# FlashFloppy settings, created by RomM Floppy Sync. Edit freely: it is never overwritten.
# \"interface\" is left out on purpose, so the JC jumper on the Gotek decides
# (open = Shugart/Amiga, closed = PC-style drive, as in Escom A1200s).
nav-mode = native
folder-sort = always
sort-priority = folders
image-on-startup = last
# Must stay \"no\", or games cannot save.
write-protect = no
";
/// What Pi1541 looks for unless options.txt says otherwise.
const ROM_1581: &str = "1581-rom.318045-02.bin";

pub struct Request<'a> {
    pub mode: Mode,
    pub layout: Layout,
    pub root: &'a Path,
    pub backup: Option<&'a Path>,
    pub roms: &'a [Rom],
    pub picks: &'a Picks,
    /// Paths from [`Plan::removable`] that the user ticked.
    pub delete: &'a [String],
    /// Paths from [`Plan::moves`] that the user ticked.
    pub moves: &'a [String],
    pub testkit: bool,
    /// Make swap lists for a Pi1541.
    pub swap_lists: bool,
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct Outcome {
    pub copied: usize,
    pub kept: usize,
    pub deleted: usize,
    pub moved: usize,
    /// Swap lists that were made, changed or removed.
    pub lists: usize,
    pub failed: Vec<String>,
    pub backup: Option<backup::Summary>,
}

pub fn run(romm: &Romm, req: &Request, job: &Job) -> Result<Outcome> {
    let mut out = Outcome::default();
    if !req.root.is_dir() {
        bail!("{} is not there any more. Is the drive still connected?", req.root.display());
    }
    let compare = || -> Result<(Index, Plan)> {
        job.phase("Comparing");
        let mut index = Index::scan(req.mode, req.root, req.backup)?;
        let plan = plan::make(req.mode, req.layout, req.roms, req.picks, &mut index);
        Ok((index, plan))
    };
    // Games that never change and that RomM has need no backup. A library can be many gigabytes.
    let early = if req.mode.saves_in_games() { None } else { Some(compare()?) };
    if let Some(dest) = req.backup {
        let leave = early.iter().flat_map(|(index, plan)| in_romm(req, index, plan).into_keys()).collect();
        job.phase("Backing up the drive");
        out.backup = Some(backup::run(req.root, dest, &leave, job)?);
    } else if !req.delete.is_empty() {
        bail!("Deleting needs a backup folder.");
    }

    let (index, plan) = match early {
        Some(e) => e,
        None => compare()?,
    };
    out.kept = plan.kept.len();
    let mut manifest = plan.manifest.clone();
    let result = change(romm, req, job, &plan, &index, &mut manifest, &mut out);
    // Also after an error, so that what was copied is remembered.
    let saved = manifest.save(req.root);
    result.and(saved)?;
    Ok(out)
}

/// Files on the drive that RomM has now, with RomM's checksum. The sizes are the same too.
fn in_romm(req: &Request, index: &Index, plan: &Plan) -> HashMap<String, String> {
    let files: HashMap<i64, &RomFile> = req.roms.iter().flat_map(|r| &r.files).map(|f| (f.id, f)).collect();
    let kept = plan.kept.iter().map(|k| (k.file_id, &k.rel));
    let unticked = plan.removable.iter().filter_map(|r| Some((r.file_id?, &r.rel)));
    kept.chain(unticked)
        .filter_map(|(id, rel)| {
            let (file, path) = (files.get(&id)?, index.from_root(rel));
            let size = fs::metadata(join(req.root, &path)).ok()?.len();
            (size == file.file_size_bytes).then_some((path, file.sha1()?.to_lowercase()))
        })
        .collect()
}

fn change(romm: &Romm, req: &Request, job: &Job, plan: &Plan, index: &Index,
          manifest: &mut Manifest, out: &mut Outcome) -> Result<()> {
    if let (Some(dest), false) = (req.backup, req.delete.is_empty()) {
        job.phase("Deleting");
        let known = if req.mode.saves_in_games() { HashMap::new() } else { in_romm(req, index, plan) };
        // Only what the fresh comparison still calls removable.
        for r in plan.removable.iter().filter(|r| req.delete.contains(&r.rel)) {
            if delete(req, dest, index, plan, r, &known, job)? {
                manifest.remove(&index.from_root(&r.rel));
                out.deleted += 1;
            }
        }
    }

    // What is on the drive in the end, by game.
    let mut present: Vec<(i64, String)> = plan.kept.iter().map(|k| (k.rom_id, k.rel.clone())).collect();
    let moves: Vec<&Move> = plan.moves.iter().filter(|m| req.moves.contains(&m.from)).collect();
    if !moves.is_empty() {
        job.phase("Moving games");
    }
    // One can be in the way of another, so try again as long as something moves.
    let mut left = moves;
    while !left.is_empty() {
        let (before, mut failed) = (left.len(), vec![]);
        for m in left {
            match move_file(req, index, plan, m) {
                Ok(()) => {
                    let (from, to) = (index.from_root(&m.from), index.from_root(&m.to));
                    if let Some((sha1, id)) = manifest.remove(&from) {
                        manifest.insert(to, sha1, id);
                    }
                    job.log(format!("Moved {} to {}", m.from, m.to));
                    out.moved += 1;
                    present.iter_mut().filter(|(_, rel)| *rel == m.from).for_each(|(_, rel)| *rel = m.to.clone());
                }
                Err(e) => failed.push((m, e)),
            }
        }
        if failed.len() == before {
            for (m, e) in failed {
                job.warn(format!("Could not move {}, so it stays where it is: {e:#}", m.from));
            }
            break;
        }
        left = failed.into_iter().map(|(m, _)| m).collect();
    }

    // Not known for every kind of drive. Then a full one shows up when a file cannot be written.
    if let Ok(free) = fs4::available_space(req.root) {
        if plan.copy_size + plan.copy_size / 20 > free {
            bail!("Not enough free space: {} MB to copy, {} MB free.", plan.copy_size >> 20, free >> 20);
        }
    }
    if req.mode == Mode::Gotek {
        let ff = req.root.join("FF");
        let cfg = if ff.is_dir() { ff } else { req.root.to_path_buf() }.join("FF.CFG");
        if !exists(&cfg) {
            write_new(&cfg, FF_CFG.as_bytes()).context("Cannot write to the drive")?;
            job.log("Added FF.CFG with FlashFloppy settings");
        }
    }

    job.phase("Copying games");
    let mut saved = Instant::now();
    for (i, c) in plan.copy.iter().enumerate() {
        job.check()?;
        job.progress(i, plan.copy.len(), c.rel.as_str());
        let file = req.roms.iter().filter(|r| r.id == c.rom_id).flat_map(|r| &r.files)
            .find(|f| f.id == c.file_id).context("lost track of a file")?;
        let plain = req.mode.is_image(&suffix(&c.name));
        let result = romm.download(c.rom_id, file, plain)
            .and_then(|data| install(req.mode, &join(index.base(), &c.rel), &c.name, &data));
        match result {
            Ok(()) => {
                manifest.insert(index.from_root(&c.rel), file.sha1().unwrap_or("").into(), Some(file.id));
                // In case the drive is pulled out. Only the manifest knows an unpacked zip.
                if !plain && suffix(&c.name) == ".zip" || saved.elapsed().as_secs() >= 10 {
                    manifest.save(req.root)?;
                    saved = Instant::now();
                }
                job.log(format!("Copied {}", c.rel));
                out.copied += 1;
                present.push((c.rom_id, c.rel.clone()));
            }
            Err(e) => {
                let text = format!("{}: {e:#}", c.rel);
                job.warn(text.as_str());
                out.failed.push(text);
                if !req.root.is_dir() {
                    bail!("The drive was disconnected.");
                }
            }
        }
    }
    job.progress(plan.copy.len(), plan.copy.len(), "");

    if req.mode == Mode::Pi1541 && req.swap_lists && !req.roms.is_empty() {
        job.phase("Making swap lists");
        let mut folders = game_folders(req.mode, req.roms);
        let games: Vec<(String, Vec<String>)> = req.roms.iter().filter_map(|r| {
            let files = present.iter().filter(|(id, _)| *id == r.id).map(|(_, rel)| index.from_root(rel));
            Some((folders.remove(&r.id)?, files.collect()))
        }).collect();
        match swaplist::update(req.root, &games, manifest) {
            Ok(n) => out.lists = n,
            Err(e) => job.warn(format!("Could not make the swap lists ({e:#}). The games are fine.")),
        }
    }
    if req.mode == Mode::Gotek && req.testkit {
        job.phase("Adding Amiga Test Kit");
        match testkit::add(req.root) {
            Ok(true) => job.log("Added Amiga Test Kit in _Tools"),
            Ok(false) => {}
            Err(e) => job.warn(format!(
                "Could not add Amiga Test Kit ({e:#}). The games are fine; the next sync tries again."
            )),
        }
    }
    Ok(())
}

/// Remove a folder and those above it while they are empty, up to `top`.
fn remove_empty(folder: Option<&Path>, top: &Path) {
    let mut dir: Option<PathBuf> = folder.map(Path::to_path_buf);
    while let Some(d) = dir.filter(|d| d != top && d.starts_with(top)) {
        if fs::remove_dir(&d).is_err() {
            break; // not empty
        }
        dir = d.parent().map(Path::to_path_buf);
    }
}

/// Rename, also a folder into itself or out of itself, as with an unpacked zip.
fn rename_nested(from: &Path, to: &Path, top: &Path) -> Result<()> {
    if !to.starts_with(from) && !from.starts_with(to) {
        return rename_new(from, to);
    }
    let outer = if to.starts_with(from) { from } else { to };
    let mut name = outer.file_name().context("no name")?.to_os_string();
    name.push(".moving");
    let aside = outer.with_file_name(name);
    rename_new(from, &aside)?;
    remove_empty(from.parent(), top);
    let result = fs::create_dir_all(to.parent().context("no folder")?).map_err(Into::into).and_then(|()| rename_new(&aside, to));
    if result.is_err() {
        fs::create_dir_all(from.parent().context("no folder")?)?;
        rename_new(&aside, from)?;
    }
    result
}

/// Move a file or an unpacked zip, here and in the backup, which mirrors the drive.
fn move_file(req: &Request, index: &Index, plan: &Plan, m: &Move) -> Result<()> {
    if holds_others(plan, &m.from) {
        bail!("there are other games in that folder");
    }
    let one = |root: &Path| -> Result<()> {
        let (from, to) = (join(root, &index.from_root(&m.from)), join(root, &index.from_root(&m.to)));
        let games = join(root, index.from_root("").trim_end_matches('/'));
        fs::create_dir_all(to.parent().context("no folder")?)?;
        let result = rename_nested(&from, &to, &games);
        remove_empty(if result.is_ok() { from.parent() } else { to.parent() }, &games);
        result
    };
    one(req.root)?;
    if let Some(dest) = req.backup {
        // If this fails, the next backup simply makes a new copy.
        let _ = one(&dest.join("current"));
    }
    Ok(())
}

/// Paths in the plan below a folder that are not part of that item.
fn others_below<'p>(plan: &'p Plan, folder: &'p str) -> impl Iterator<Item = &'p str> {
    let kept = plan.kept.iter().map(|k| k.rel.as_str());
    let all = kept.chain(plan.removable.iter().map(|r| r.rel.as_str())).chain(plan.own.iter().map(String::as_str));
    all.filter(move |rel| is_below(rel, folder))
}

fn holds_others(plan: &Plan, folder: &str) -> bool {
    others_below(plan, folder).next().is_some()
}

/// Delete a file or an unpacked zip, but only if the backup, or RomM according to `known`, has
/// identical copies.
fn delete(req: &Request, dest: &Path, index: &Index, plan: &Plan, r: &Removable, known: &HashMap<String, String>, job: &Job) -> Result<bool> {
    let rel = index.from_root(&r.rel);
    let path = join(req.root, &rel);
    let files: Vec<String> = if path.is_dir() {
        // Only what came out of the zip: images that belong to nothing else in the plan.
        let others: Vec<&str> = others_below(plan, &r.rel).collect();
        let other = |f: &str| others.iter().any(|o| *o == f || is_below(f, o));
        walk(&path, &|_| false)?.into_iter()
            .filter(|f| req.mode.is_image(&suffix(f)) && !other(&format!("{}/{f}", r.rel)))
            .map(|f| format!("{rel}/{f}")).collect()
    } else {
        vec![rel.clone()]
    };
    let in_romm = |f: &String| known.get(f).is_some_and(|sha1| fs::read(join(req.root, f)).is_ok_and(|d| sha1_hex(&d) == *sha1));
    if let Some(f) = files.iter().find(|f| !in_romm(f) && !backup::has_identical(req.root, dest, f)) {
        job.warn(format!("No identical backup of {f}, so {} was kept", r.rel));
        return Ok(false);
    }
    for f in &files {
        fs::remove_file(join(req.root, f)).with_context(|| format!("Cannot delete {f}"))?;
    }
    let folder = if path.is_dir() { Some(path.as_path()) } else { path.parent() };
    remove_empty(folder, index.base());
    job.log(format!("Deleted {}", r.rel));
    Ok(true)
}

/// Things to know about this drive before syncing.
#[derive(Debug, Default, Clone, Serialize)]
pub struct DriveCheck {
    /// Must be fixed first.
    pub problems: Vec<String>,
    pub warnings: Vec<String>,
    /// A Pi1541 card without its boot files.
    pub needs_setup: bool,
}

pub fn check_root(mode: Mode, root: &Path, roms: &[Rom], picks: &Picks) -> DriveCheck {
    let mut out = DriveCheck::default();
    if mode != Mode::Pi1541 {
        return out; // an EverDrive makes its own system folder
    }
    let names: Vec<String> = fs::read_dir(root)
        .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().to_lowercase()).collect())
        .unwrap_or_default();
    if !names.iter().any(|n| n.starts_with("kernel") && n.ends_with(".img")) {
        out.needs_setup = true;
        out.problems.push(
            "This card has no Pi1541 on it. Copy the files of a working card or a backup to it first.".into(),
        );
    }
    let d81 = roms.iter().any(|r| {
        let chosen = crate::picks::selected(mode, r, picks);
        r.files.iter().any(|f| chosen.contains(&f.id) && suffix(&f.file_name) == ".d81")
    });
    if d81 && !out.needs_setup {
        let options = fs::read(root.join("options.txt")).unwrap_or_default();
        let options = String::from_utf8_lossy(&options);
        let rom = Regex::new(r"(?im)^[ \t]*ROM1581[ \t]*=[ \t]*(\S+)").unwrap();
        let name = rom.captures_iter(&options).last().map_or(ROM_1581.to_string(), |c| c[1].to_string());
        if !names.contains(&name.to_lowercase()) {
            out.warnings.push(format!(
                ".d81 files need a 1581 ROM, and the card has none. Put {name} in the root of the card."
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn free_space_is_known() {
        assert!(fs4::available_space(tempfile::tempdir().unwrap().path()).unwrap() > 0);
        #[cfg(windows)]
        assert!(fs4::available_space("C:\\").unwrap() > 0);
    }
}
