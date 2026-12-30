//! Swap lists for the Pi1541: a .lst file that puts all disks of a game in the drive at once, so
//! that its buttons can change disks.
//!
//! The format is what the Pi1541's FileBrowser.cpp reads: one file name per line, in the folder of
//! the list. Only lists made here are ever changed. The manifest knows which those are.

use crate::files::{exists, join, replace, write_new};
use crate::names::{split_ext, suffix};
use crate::plan::Manifest;
use crate::romm::sha1_hex;
use anyhow::Result;
use regex::Regex;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::LazyLock;

/// Types that the Pi1541 takes from a list. It skips .d81.
const LISTED: &[&str] = &[".d64", ".g64", ".nib", ".nbz"];
/// Longer lists are cut off by the Pi1541.
const MAX_LIST: usize = 8000;

static MARKER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:disk|disc|side|part|track)[ _-]*(?:(\d{1,2})([a-z])?|([a-z]))(?:[^a-z0-9]|$)").unwrap()
});
/// Names that only say what is on the disk, in the order in which games ask for them.
const PLAIN: &[&str] = &["boot", "program", "game", "story", "disk", "disc", "side", "data", "character", "characters", "save", "saves", "blank"];
static PLAIN_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"^({})(?:[ _-]?disk)?[ _-]*(\d{{1,2}})?([a-z])?$", PLAIN.join("|"))).unwrap()
});
static TAGS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[[^\]]*\]|\([^)]*\)").unwrap());

type Order = Vec<(u32, u32)>;

fn number(text: &str) -> u32 {
    text.parse().unwrap_or_else(|_| text.bytes().next().map_or(0, |b| u32::from(b.to_ascii_lowercase() - b'a') + 1))
}

/// What the disks of a set have in common, and where this one goes. For "Game (Disk 1 Side B)[x]".
fn marked(name: &str) -> Option<(String, Order)> {
    let (stem, ext) = split_ext(name);
    let found: Vec<_> = MARKER.captures_iter(stem).collect();
    let order = found.iter().map(|c| {
        let part = |i: usize| c.get(i).map_or(0, |m| number(m.as_str()));
        (part(1) + part(3), part(2))
    });
    let (first, last) = (found.first()?.get(0)?.start(), found.last()?.iter().flatten().skip(1).last()?.end());
    let tags: String = TAGS.find_iter(&stem[last..]).map(|m| m.as_str()).collect();
    Some((format!("{}\0{tags}{ext}", stem[..first].trim_end()).to_lowercase(), order.collect()))
}

/// The same for names without "disk" or "side", such as "Game_a" and "Game_b".
fn lettered(name: &str) -> Vec<(String, Order)> {
    let (stem, ext) = split_ext(name);
    let mut out = vec![];
    let mut start = 0;
    for part in stem.split_inclusive([' ', '_', '-']) {
        let token = part.trim_end_matches([' ', '_', '-']);
        let single = token.len() == 1 && token.as_bytes()[0].is_ascii_alphabetic();
        if start > 0 && (single || (1..=2).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_digit())) {
            let common = format!("{}\0{}{ext}", &stem[..start], &stem[start + token.len()..]);
            out.push((common.to_lowercase(), vec![(number(token), 0)]));
        }
        start += part.len();
    }
    out
}

/// For names such as "Boot", "Disk2" and "Saves", that may follow the title of the game.
fn plain(title: &str, name: &str) -> Option<(usize, u32, u32)> {
    let stem = split_ext(name).0.to_lowercase();
    let stem = stem.strip_prefix(&title.to_lowercase()).map_or(stem.as_str(), |s| s.trim_start());
    let c = PLAIN_NAME.captures(stem)?;
    let part = |i: usize| c.get(i).map_or(0, |m| number(m.as_str()));
    Some((PLAIN.iter().position(|p| *p == &c[1])?, part(2), part(3)))
}

/// Find the disks that belong together among the files of one game, in the order to use them.
pub fn sets(title: &str, names: &[&str]) -> Vec<Vec<String>> {
    let mut left: Vec<&str> = names.iter().copied().filter(|n| {
        LISTED.contains(&suffix(n).as_str()) && n.is_ascii() && !n.starts_with(['#', '/', ';'])
    }).collect();
    let mut out = vec![];
    for ext in LISTED {
        let mut set: Vec<_> = left.iter().filter(|n| suffix(n) == *ext).filter_map(|n| Some((plain(title, n)?, *n))).collect();
        if set.len() > 1 {
            set.sort();
            left.retain(|n| !set.iter().any(|(_, name)| name == n));
            out.push(set.into_iter().map(|(_, n)| n.to_string()).collect());
        }
    }
    loop {
        let mut groups: BTreeMap<String, Vec<(Order, &str)>> = BTreeMap::new();
        for &name in &left {
            for (common, order) in marked(name).map_or_else(|| lettered(name), |m| vec![m]) {
                groups.entry(common).or_default().push((order, name));
            }
        }
        groups.retain(|_, g| g.iter().any(|(order, _)| *order != g[0].0));
        let Some(mut best) = groups.into_values().max_by_key(Vec::len) else { break };
        best.sort();
        left.retain(|n| !best.iter().any(|(_, name)| name == n));
        out.push(best.into_iter().map(|(_, n)| n.to_string()).collect());
    }
    out.sort();
    out
}

/// The zero ends the text for the Pi1541. Without it, what is left of a longer list that was used
/// before could add disks of another game.
fn contents(disks: &[String]) -> Vec<u8> {
    let mut text = disks.iter().map(|d| format!("{d}\r\n")).collect::<String>();
    text.push('\0');
    text.into_bytes()
}

