//! Compares the picked versions with what is on the drive.

use crate::files::{is_system, join, walk, MANIFEST, PART};
use crate::mode::{Folders, Layout, Mode};
use crate::names::{game_folders, is_generic, safe, split_ext, suffix};
use crate::picks::{playable, selected, Picks};
use crate::romm::{sha1_hex, Rom, RomFile};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

/// The files that came from RomM, kept in the root of the drive. It tells them apart from the
/// user's own files, and still knows a disk after a game has saved to it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Manifest {
    /// Path below the root of the drive, and RomM's checksum of the file.
    pub files: BTreeMap<String, String>,
    /// Swap lists that this program made, and the checksum of each.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub lists: BTreeMap<String, String>,
}

impl Manifest {
    pub fn load(root: &Path) -> Manifest {
        fs::read(root.join(MANIFEST))
            .ok()
            .and_then(|d| serde_json::from_slice(&d).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        crate::files::replace(&root.join(MANIFEST), &serde_json::to_vec_pretty(self)?)
            .context("Cannot write to the drive")
    }
}

/// The game files on the drive.
pub struct Index {
    base: PathBuf,
    prefix: String,
    /// Lower-case path to path. Paths are relative to the games folder.
    files: BTreeMap<String, String>,
    hashes: HashMap<PathBuf, Option<(u64, String)>>,
    pub manifest: Manifest,
    /// Games folders in the backup that may hold the original of a file that has changed.
    earlier: Vec<PathBuf>,
}

impl Index {
    pub fn scan(mode: Mode, root: &Path, backup: Option<&Path>) -> Result<Index> {
        let prefix = mode.games_dir(root);
        let base = join(root, &prefix);
        let skip = |rel: &str| {
            let first = rel.split('/').next().unwrap_or("").to_lowercase();
            rel.ends_with(PART) || mode.system_dirs().contains(&first.as_str())
        };
        let found = if base.is_dir() { walk(&base, &skip)? } else { vec![] };
        let files = found
            .into_iter()
            .filter(|rel| mode.is_image(&suffix(rel)))
            .map(|rel| (rel.to_lowercase(), rel))
            .collect();
        let mut earlier = vec![];
        if let Some(backup) = backup {
            let mut dirs = vec![backup.join("current")];
            if let Ok(older) = fs::read_dir(backup.join("older")) {
                dirs.extend(older.flatten().map(|e| e.path()));
            }
            earlier = dirs.iter().map(|d| join(d, &prefix)).filter(|d| d.is_dir()).collect();
        }
        let manifest = Manifest::load(root);
        Ok(Index { base, prefix, files, hashes: HashMap::new(), manifest, earlier })
    }

    /// Path below the root of the drive.
    pub fn from_root(&self, rel: &str) -> String {
        if self.prefix.is_empty() { rel.to_string() } else { format!("{}/{rel}", self.prefix) }
    }

    fn hash(&mut self, path: PathBuf) -> Option<&(u64, String)> {
        self.hashes
            .entry(path)
            .or_insert_with_key(|p| fs::read(p).ok().map(|d| (d.len() as u64, sha1_hex(&d))))
            .as_ref()
    }

    /// The checksums that a file has now and had in earlier backups. Only versions of one of
    /// these sizes are read, because reading a whole library takes minutes.
    fn checksums(&mut self, rel: &str, sizes: &HashSet<u64>) -> Vec<String> {
        let paths: Vec<PathBuf> = std::iter::once(&self.base).chain(&self.earlier).map(|d| join(d, rel)).collect();
        paths
            .into_iter()
            .filter(|p| fs::metadata(p).is_ok_and(|m| sizes.contains(&m.len())))
            .filter_map(|p| self.hash(p).map(|(_, h)| h.clone()))
            .collect()
    }
}

/// A file to have on the drive.
#[derive(Debug, Clone)]
pub struct Target<'a> {
    pub rom: &'a Rom,
    pub file: &'a RomFile,
    /// Path below the games folder.
    pub rel: String,
}

/// The folder for a game's first letter. Digits and everything else share one.
fn letter(mode: Mode, folder: &str) -> String {
    match folder.chars().next() {
        Some(c) if c.is_ascii_alphabetic() => c.to_ascii_uppercase().to_string(),
        _ if mode == Mode::Everdrive => "0-9".into(),
        _ => "#".into(),
    }
}

