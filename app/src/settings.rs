//! Settings in a file, and the token in the system's password store.

use anyhow::{Context, Result};
use floppy_core::mode::{Layout, Mode};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ModeSettings {
    pub collection: Option<i64>,
    pub backup: Option<PathBuf>,
    /// A folder used instead of a drive.
    pub folder: Option<PathBuf>,
    /// How games are arranged. Always filled in after loading.
    pub layout: Option<Layout>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub server: String,
    pub last_mode: Mode,
    pub theme: Theme,
    pub gotek: ModeSettings,
    pub pi1541: ModeSettings,
    pub everdrive: ModeSettings,
    /// Add Amiga Test Kit to Gotek sticks.
    pub testkit: bool,
    /// Make swap lists on Pi1541 cards.
    pub swap_lists: bool,
    /// Look for new versions when the program starts.
    pub updates: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            server: String::new(),
            last_mode: Mode::Gotek,
            theme: Theme::System,
            gotek: Default::default(),
            pi1541: Default::default(),
            everdrive: Default::default(),
            testkit: true,
            swap_lists: true,
            updates: true,
        }
    }
}

/// ROMM_FLOPPY_SYNC_DIR keeps test runs away from the real settings.
fn file(app: &AppHandle) -> Result<PathBuf> {
    let dir = match std::env::var_os("ROMM_FLOPPY_SYNC_DIR") {
        Some(d) => d.into(),
        None => app.path().app_config_dir()?,
    };
    std::fs::create_dir_all(&dir)?;
    Ok(dir.join("settings.json"))
}

impl Settings {
    pub fn mode(&self, mode: Mode) -> &ModeSettings {
        match mode {
            Mode::Gotek => &self.gotek,
            Mode::Pi1541 => &self.pi1541,
            Mode::Everdrive => &self.everdrive,
        }
    }

    pub fn load(app: &AppHandle) -> Settings {
        let data = file(app).and_then(|f| Ok(std::fs::read(f)?));
        let mut s: Settings = data.ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default();
        s.gotek.layout.get_or_insert(Mode::Gotek.default_layout());
        s.pi1541.layout.get_or_insert(Mode::Pi1541.default_layout());
        s.everdrive.layout.get_or_insert(Mode::Everdrive.default_layout());
        s
    }

    /// Colour the title bar. The page itself does this in main.js.
    pub fn apply_theme(&self, app: &AppHandle) {
        app.set_theme(match self.theme {
            Theme::System => None,
            Theme::Light => Some(tauri::Theme::Light),
            Theme::Dark => Some(tauri::Theme::Dark),
        });
    }

    pub fn save(&self, app: &AppHandle) -> Result<()> {
        floppy_core::files::replace(&file(app)?, &serde_json::to_vec_pretty(self)?)
            .context("Cannot save the settings")
    }
}

fn entry() -> Result<keyring::Entry> {
    Ok(keyring::Entry::new("romm-floppy-sync", "romm-token")?)
}

fn from_env() -> Option<String> {
    std::env::var("ROMM_TOKEN").ok().filter(|t| !t.trim().is_empty())
}

pub fn load_token() -> Option<String> {
    from_env().or_else(|| entry().ok()?.get_password().ok())
}

pub fn save_token(token: &str) -> Result<()> {
    if from_env().is_some() {
        return Ok(()); // a test run, or managed elsewhere
    }
    Ok(entry()?.set_password(token)?)
}
