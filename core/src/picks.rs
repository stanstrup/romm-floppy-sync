//! Which versions of a game to copy: the default, and the user's picks kept in a RomM note.

use crate::mode::Mode;
use crate::names::{inferior, is_foreign, suffix};
use crate::romm::{Note, Rom, RomFile};
use regex::Regex;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

const NONE: &str = "(none)";
static BULLET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*[-*+]\s+").unwrap());

/// Picked file ids per game. A game that is not in here gets the default.
pub type Picks = HashMap<i64, HashSet<i64>>;

/// Files the emulator can use, in RomM's order.
pub fn playable(mode: Mode, rom: &Rom) -> Vec<&RomFile> {
    let mut files: Vec<&RomFile> = rom
        .files
        .iter()
        .filter(|f| !rom.missing_from_fs && !f.missing_from_fs && mode.is_playable(&suffix(&f.file_name)))
        .collect();
    files.sort_by_key(|f| f.id);
    files
}

/// Files that start unticked, with the reason.
pub fn left_out(mode: Mode, rom: &Rom) -> HashMap<i64, &'static str> {
    if mode != Mode::Gotek {
        return HashMap::new(); // only Amiga names follow TOSEC
    }
    let (foreign, wanted): (Vec<_>, Vec<_>) =
        playable(mode, rom).into_iter().partition(|f| is_foreign(&f.file_name));
    let mut out = inferior(&wanted);
    out.extend(foreign.iter().map(|f| (f.id, "other language")));
    out
}

pub fn selected(mode: Mode, rom: &Rom, picks: &Picks) -> HashSet<i64> {
    let files = playable(mode, rom);
    match picks.get(&rom.id) {
        Some(p) => files.iter().map(|f| f.id).filter(|id| p.contains(id)).collect(),
        None => {
            let out = left_out(mode, rom);
            files.iter().map(|f| f.id).filter(|id| !out.contains_key(id)).collect()
        }
    }
}

/// The content of a note: one file name per line, as a Markdown list.
pub fn to_note(files: &[&RomFile]) -> String {
    if files.is_empty() {
        return format!("- {NONE}");
    }
    files.iter().map(|f| format!("- `{}`", f.file_name)).collect::<Vec<_>>().join("\n")
}

/// Lines of the note for this mode, or None if there is none. Only private notes, which are
/// always the user's own. A public one may be someone else's.
pub fn note_lines(mode: Mode, notes: &[Note]) -> Option<Vec<String>> {
    let found: Vec<&Note> = notes
        .iter()
        .filter(|n| !n.is_public && n.title.trim().eq_ignore_ascii_case(mode.note_title()))
        .collect();
    if found.is_empty() {
        return None;
    }
    let lines = found.iter().flat_map(|n| n.content.lines());
    Some(
        lines
            .map(|l| BULLET.replace(l, "").trim().trim_matches('`').trim().to_string())
            .filter(|l| !l.is_empty() && l != NONE)
            .collect(),
    )
}

/// File names in notes may use * and ?. Names are full of [brackets], so those are literal.
fn matches(name: &str, pattern: &str) -> bool {
    let p = regex::escape(pattern).replace(r"\*", ".*").replace(r"\?", ".");
    Regex::new(&format!("(?is)^{p}$")).is_ok_and(|r| r.is_match(name))
}

/// Read the picks from a note. Also returns the lines that match no file.
pub fn from_note(mode: Mode, rom: &Rom, lines: &[String]) -> (HashSet<i64>, Vec<String>) {
    let files = playable(mode, rom);
    let mut ids = HashSet::new();
    let mut unmatched = vec![];
    for line in lines {
        let found: Vec<i64> =
            files.iter().filter(|f| matches(&f.file_name, line)).map(|f| f.id).collect();
        if found.is_empty() {
            unmatched.push(line.clone());
        }
        ids.extend(found);
    }
    (ids, unmatched)
}

/// Picked files that the server has lost for now. They stay in the note, so that they are still
/// picked when they come back.
pub fn away(mode: Mode, rom: &Rom, lines: &[String]) -> Vec<RomFile> {
    let lost = |f: &&RomFile| rom.missing_from_fs || f.missing_from_fs;
    rom.files.iter().filter(lost)
        .filter(|f| mode.is_playable(&suffix(&f.file_name)) && lines.iter().any(|l| matches(&f.file_name, l)))
        .cloned().collect()
}

