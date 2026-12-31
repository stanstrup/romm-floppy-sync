//! Compares the picked versions with what is on the drive.

use crate::files::{exists, is_system, join, walk, MANIFEST, PART};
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
    /// RomM's ids of the same files. Not in manifests from before 0.6.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub ids: BTreeMap<String, i64>,
    /// The folder with the games, for devices where that is up to the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub games: Option<String>,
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

    pub fn insert(&mut self, path: String, sha1: String, id: Option<i64>) {
        match id {
            Some(id) => self.ids.insert(path.clone(), id),
            None => self.ids.remove(&path),
        };
        self.files.insert(path, sha1);
    }

    pub fn remove(&mut self, path: &str) -> Option<(String, Option<i64>)> {
        let id = self.ids.remove(path);
        self.files.remove(path).map(|sha1| (sha1, id))
    }

    /// Where the games are. Once known it stays the same, whatever folders come and go.
    fn games_dir(&self, mode: Mode, root: &Path) -> String {
        let usable = |g: &&String| !g.split('/').any(|p| p == "..") && join(root, g).is_dir();
        match self.games.as_ref().filter(usable) {
            Some(g) if mode == Mode::Everdrive => g.clone(),
            _ => mode.games_dir(root),
        }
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
        let mut manifest = Manifest::load(root);
        let prefix = manifest.games_dir(mode, root);
        manifest.games = (mode == Mode::Everdrive).then(|| prefix.clone());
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
        Ok(Index { base, prefix, files, hashes: HashMap::new(), manifest, earlier })
    }

    /// The folder with the games.
    pub fn base(&self) -> &Path {
        &self.base
    }

    fn size(&self, rel: &str) -> Option<u64> {
        fs::metadata(join(&self.base, rel)).ok().map(|m| m.len())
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
    /// Games that are on the drive, but not as RomM has them.
    pub differs: Vec<String>,
    #[serde(skip)]
    pub manifest: Manifest,
}

/// What the manifest knows about a path.
struct Known {
    rel: String,
    sha1: String,
    id: Option<i64>,
}

/// A file from RomM, and where it is on the drive.
struct Found<'t> {
    target: Target<'t>,
    rel: String,
    /// The manifest has another checksum for it, so RomM has replaced the file since.
    replaced: bool,
}

struct Matcher<'a> {
    mode: Mode,
    index: &'a mut Index,
    free: BTreeMap<String, String>,
    /// The manifest, by lower-case path below the games folder.
    known: BTreeMap<String, Known>,
    by_sha1: HashMap<String, Vec<String>>,
    by_id: HashMap<i64, Vec<String>>,
    /// Ids and checksums of all files that RomM has now.
    ids: HashSet<i64>,
    sha1s: HashSet<String>,
    /// Where files would be in the other layouts, by file id.
    elsewhere: HashMap<i64, Vec<String>>,
}

fn sha1_of(f: &RomFile) -> String {
    f.sha1().unwrap_or("").to_lowercase()
}

/// The entries below a folder.
fn below<'m, V>(map: &'m BTreeMap<String, V>, folder: &str) -> impl Iterator<Item = (&'m String, &'m V)> {
    let prefix = format!("{folder}/");
    map.range(prefix.clone()..).take_while(move |(k, _)| k.starts_with(&prefix))
}

pub fn is_below(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'))
}

