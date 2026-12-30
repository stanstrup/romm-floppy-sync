//! The two floppy emulators, and what differs between them.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Amiga: a Gotek running FlashFloppy, with a USB stick.
    Gotek,
    /// C64: a Pi1541, with an SD card.
    Pi1541,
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
    pub fn default_layout(self) -> Layout {
        let folders = match self {
            Mode::Gotek => Folders::Always,
            Mode::Pi1541 => Folders::Several,
        };
        Layout { folders, letters: false }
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
        }
    }

    /// Packed images that this program unpacks.
    pub fn archives(self) -> &'static [&'static str] {
        match self {
            Mode::Gotek => &[".zip", ".adz"],
            Mode::Pi1541 => &[],
        }
    }

    /// Games the emulator cannot load. Worth a message, unlike manuals and artwork.
    pub fn unsupported(self) -> &'static [&'static str] {
        match self {
            Mode::Gotek => &[".dms", ".ipf", ".7z", ".rar", ".lha", ".lzx", ".scp"],
            Mode::Pi1541 => &[".crt", ".tap", ".d71", ".zip", ".7z", ".rar", ".gz"],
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
        }
    }

    /// Where games live on the drive, relative to its root.
    pub fn games_dir(self) -> &'static str {
        match self {
            Mode::Gotek => "",
            Mode::Pi1541 => "1541/games",
        }
    }

    pub fn games_path(self, root: &Path) -> PathBuf {
        match self {
            Mode::Gotek => root.to_path_buf(),
            Mode::Pi1541 => root.join("1541").join("games"),
        }
    }

    pub fn emulator(self) -> &'static str {
        match self {
            Mode::Gotek => "Gotek",
            Mode::Pi1541 => "Pi1541",
        }
    }

    pub fn volume_label(self) -> &'static str {
        match self {
            Mode::Gotek => "GOTEK",
            Mode::Pi1541 => "PI1541",
        }
    }
}
