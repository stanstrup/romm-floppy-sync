//! File names: making them safe, and reading what TOSEC names say about a disk.

use crate::mode::Mode;
use crate::romm::{Rom, RomFile};
use regex::Regex;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::LazyLock;

/// TOSEC language and country codes to leave out. No code means English; M2, M3... is multi.
const FOREIGN: &[&str] = &[
    "de", "at", "fr", "es", "it", "nl", "be", "pt", "br", "se", "sv", "no", "fi", "pl", "cz",
    "cs", "sk", "hu", "gr", "el", "ru", "jp", "ja", "tr", "yu", "hr", "sl", "si", "ro", "bg",
    "cn", "zh", "kr", "ko",
];

macro_rules! re {
    ($name:ident, $pattern:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($pattern).unwrap());
    };
}
re!(ILLEGAL, r#"[<>:"/\\|?*\x00-\x1f]"#);
re!(RESERVED, r"(?i)^(con|prn|aux|nul|com\d|lpt\d)(\..*)?$");
re!(TRANSLATION, r"\[tr ([a-z]{2}(?:-[a-z]{2})*)\b");
re!(CODES, r"\(([A-Z]{2}(?:-[A-Z]{2})*|[a-z]{2}(?:-[a-z]{2})*)\)");
re!(FLAGS, r"\[([^\]]*)\]");
re!(BROKEN, r"^[bou]\d*( |$)");
re!(VIRUS, r"^v\d*( |$)");
re!(ALTERNATE, r"^a(\d*)( |$)");
re!(HACK, r"^h\d*( |$)");
re!(
    GENERIC,
    r"(?i)^(disk|disc|side|game|program|boot|data|data disk|saves?|characters?|blank)?[ _-]*\d*[a-z]?$"
);

/// Split into stem and extension. The extension keeps its dot and its case.
pub fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if !name[..i].chars().all(|c| c == '.') => name.split_at(i),
        _ => (name, ""),
    }
}

/// Lower-case extension with its dot, or "".
pub fn suffix(name: &str) -> String {
    split_ext(name).1.to_lowercase()
}

fn trim_end(name: &str) -> &str {
    name.trim_end_matches(['.', ' '])
}

/// Make a name valid on FAT32, and free of path components.
pub fn safe(name: &str) -> String {
    let name = ILLEGAL.replace_all(name, "_");
    let name = trim_end(name.trim());
    if name.is_empty() || RESERVED.is_match(name) {
        format!("_{name}")
    } else {
        name.to_string()
    }
}

/// True for names like "Disk1" that do not say which game it is.
pub fn is_generic(stem: &str) -> bool {
    GENERIC.is_match(stem)
}

/// True if the TOSEC name says the disk is only in languages other than English or Danish.
pub fn is_foreign(name: &str) -> bool {
    let stem = split_ext(name).0;
    let foreign = |code: &str| FOREIGN.contains(&code.to_lowercase().as_str());
    if let Some(m) = TRANSLATION.captures(stem) {
        return m[1].split('-').all(foreign);
    }
    let codes: Vec<&str> = CODES.captures_iter(stem).map(|c| c.get(1).unwrap().as_str()).collect();
    // A (de) language beats a (DE) country.
    let lower: Vec<&str> =
        codes.iter().copied().filter(|c| c.starts_with(|x: char| x.is_lowercase())).collect();
    let codes = if lower.is_empty() { codes } else { lower };
    !codes.is_empty() && codes.iter().flat_map(|c| c.split('-')).all(foreign)
}

struct Disk<'a> {
    /// Broken, virus, number of the alternate dump, id: lower is better.
    rank: (bool, bool, u32, i64),
    kind: Vec<&'a str>,
    file: &'a RomFile,
}