impl<'a> Matcher<'a> {
    fn new(mode: Mode, roms: &[Rom], index: &'a mut Index, elsewhere: HashMap<i64, Vec<String>>) -> Matcher<'a> {
        let mut known = BTreeMap::new();
        let (mut by_sha1, mut by_id): (HashMap<_, Vec<_>>, HashMap<_, Vec<_>>) = Default::default();
        let prefix = index.from_root("");
        for (path, sha1) in &index.manifest.files {
            let Some(rel) = path.strip_prefix(&prefix) else { continue };
            let k = Known { rel: rel.into(), sha1: sha1.to_lowercase(), id: index.manifest.ids.get(path).copied() };
            if !k.sha1.is_empty() {
                by_sha1.entry(k.sha1.clone()).or_default().push(k.rel.clone());
            }
            if let Some(id) = k.id {
                by_id.entry(id).or_default().push(k.rel.clone());
            }
            known.insert(rel.to_lowercase(), k);
        }
        let files = || roms.iter().flat_map(|r| &r.files);
        Matcher {
            mode, free: index.files.clone(), index, known, by_sha1, by_id, elsewhere,
            ids: files().map(|f| f.id).collect(),
            sha1s: files().map(sha1_of).filter(|h| !h.is_empty()).collect(),
        }
    }

    /// Claim a file, or the files of an unpacked zip. Returns the path as it is on the drive.
    fn take(&mut self, rel: &str, folder: bool) -> Option<String> {
        let low = rel.to_lowercase();
        if !folder {
            return self.free.remove(&low);
        }
        // Other games can be in the same folder.
        let others: Vec<&String> = below(&self.known, &low).map(|(k, _)| k).collect();
        let inside: Vec<String> = below(&self.free, &low).map(|(k, _)| k)
            .filter(|k| !others.iter().any(|o| o == k || is_below(k, o)))
            .cloned().collect();
        let real = self.free.get(inside.first()?)?[..rel.len()].to_string();
        for k in inside {
            self.free.remove(&k);
        }
        Some(real)
    }

    /// The manifest says that this is the file.
    fn owns(&self, rel: &str, f: &RomFile) -> bool {
        let Some(k) = self.known.get(&rel.to_lowercase()) else { return false };
        let sha1 = sha1_of(f);
        match k.id {
            Some(id) => id == f.id && (k.sha1 == sha1 || k.sha1.is_empty() || sha1.is_empty()),
            None => !sha1.is_empty() && k.sha1 == sha1,
        }
    }

    /// The manifest says that this is another file, even if the name fits.
    fn is_other(&self, rel: &str, f: &RomFile) -> bool {
        let Some(k) = self.known.get(&rel.to_lowercase()) else { return false };
        let sha1 = sha1_of(f);
        match k.id {
            Some(id) if id == f.id => false, // perhaps replaced in RomM
            Some(id) if self.ids.contains(&id) => true,
            _ if k.sha1 == sha1 || k.sha1.is_empty() || sha1.is_empty() => false,
            id => id.is_some() || self.sha1s.contains(&k.sha1),
        }
    }

    /// Match files with what is on the drive, surest way first. A file never stands in for two.
    /// `ticked` files may also match by less certain signs.
    fn run<'t>(&mut self, targets: Vec<Target<'t>>, ticked: bool) -> (Vec<Found<'t>>, Vec<Target<'t>>) {
        let mut found = vec![];
        let ext = |t: &Target| suffix(&t.file.file_name);
        let is_zip = |t: &Target| ext(t) == ".zip";
        // Packed files have another size and checksum in RomM than on the drive.
        let plain = |t: &Target| !matches!(ext(t).as_str(), ".zip" | ".adz");
        let mut step = |m: &mut Self, left: Vec<Target<'t>>, sure: bool, f: &mut dyn FnMut(&mut Self, &Target<'t>) -> Option<String>| {
            let mut missing = vec![];
            for t in left {
                match f(m, &t) {
                    Some(rel) => {
                        let sha1 = sha1_of(t.file);
                        let replaced = !sure && !sha1.is_empty()
                            && m.known.get(&rel.to_lowercase()).is_some_and(|k| !k.sha1.is_empty() && k.sha1 != sha1);
                        found.push(Found { target: t, rel, replaced });
                    }
                    None => missing.push(t),
                }
            }
            missing
        };
        // 1. Where the manifest says it is, first of all if it belongs there.
        let left = step(self, targets, true, &mut |m, t| if m.owns(&t.rel, t.file) { m.take(&t.rel, is_zip(t)) } else { None });
        let left = step(self, left, true, &mut |m, t| {
            let places = [m.by_id.get(&t.file.id), m.by_sha1.get(&sha1_of(t.file))];
            let places: Vec<String> = places.into_iter().flatten().flatten().filter(|rel| m.owns(rel, t.file)).cloned().collect();
            places.iter().find_map(|rel| m.take(rel, is_zip(t)))
        });
        // 2. Where it belongs. What came out of a zip cannot be recognised, so only the manifest
        // tells it apart from a folder of the user.
        let left = step(self, left, false, &mut |m, t| {
            let certain = m.known.contains_key(&t.rel.to_lowercase())
                || plain(t) && m.index.size(&t.rel) == Some(t.file.file_size_bytes);
            if is_zip(t) || !(ticked || certain) || m.is_other(&t.rel, t.file) { None } else { m.take(&t.rel, false) }
        });
        // 3. Another copy of the same file.
        let left = step(self, left, true, &mut |m, t| {
            m.by_sha1.get(&sha1_of(t.file)).cloned()?.iter().find_map(|rel| m.take(rel, is_zip(t)))
        });
        // 4. Where another layout puts it. Games that save do not change the size of a disk.
        let left = step(self, left, false, &mut |m, t| {
            if is_zip(t) {
                return None;
            }
            m.elsewhere.get(&t.file.id).cloned()?.iter().find_map(|rel| {
                let fits = if plain(t) { m.index.size(m.free.get(&rel.to_lowercase())?) == Some(t.file.file_size_bytes) }
                    else { ticked || m.known.contains_key(&rel.to_lowercase()) };
                if fits && !m.is_other(rel, t.file) { m.take(rel, false) } else { None }
            })
        });
        // 5. By its contents, now or in an earlier backup.
        let sizes: HashSet<u64> = left.iter().filter(|t| plain(t)).map(|t| t.file.file_size_bytes).collect();
        let mut contents: HashMap<String, Vec<String>> = HashMap::new();
        if !sizes.is_empty() {
            for rel in self.free.values() {
                for sha1 in self.index.checksums(rel, &sizes) {
                    contents.entry(sha1).or_default().push(rel.clone());
                }
            }
        }
        let left = step(self, left, true, &mut |m, t| {
            let paths = contents.get(&sha1_of(t.file)).filter(|_| plain(t))?;
            paths.iter().find_map(|rel| m.take(rel, false))
        });
        if !ticked {
            return (found, left);
        }
        // 6. By a name that says which game it is: a disk that changed before the first backup.
        let left = step(self, left, false, &mut |m, t| {
            let name = safe(&t.file.file_name).to_lowercase();
            if is_generic(split_ext(&name).0) {
                return None;
            }
            let rel = m.free.keys().find(|k| k.rsplit('/').next() == Some(name.as_str()) && !m.is_other(k, t.file))?.clone();
            let size = m.index.size(m.free.get(&rel)?);
            (size == Some(t.file.file_size_bytes)).then(|| m.take(&rel, false)).flatten()
        });
        (found, left)
    }

    /// The manifest entry for a match.
    fn remember(&self, manifest: &mut Manifest, f: &Found) {
        let known = self.known.get(&f.rel.to_lowercase());
        let sha1 = sha1_of(f.target.file);
        let (sha1, id) = match known {
            // Keep what was really copied.
            Some(k) if f.replaced => (k.sha1.clone(), k.id),
            Some(k) if sha1.is_empty() => (k.sha1.clone(), Some(f.target.file.id)),
            _ => (sha1, Some(f.target.file.id)),
        };
        manifest.insert(self.index.from_root(&f.rel), sha1, id);
    }

    /// Damaged, or not the version that RomM has now.
    fn differs(&self, f: &Found) -> bool {
        let packed = matches!(suffix(&f.target.file.file_name).as_str(), ".zip" | ".adz");
        let want = f.target.file.file_size_bytes;
        // Some devices make a disk image bigger when they write to it.
        let wrong = |size: u64| size < want || size != want && !self.mode.saves_in_games();
        f.replaced || !packed && self.index.size(&f.rel).is_some_and(wrong)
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

/// Whether something else is where a game should move to, and stays there.
fn is_blocked(files: &BTreeMap<String, String>, leaving: &[String], from: &str, to: &str) -> bool {
    let (from, to) = (from.to_lowercase(), to.to_lowercase());
    let there = files.contains_key(&to).then_some(&to).into_iter().chain(below(files, &to).map(|(k, _)| k));
    there.filter(|k| **k != from && !is_below(k, &from))
        .any(|k| !leaving.iter().any(|l| l == k || is_below(k, l)))
}

pub fn make(mode: Mode, layout: Layout, roms: &[Rom], picks: &Picks, index: &mut Index) -> Plan {
    let chosen: HashMap<i64, HashSet<i64>> =
        roms.iter().map(|r| (r.id, selected(mode, r, picks))).collect();
    let ticked = targets(mode, layout, roms, &|r, f| chosen[&r.id].contains(&f.id));
    let ticked_ids: HashSet<i64> = ticked.iter().map(|t| t.file.id).collect();
    let mut plan = Plan::default();
    plan.manifest.lists = index.manifest.lists.clone();
    plan.manifest.games = index.manifest.games.clone();
    let elsewhere = places(mode, roms, &ticked_ids);
    let mut m = Matcher::new(mode, roms, index, elsewhere);
    let (kept, missing) = m.run(ticked, true);

    // Versions that are not ticked but on the drive.
    let others = targets(mode, layout, roms, &|_, f| !ticked_ids.contains(&f.id));
    let (unticked, _) = m.run(others, false);

    for f in kept {
        m.remember(&mut plan.manifest, &f);
        if m.differs(&f) {
            plan.differs.push(f.rel.clone());
        }
        // A difference in case only is the same place on FAT32.
        if !f.rel.eq_ignore_ascii_case(&f.target.rel) {
            plan.moves.push(Move { from: f.rel.clone(), to: f.target.rel });
        }
        plan.kept.push(Kept { rom_id: f.target.rom.id, file_id: f.target.file.id, rel: f.rel });
    }
    plan.differs.sort();
    let leaving: Vec<String> = plan.moves.iter().map(|m| m.from.to_lowercase()).collect();
    plan.moves.retain(|mv| !is_blocked(&m.index.files, &leaving, &mv.from, &mv.to));
    for t in missing {
        let mut rel = t.rel;
        if exists(&join(&m.index.base, &rel)) {
            // Something else has that name, so this one gets the name it would have beside it.
            let at = rel.len() - if suffix(&t.file.file_name) == ".zip" { 0 } else { split_ext(&rel).1.len() };
            rel.insert_str(at, &format!(" ({})", t.file.id));
        }
        plan.copy_size += t.file.file_size_bytes;
        plan.copy.push(Copy {
            rom_id: t.rom.id,
            file_id: t.file.id,
            title: t.rom.title().to_string(),
            name: t.file.file_name.clone(),
            rel,
            size: t.file.file_size_bytes,
        });
    }
    for f in unticked {
        m.remember(&mut plan.manifest, &f);
        plan.removable.push(Removable { rel: f.rel, why: "not ticked".into(), file_id: Some(f.target.file.id) });
    }
    // What is left came from RomM earlier, or is the user's own.
    let earlier: Vec<(String, String, Option<i64>)> =
        m.known.values().map(|k| (k.rel.clone(), k.sha1.clone(), k.id)).collect();
    for (rel, sha1, id) in earlier {
        if let Some(rel) = m.take(&rel, false).or_else(|| m.take(&rel, true)) {
            plan.manifest.insert(m.index.from_root(&rel), sha1, id);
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