/// Where each file goes.
pub fn targets<'a>(mode: Mode, layout: Layout, roms: &'a [Rom], wanted: &dyn Fn(&Rom, &RomFile) -> bool) -> Vec<Target<'a>> {
    let folders = game_folders(mode, roms);
    let mut used: HashSet<String> = HashSet::new();
    let mut out = vec![];
    let mut roms: Vec<&Rom> = roms.iter().collect();
    roms.sort_by_key(|r| r.id);
    for rom in roms {
        let folder = &folders[&rom.id];
        let all = playable(mode, rom);
        // Where possible, names do not depend on the picks, so that they stay the same.
        let files: Vec<&RomFile> = match layout.folders {
            Folders::Never | Folders::Always => all,
            Folders::Several => all.into_iter().filter(|f| wanted(rom, f)).collect(),
        };
        let several = files.len() > 1;
        for &file in &files {
            let name = safe(&file.file_name);
            let (stem, ext) = split_ext(&name);
            let ext = match (mode, ext.to_lowercase().as_str()) {
                (Mode::Gotek, ".zip") => "", // becomes a folder
                (Mode::Gotek, ".adz") => ".adf",
                _ => ext,
            };
            let stem = if mode == Mode::Gotek { stem.trim_end_matches(['.', ' ']) } else { stem };
            let mut path = match layout.folders {
                Folders::Always => format!("{folder}/{stem}"),
                Folders::Several if several => format!("{folder}/{stem}"),
                // Without a folder, a name like "Disk1" does not say which game it is.
                _ if !is_generic(stem) => stem.to_string(),
                _ if several => format!("{folder} {stem}"),
                _ => folder.clone(),
            };
            if layout.letters {
                path = format!("{}/{path}", letter(mode, folder));
            }
            let mut rel = format!("{path}{ext}");
            if used.contains(&rel.to_lowercase()) {
                rel = format!("{path} ({}){ext}", file.id);
            }
            used.insert(rel.to_lowercase());
            if wanted(rom, file) {
                out.push(Target { rom, file, rel });
            }
        }
    }
    out
}

#[derive(Debug, Clone, Serialize)]
pub struct Copy {
    pub rom_id: i64,
    pub file_id: i64,
    pub title: String,
    pub name: String,
    pub rel: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Kept {
    pub rom_id: i64,
    pub file_id: i64,
    pub rel: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Removable {
    /// A file, or the folder of an unpacked zip.
    pub rel: String,
    pub why: String,
    pub file_id: Option<i64>,
}

/// A file that is on the drive, but not where the layout puts it.
#[derive(Debug, Clone, Serialize)]
pub struct Move {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Plan {
    pub copy: Vec<Copy>,
    pub copy_size: u64,
    pub kept: Vec<Kept>,
    pub moves: Vec<Move>,
    pub removable: Vec<Removable>,
    /// Files that did not come from RomM. Never deleted.
    pub own: Vec<String>,
    #[serde(skip)]
    pub manifest: Manifest,
}

struct Matcher<'a> {
    index: &'a mut Index,
    free: BTreeMap<String, String>,
    /// Where files would be in the other layouts, by file id.
    elsewhere: HashMap<i64, Vec<String>>,
}

impl Matcher<'_> {
    /// Claim a file, or all files in a folder. Returns the path as it is on the drive.
    fn take(&mut self, rel: &str, folder: bool) -> Option<String> {
        let low = rel.to_lowercase();
        if !folder {
            return self.free.remove(&low);
        }
        let prefix = format!("{low}/");
        let inside: Vec<String> =
            self.free.keys().filter(|k| k.starts_with(&prefix)).cloned().collect();
        let real = self.free.get(inside.first()?)?[..rel.len()].to_string();
        for k in inside {
            self.free.remove(&k);
        }
        Some(real)
    }

    /// Match files with what is on the drive, surest way first. A file never stands in for two.
    fn run<'t>(&mut self, targets: Vec<Target<'t>>, by_name: bool) -> (Vec<(Target<'t>, String)>, Vec<Target<'t>>) {
        let mut found = vec![];
        let is_zip = |t: &Target| suffix(&t.file.file_name) == ".zip";
        let mut step = |m: &mut Self, left: Vec<Target<'t>>, f: &mut dyn FnMut(&mut Self, &Target<'t>) -> Option<String>| {
            let mut missing = vec![];
            for t in left {
                match f(m, &t) {
                    Some(rel) => found.push((t, rel)),
                    None => missing.push(t),
                }
            }
            missing
        };
        // 1. Where it belongs.
        let left = step(self, targets, &mut |m, t| m.take(&t.rel, is_zip(t)));
        // 2. Where the manifest says it is.
        let mut known: HashMap<String, Vec<String>> = HashMap::new();
        let prefix = self.index.from_root("");
        for (path, sha1) in &self.index.manifest.files {
            if let (Some(rel), false) = (path.strip_prefix(&prefix), sha1.is_empty()) {
                known.entry(sha1.to_lowercase()).or_default().push(rel.to_string());
            }
        }
        let left = step(self, left, &mut |m, t| {
            let paths = known.get(&t.file.sha1()?.to_lowercase())?;
            paths.iter().find_map(|rel| m.take(rel, is_zip(t)))
        });
        // 3. Where another layout puts it. Games that save do not change the size of a disk.
        let left = step(self, left, &mut |m, t| {
            let ext = suffix(&t.file.file_name);
            let plain = !matches!(ext.as_str(), ".zip" | ".adz");
            m.elsewhere.get(&t.file.id).cloned()?.iter().find_map(|rel| {
                if plain {
                    let real = m.free.get(&rel.to_lowercase())?;
                    let size = fs::metadata(join(&m.index.base, real)).ok()?.len();
                    if size != t.file.file_size_bytes {
                        return None;
                    }
                }
                m.take(rel, ext == ".zip")
            })
        });
        // 4. By its contents, now or in an earlier backup.
        let plain = |t: &Target| !matches!(suffix(&t.file.file_name).as_str(), ".zip" | ".adz");
        let sizes: HashSet<u64> = left.iter().filter(|t| plain(t)).map(|t| t.file.file_size_bytes).collect();
        let mut by_sha1: HashMap<String, Vec<String>> = HashMap::new();
        if !sizes.is_empty() {
            for rel in self.free.values() {
                for sha1 in self.index.checksums(rel, &sizes) {
                    by_sha1.entry(sha1).or_default().push(rel.clone());
                }
            }
        }
        let left = step(self, left, &mut |m, t| {
            let paths = by_sha1.get(&t.file.sha1()?.to_lowercase()).filter(|_| plain(t))?;
            paths.iter().find_map(|rel| m.take(rel, false))
        });
        if !by_name {
            return (found, left);
        }
        // 5. By a name that says which game it is: a disk that changed before the first backup.
        let left = step(self, left, &mut |m, t| {
            let name = safe(&t.file.file_name).to_lowercase();
            if is_generic(split_ext(&name).0) {
                return None;
            }
            let rel = m.free.keys().find(|k| k.rsplit('/').next() == Some(name.as_str()))?.clone();
            let size = fs::metadata(join(&m.index.base, m.free.get(&rel)?)).ok()?.len();
            (size == t.file.file_size_bytes).then(|| m.take(&rel, false)).flatten()
        });
        (found, left)
    }
}