/// Why a disk is left out by default, for disks that have a clearly better version.
///
/// Uses the TOSEC flags in the names: \[b\] bad dump, \[o\]/\[u\] over/under dump, \[v\] virus,
/// \[a\] alternate dump, \[h\] hack, \[cr\] crack. Files are only compared when everything
/// before the flags matches (title, version, language, disk number), and the best copy of
/// each disk always stays, even if it is flawed.
pub fn inferior(files: &[&RomFile]) -> HashMap<i64, &'static str> {
    let mut groups: HashMap<String, Vec<Disk>> = HashMap::new();
    for &file in files {
        let stem = split_ext(&file.file_name).0;
        let flags: Vec<&str> =
            FLAGS.captures_iter(stem).map(|c| c.get(1).unwrap().as_str()).collect();
        let broken = flags.iter().any(|x| BROKEN.is_match(x));
        let virus = flags.iter().any(|x| VIRUS.is_match(x));
        let alternate = flags
            .iter()
            .filter_map(|x| ALTERNATE.captures(x))
            .map(|c| c[1].parse().unwrap_or(1))
            .max()
            .unwrap_or(0);
        let kind = flags
            .into_iter()
            .filter(|x| !BROKEN.is_match(x) && !VIRUS.is_match(x) && !ALTERNATE.is_match(x))
            .collect();
        let key = stem.split('[').next().unwrap_or("").trim().to_lowercase();
        let rank = (broken, virus, alternate, file.id);
        groups.entry(key).or_default().push(Disk { rank, kind, file });
    }

    let mut out = HashMap::new();
    for group in groups.values_mut() {
        group.sort_by_key(|d| d.rank);
        let flawless = !group[0].rank.0 && !group[0].rank.1;
        let mut best: BTreeSet<Vec<&str>> = BTreeSet::new();
        let mut hashes: HashSet<&str> = HashSet::new();
        for d in group.iter() {
            let (broken, virus, alternate, _) = d.rank;
            let sha1 = d.file.sha1();
            let reason = if flawless && broken {
                "bad dump"
            } else if flawless && virus {
                "virus"
            } else if sha1.is_some_and(|h| hashes.contains(h)) {
                "identical copy"
            } else if best.contains(&d.kind) && (broken || virus || alternate > 0) {
                "alternate dump"
            } else {
                best.insert(d.kind.clone());
                hashes.extend(sha1);
                continue;
            };
            out.insert(d.file.id, reason);
        }
        for d in group.iter() {
            let plain: Vec<&str> = d.kind.iter().copied().filter(|x| !HACK.is_match(x)).collect();
            if !out.contains_key(&d.file.id)
                && plain != d.kind
                && best.contains(&plain)
                && plain.iter().any(|x| x.starts_with("cr"))
            {
                out.insert(d.file.id, "re-branded crack");
            }
        }
    }
    out
}

/// Folder name on the drive for each game, by RomM id.
pub fn game_folders(mode: Mode, roms: &[Rom]) -> HashMap<i64, String> {
    let mut sorted: Vec<&Rom> = roms.iter().collect();
    sorted.sort_by_key(|r| r.id);
    let (mut used, mut out) = (HashSet::new(), HashMap::new());
    for rom in sorted {
        let ext = suffix(&rom.fs_name);
        let known = mode.is_playable(&ext) || mode.unsupported().contains(&ext.as_str());
        let name = if known { split_ext(&rom.fs_name).0 } else { &rom.fs_name };
        let mut folder = safe(name);
        if used.contains(&folder.to_lowercase()) {
            folder += &format!(" ({})", rom.id);
        }
        used.insert(folder.to_lowercase());
        out.insert(rom.id, folder);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(id: i64, name: &str) -> RomFile {
        RomFile { id, file_name: name.into(), ..Default::default() }
    }

    fn reasons(names: &[&str]) -> Vec<Option<&'static str>> {
        let files: Vec<RomFile> = names.iter().enumerate().map(|(i, n)| file(i as i64, n)).collect();
        let out = inferior(&files.iter().collect::<Vec<_>>());
        (0..names.len() as i64).map(|i| out.get(&i).copied()).collect()
    }

    #[test]
    fn safe_names() {
        assert_eq!(safe("a/b:c?.adf"), "a_b_c_.adf");
        assert_eq!(safe("../..\\x"), ".._.._x");
        assert_eq!(safe(".."), "_");
        assert_eq!(safe("con.adf"), "_con.adf");
        assert_eq!(safe(" name. "), "name");
        assert_eq!(split_ext(".hidden"), (".hidden", ""));
        assert_eq!(suffix("A.D64"), ".d64");
    }

    #[test]
    fn languages() {
        assert!(is_foreign("Game (1990)(X)(DE).adf"));
        assert!(is_foreign("Game (1990)(X)[tr es].adf"));
        assert!(is_foreign("Game (1990)(X)(de-fr).adf"));
        assert!(!is_foreign("Game (1990)(X)(DE)(en).adf"));
        assert!(!is_foreign("Game (1990)(X)(M3).adf"));
        assert!(!is_foreign("Game (1990)(X)(en-de).adf"));
        assert!(!is_foreign("Game (1990)(X)(DK).adf"));
        assert!(!is_foreign("Game (1990)(X).adf"));
    }

    #[test]
    fn worse_versions() {
        assert_eq!(
            reasons(&["G (X)[cr A].adf", "G (X)[cr A][b].adf", "G (X)[cr A][a].adf",
                      "G (X)[cr A][v Y].adf", "G (X)[cr A][h Z].adf", "G (X)[cr B].adf"]),
            [None, Some("bad dump"), Some("alternate dump"), Some("virus"),
             Some("re-branded crack"), None]
        );
        // The only copy always stays, however bad.
        assert_eq!(reasons(&["G (Disk 1 of 2)[b].adf", "G (Disk 2 of 2).adf"]), [None, None]);
    }

    #[test]
    fn generic_names() {
        for n in ["Disk1", "disk 2", "Side A", "1", "Saves", "Data Disk"] {
            assert!(is_generic(n), "{n}");
        }
        for n in ["Tapper", "Diskworld", "Side Arms"] {
            assert!(!is_generic(n), "{n}");
        }
    }
}