fn listed(data: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(data).split(['\r', '\n', '\0']).filter(|l| !l.is_empty()).map(String::from).collect()
}

fn split_dir(rel: &str) -> (&str, &str) {
    rel.rsplit_once('/').unwrap_or(("", rel))
}

/// Make the lists for games that are on the drive: the name of each, and its files. All paths are
/// below `root`. Returns how many lists changed.
pub fn update(root: &Path, games: &[(String, Vec<String>)], manifest: &mut Manifest) -> Result<usize> {
    let mut wanted: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (title, files) in games {
        let mut dirs: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (dir, name) in files.iter().map(|f| split_dir(f)) {
            dirs.entry(dir).or_default().push(name);
        }
        for (dir, names) in dirs {
            let sets = sets(title, &names);
            let one = sets.len() == 1;
            for disks in sets.into_iter().filter(|s| contents(s).len() < MAX_LIST) {
                let name = if one { title.as_str() } else { split_ext(&disks[0]).0 };
                wanted.insert(format!("{dir}/{name}.lst").trim_start_matches('/').to_string(), disks);
            }
        }
    }
    let ours = |manifest: &Manifest, rel: &str, data: &[u8]| manifest.lists.get(rel) == Some(&sha1_hex(data));
    let mut changed = 0;
    for (rel, disks) in &wanted {
        let (path, data) = (join(root, rel), contents(disks));
        if exists(&path) {
            let old = fs::read(&path)?;
            if old != data {
                if !ours(manifest, rel, &old) {
                    manifest.lists.remove(rel);
                    continue; // the user's own
                }
                replace(&path, &data)?;
                changed += 1;
            }
        } else {
            write_new(&path, &data)?;
            changed += 1;
        }
        manifest.lists.insert(rel.clone(), sha1_hex(&data));
    }
    // Lists whose disks are gone, or that another list has replaced.
    let old: Vec<String> = manifest.lists.keys().filter(|rel| !wanted.contains_key(*rel)).cloned().collect();
    for rel in old {
        let path = join(root, &rel);
        let Ok(data) = fs::read(&path) else {
            manifest.lists.remove(&rel);
            continue;
        };
        if !ours(manifest, &rel, &data) {
            manifest.lists.remove(&rel);
            continue;
        }
        let (dir, disks) = (split_dir(&rel).0, listed(&data));
        let gone = disks.iter().any(|d| !exists(&join(root, &format!("{dir}/{d}"))));
        let replaced = wanted.iter().any(|(other, new)| {
            let new: HashSet<&String> = new.iter().collect();
            split_dir(other).0 == dir && disks.iter().all(|d| new.contains(d))
        });
        if gone || replaced {
            fs::remove_file(&path)?;
            manifest.lists.remove(&rel);
            changed += 1;
            if let Some(parent) = path.parent() {
                let _ = fs::remove_dir(parent); // only works if it is empty
            }
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_sets() {
        let check = |names: &[&str], want: &[&[&str]]| assert_eq!(sets("Elvira", names), want, "{names:?}");
        check(&["Robocop side B.d64", "Robocop side A.d64"], &[&["Robocop side A.d64", "Robocop side B.d64"]]);
        check(&["Disk10.d64", "Disk2.d64", "Disk1.d64"], &[&["Disk1.d64", "Disk2.d64", "Disk10.d64"]]);
        check(&["X (Disk 1 Side B).d64", "X (Disk 2 Side A).d64", "X (Disk 1 Side A).d64"],
              &[&["X (Disk 1 Side A).d64", "X (Disk 1 Side B).d64", "X (Disk 2 Side A).d64"]]);
        check(&["Disk1B-Surface.d64", "Disk1A-Dungeon.d64"], &[&["Disk1A-Dungeon.d64", "Disk1B-Surface.d64"]]);
        check(&["Saves.d64", "Disk2.d64", "Disk1.d64", "Boot.d64", "Docs.d64"], &[&["Boot.d64", "Disk1.d64", "Disk2.d64", "Saves.d64"]]);
        check(&["Elvira Saves.d64", "Elvira Game.d64"], &[&["Elvira Game.d64", "Elvira Saves.d64"]]);
        check(&["Disk1.d64", "Flicker Free.d64"], &[]);
        // Two versions of a game with two sides each.
        check(&["G (Side A)[cr X].d64", "G (Side B)[cr X].d64", "G (Side A).d64", "G (Side B).d64"],
              &[&["G (Side A).d64", "G (Side B).d64"], &["G (Side A)[cr X].d64", "G (Side B)[cr X].d64"]]);
        // Without the word.
        check(&["OIL-2.D64", "OIL-1.D64"], &[&["OIL-1.D64", "OIL-2.D64"]]);
        check(&["gp_nec_street_rod_b.d64", "gp_nec_street_rod_a.d64"], &[&["gp_nec_street_rod_a.d64", "gp_nec_street_rod_b.d64"]]);
        check(&["Winter Games B - Megabyte.d64", "Winter Games A - Megabyte.d64"],
              &[&["Winter Games A - Megabyte.d64", "Winter Games B - Megabyte.d64"]]);
        // Versions of one disk, other types, and names the Pi1541 may not find.
        check(&["Game v1.1.d64", "Game v1.2.d64", "Game +3.d64", "Game.d64", "Game [a2].d64", "Game_1987_81.d64"], &[]);
        check(&["Game side A.d81", "Game side B.d81"], &[]);
        check(&["Spil æ side A.d64", "Spil æ side B.d64"], &[]);
        check(&["Game side A.d64", "Game side A.g64"], &[]);
    }
}