/// Where each file would be in every layout, by file id.
pub fn places(mode: Mode, roms: &[Rom], ticked: &HashSet<i64>) -> HashMap<i64, Vec<String>> {
    let mut out: HashMap<i64, Vec<String>> = HashMap::new();
    for layout in Layout::all() {
        // With folders for several files, the place depends on how many were ticked at the time.
        let now = targets(mode, layout, roms, &|_, f| ticked.contains(&f.id));
        for t in now.into_iter().chain(targets(mode, layout, roms, &|_, _| true)) {
            let places = out.entry(t.file.id).or_default();
            if !places.contains(&t.rel) {
                places.push(t.rel);
            }
        }
    }
    out
}

pub fn make(mode: Mode, layout: Layout, roms: &[Rom], picks: &Picks, index: &mut Index) -> Plan {
    let chosen: HashMap<i64, HashSet<i64>> =
        roms.iter().map(|r| (r.id, selected(mode, r, picks))).collect();
    let ticked = targets(mode, layout, roms, &|r, f| chosen[&r.id].contains(&f.id));
    let ticked_ids: HashSet<i64> = ticked.iter().map(|t| t.file.id).collect();
    let mut plan = Plan::default();
    let free = index.files.clone();
    plan.manifest.lists = index.manifest.lists.clone();
    let elsewhere = places(mode, roms, &ticked_ids);
    let mut m = Matcher { index, free, elsewhere };
    let (kept, missing) = m.run(ticked, true);

    // Versions that are not ticked but on the drive.
    let others = targets(mode, layout, roms, &|_, f| !ticked_ids.contains(&f.id));
    let (unticked, _) = m.run(others, false);

    let sha1 = |f: &RomFile| f.sha1().unwrap_or("").to_string();
    for (t, rel) in kept {
        plan.manifest.files.insert(m.index.from_root(&rel), sha1(t.file));
        // A difference in case only is the same place on FAT32.
        if !rel.eq_ignore_ascii_case(&t.rel) {
            plan.moves.push(Move { from: rel.clone(), to: t.rel });
        }
        plan.kept.push(Kept { rom_id: t.rom.id, file_id: t.file.id, rel });
    }
    for t in missing {
        plan.copy_size += t.file.file_size_bytes;
        plan.copy.push(Copy {
            rom_id: t.rom.id,
            file_id: t.file.id,
            title: t.rom.title().to_string(),
            name: t.file.file_name.clone(),
            rel: t.rel,
            size: t.file.file_size_bytes,
        });
    }
    for (t, rel) in unticked {
        plan.manifest.files.insert(m.index.from_root(&rel), sha1(t.file));
        plan.removable.push(Removable { rel, why: "not ticked".into(), file_id: Some(t.file.id) });
    }
    // What is left came from RomM earlier, or is the user's own.
    let earlier: Vec<(String, String)> =
        m.index.manifest.files.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    let prefix = m.index.from_root("");
    for (path, sha1) in earlier {
        let Some(rel) = path.strip_prefix(&prefix) else { continue };
        if let Some(rel) = m.take(rel, false).or_else(|| m.take(rel, true)) {
            plan.manifest.files.insert(m.index.from_root(&rel), sha1);
            // An empty collection is more likely a mistake than a wish to empty the drive.
            if !roms.is_empty() {
                let why = "not in this collection".into();
                plan.removable.push(Removable { rel, why, file_id: None });
            }
        }
    }
    plan.own = m.free.into_values().filter(|rel| !is_system(rel)).collect();
    plan
}