#[derive(Debug, Clone, Serialize)]
pub struct FileView {
    pub id: i64,
    pub name: String,
    pub size: u64,
    pub ticked: bool,
    /// Why it starts unticked, if it does.
    pub reason: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GameView {
    pub id: i64,
    pub title: String,
    pub has_cover: bool,
    /// The user has picked versions, so there is a note in RomM.
    pub picked: bool,
    pub files: Vec<FileView>,
    /// Files the emulator cannot load, or that the server has lost.
    pub unusable: Vec<String>,
    pub warnings: Vec<String>,
}

pub fn view(mode: Mode, rom: &Rom, picks: &Picks, unmatched: &[String]) -> GameView {
    let (chosen, out) = (selected(mode, rom, picks), left_out(mode, rom));
    let files: Vec<FileView> = playable(mode, rom)
        .into_iter()
        .map(|f| FileView {
            id: f.id,
            name: f.file_name.clone(),
            size: f.file_size_bytes,
            ticked: chosen.contains(&f.id),
            reason: out.get(&f.id).copied(),
        })
        .collect();
    let mut unusable = vec![];
    for f in &rom.files {
        let ext = suffix(&f.file_name);
        if mode.unsupported().contains(&ext.as_str()) {
            unusable.push(format!("{} ({} cannot load {ext} files)", f.file_name, mode.emulator()));
        } else if (rom.missing_from_fs || f.missing_from_fs) && mode.is_playable(&ext) {
            unusable.push(format!("{} (missing on the RomM server)", f.file_name));
        }
    }
    let picked = picks.contains_key(&rom.id);
    let mut warnings: Vec<String> =
        unmatched.iter().map(|l| format!("\"{l}\" in the RomM note matches no file")).collect();
    if files.is_empty() {
        warnings.push(format!("No file that {} can load", mode.emulator()));
    } else if chosen.is_empty() && !picked {
        warnings.push("No English or Danish version".into());
    }
    GameView {
        id: rom.id,
        title: rom.title().to_string(),
        has_cover: rom.path_cover_small.as_deref().is_some_and(|p| !p.is_empty()),
        picked,
        files,
        unusable,
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rom() -> Rom {
        let names = ["Robo +2 [Pure - Twins].d64", "Robo_1992.d81", "Robo.crt", "manual.pdf"];
        Rom {
            id: 1,
            fs_name: "Robo".into(),
            files: names
                .iter()
                .enumerate()
                .map(|(i, n)| RomFile { id: i as i64, file_name: n.to_string(), ..Default::default() })
                .collect(),
            ..Default::default()
        }
    }

    fn note(content: &str, title: &str, is_public: bool) -> Note {
        Note { id: 1, title: title.into(), content: content.into(), is_public }
    }

    fn read(content: &str) -> (Vec<i64>, Vec<String>) {
        let lines = note_lines(Mode::Pi1541, &[note(content, " PI1541", false)]).unwrap();
        let (ids, bad) = from_note(Mode::Pi1541, &rom(), &lines);
        let mut ids: Vec<i64> = ids.into_iter().collect();
        ids.sort();
        (ids, bad)
    }

    #[test]
    fn notes_round_trip() {
        let rom = rom();
        let files = playable(Mode::Pi1541, &rom);
        assert_eq!(files.len(), 2);
        assert_eq!(read(&to_note(&files)), (vec![0, 1], vec![]));
        assert_eq!(read(&to_note(&files[..1])), (vec![0], vec![]));
        assert_eq!(read(&to_note(&[])), (vec![], vec![]));
    }

    #[test]
    fn handwritten_notes() {
        assert_eq!(read("*.d64"), (vec![0], vec![]));
        assert_eq!(read("* `*.D81`\n\nnope?"), (vec![1], vec!["nope?".to_string()]));
        assert!(note_lines(Mode::Pi1541, &[note("x", "other", false)]).is_none());
        // A public note may belong to someone else.
        let both = [note("*.d81", "pi1541", true), note("*.d64", "pi1541", false)];
        assert_eq!(note_lines(Mode::Pi1541, &both).unwrap(), ["*.d64"]);
        assert!(note_lines(Mode::Pi1541, &both[..1]).is_none());
    }

    #[test]
    fn picks_survive_a_file_that_is_missing_for_a_while() {
        let mut rom = rom();
        rom.files[1].missing_from_fs = true;
        let names = |lines: &[&str]| -> Vec<i64> {
            let lines: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
            away(Mode::Pi1541, &rom, &lines).iter().map(|f| f.id).collect()
        };
        assert_eq!(names(&["Robo_1992.d81", "Robo +2 [Pure - Twins].d64"]), [1]);
        assert_eq!(names(&["*.d8?"]), [1]);
        assert!(names(&["*.d64", "gone.d64"]).is_empty());
    }
}
