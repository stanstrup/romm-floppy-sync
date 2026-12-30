//! The devices, and what differs between them.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Amiga: a Gotek running FlashFloppy, with a USB stick.
    Gotek,
    /// C64: a Pi1541, with an SD card.
    Pi1541,
    /// Mega Drive: an EverDrive cartridge, with an SD card.
    Everdrive,
}

/// When a game gets a folder of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Folders {
    Never,
    Always,
    /// Only if several of its files are ticked.
    Several,
}

/// How games are arranged on the drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Layout {
    pub folders: Folders,
    /// Put everything in folders by the first letter of the game.
    #[serde(default)]
    pub letters: bool,
}

impl Layout {
    pub fn all() -> impl Iterator<Item = Layout> {
        [Folders::Never, Folders::Always, Folders::Several]
            .into_iter()
            .flat_map(|folders| [false, true].map(|letters| Layout { folders, letters }))
    }
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Gotek, Mode::Pi1541, Mode::Everdrive];

    pub fn default_layout(self) -> Layout {
        match self {
            Mode::Gotek => Layout { folders: Folders::Always, letters: false },
            Mode::Pi1541 => Layout { folders: Folders::Several, letters: false },
            // A whole library, and the EverDrive only sorts folders of up to 800 files.
            Mode::Everdrive => Layout { folders: Folders::Always, letters: true },
        }
    }

    /// Files the emulator can load as they are.
    pub fn images(self) -> &'static [&'static str] {
        match self {
            Mode::Gotek => &[
                ".adf", ".hfe", ".img", ".ima", ".dsk", ".st", ".adm", ".adl", ".dsd", ".ssd",
                ".atr", ".d81", ".fdi", ".hdm", ".jvc", ".mbd", ".mgt", ".opd", ".out", ".sdu",
                ".trd", ".v9t9", ".vdk", ".xdf",
            ],
            Mode::Pi1541 => &[".d64", ".g64", ".nib", ".nbz", ".t64", ".d81", ".prg"],
            Mode::Everdrive => &[".gen", ".md", ".bin", ".smd", ".rom", ".32x", ".sms", ".sg", ".gg"],
        }
    }

    /// Packed images that this program unpacks.
    pub fn archives(self) -> &'static [&'static str] {
        match self {
            Mode::Gotek => &[".zip", ".adz"],
            Mode::Pi1541 | Mode::Everdrive => &[],
        }
    }

    /// Games the emulator cannot load. Worth a message, unlike manuals and artwork.
    pub fn unsupported(self) -> &'static [&'static str] {
        match self {
            Mode::Gotek => &[".dms", ".ipf", ".7z", ".rar", ".lha", ".lzx", ".scp"],
            Mode::Pi1541 => &[".crt", ".tap", ".d71", ".zip", ".7z", ".rar", ".gz"],
            Mode::Everdrive => &[".zip", ".7z", ".rar", ".gz"],
        }
    }

    pub fn is_image(self, ext: &str) -> bool {
        self.images().contains(&ext)
    }

    pub fn is_playable(self, ext: &str) -> bool {
        self.is_image(ext) || self.archives().contains(&ext)
    }

    /// Title of the RomM note that holds the picked versions.
    pub fn note_title(self) -> &'static str {
        match self {
            Mode::Gotek => "gotek",
            Mode::Pi1541 => "pi1541",
            Mode::Everdrive => "everdrive",
        }
    }

    /// Where games live on the drive, relative to its root.
    pub fn games_dir(self, root: &Path) -> String {
        match self {
            Mode::Gotek => String::new(),
            Mode::Pi1541 => "1541/games".into(),
            Mode::Everdrive => self.library_dir(root).unwrap_or_default(),
        }
    }

    /// The one folder in the root with folders by letter in it, if the root itself has none.
    fn library_dir(self, root: &Path) -> Option<String> {
        let folders = |dir: &Path| -> Vec<String> {
            let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
            entries.filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).collect()
        };
        let by_letter = |names: &[String]| {
            names.iter().any(|n| n == "0-9" || n.len() == 1 && n.starts_with(|c: char| c.is_ascii_alphabetic()))
        };
        let top = folders(root);
        if by_letter(&top) {
            return None;
        }
        let mut found = top.into_iter().filter(|n| {
            !self.system_dirs().contains(&n.to_lowercase().as_str())
                && !crate::files::is_system(n)
                && by_letter(&folders(&root.join(n)))
        });
        let first = found.next()?;
        found.next().is_none().then_some(first)
    }

    pub fn games_path(self, root: &Path) -> PathBuf {
        crate::files::join(root, &self.games_dir(root))
    }

    pub fn emulator(self) -> &'static str {
        match self {
            Mode::Gotek => "Gotek",
            Mode::Pi1541 => "Pi1541",
            Mode::Everdrive => "EverDrive",
        }
    }

    pub fn volume_label(self) -> &'static str {
        match self {
            Mode::Gotek => "GOTEK",
            Mode::Pi1541 => "PI1541",
            Mode::Everdrive => "EVERDRIVE",
        }
    }

    /// Folders in the root, in lower case, that belong to the device or to this program. They
    /// have no games to compare, and are only ever backed up.
    pub fn system_dirs(self) -> &'static [&'static str] {
        match self {
            Mode::Gotek => &["ff", "_tools"],
            Mode::Pi1541 => &[],
            Mode::Everdrive => &["mega", "edmd"], // the second is of older models
        }
    }

    /// Platforms in RomM of which the whole library can be copied.
    pub fn platforms(self) -> &'static [&'static str] {
        match self {
            Mode::Everdrive => &["genesis", "sega32"],
            _ => &[],
        }
    }

    /// Whether games save into their own files. If not, a game that RomM has needs no backup.
    pub fn saves_in_games(self) -> bool {
        self != Mode::Everdrive
    }
}
