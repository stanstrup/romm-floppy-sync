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

/// ROMM_FLOPPY_SYNC_DIR keeps test runs away from the real settings and drives.
pub fn test_dir() -> Option<PathBuf> {
    std::env::var_os("ROMM_FLOPPY_SYNC_DIR").map(Into::into)
}

/// What a test wants something to be, from a file in its folder. Nothing outside of tests.
pub fn test_value(name: &str) -> Option<String> {
    std::fs::read_to_string(test_dir()?.join(name)).ok()
}

/// A file in the folder for settings.
pub fn file(app: &AppHandle, name: &str) -> Result<PathBuf> {
    let dir = match test_dir() {
        Some(d) => d,
        None => app.path().app_config_dir()?,
    };
    std::fs::create_dir_all(&dir)?;
    Ok(dir.join(name))
}

/// Read settings, also those of a newer version. Returns the names of the ones that make no sense.
fn parse(data: &[u8]) -> Option<(Settings, Vec<String>)> {
    if let Ok(s) = serde_json::from_slice(data) {
        return Some((s, vec![]));
    }
    let serde_json::Value::Object(all) = serde_json::from_slice(data).ok()? else { return None };
    let (mut good, mut bad) = (serde_json::Map::new(), vec![]);
    for (key, value) in all {
        good.insert(key.clone(), value);
        if serde_json::from_value::<Settings>(good.clone().into()).is_err() {
            good.remove(&key);
            bad.push(key);
        }
    }
    Some((serde_json::from_value(good.into()).ok()?, bad))
}

impl Settings {
    pub fn mode(&self, mode: Mode) -> &ModeSettings {
        match mode {
            Mode::Gotek => &self.gotek,
            Mode::Pi1541 => &self.pi1541,
            Mode::Everdrive => &self.everdrive,
        }
    }

    /// The settings, and what the user should know about them.
    pub fn load(app: &AppHandle) -> (Settings, Option<String>) {
        let (mut s, mut notice) = (Settings::default(), None);
        if let Ok(path) = file(app, "settings.json") {
            match std::fs::read(&path) {
                Ok(data) => {
                    let (good, bad) = parse(&data).map_or((None, vec!["all".into()]), |(s, bad)| (Some(s), bad));
                    s = good.unwrap_or_default();
                    if !bad.is_empty() {
                        let copy = path.with_extension("json.bad");
                        let _ = std::fs::write(&copy, &data);
                        notice = Some(format!("Some settings could not be read ({}) and were reset. Check them before you sync. \
                                               The old file is kept as {}.", bad.join(", "), copy.display()));
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => notice = Some(format!("The settings could not be read ({e}). Restart the program before you change them.")),
            }
        }
        s.gotek.layout.get_or_insert(Mode::Gotek.default_layout());
        s.pi1541.layout.get_or_insert(Mode::Pi1541.default_layout());
        s.everdrive.layout.get_or_insert(Mode::Everdrive.default_layout());
        (s, notice)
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
        floppy_core::files::replace(&file(app, "settings.json")?, &serde_json::to_vec_pretty(self)?)
            .context("Cannot save the settings")
    }
}

/// Each server has its own entry, so that a token can never go to another server.
fn entry(service: &str, server: &str) -> Result<keyring::Entry> {
    Ok(keyring::Entry::new(service, &format!("token for {server}"))?)
}

/// Up to 0.5 there was one entry, whatever the server.
fn old_entry(service: &str) -> Result<keyring::Entry> {
    Ok(keyring::Entry::new(service, "romm-token")?)
}

const SERVICE: &str = "romm-floppy-sync";

fn from_env() -> Option<String> {
    std::env::var("ROMM_TOKEN").ok().filter(|t| !t.trim().is_empty())
}

fn load_from(service: &str, server: &str) -> Option<String> {
    if let Ok(token) = entry(service, server).ok()?.get_password() {
        return Some(token);
    }
    let old = old_entry(service).ok()?;
    let token = old.get_password().ok()?;
    if save_to(service, server, &token).is_ok() {
        let _ = old.delete_credential();
    }
    Some(token)
}

fn save_to(service: &str, server: &str, token: &str) -> Result<()> {
    Ok(entry(service, server)?.set_password(token)?)
}

pub fn load_token(server: &str) -> Option<String> {
    from_env().or_else(|| if server.is_empty() { None } else { load_from(SERVICE, server) })
}

pub fn save_token(server: &str, token: &str) -> Result<()> {
    if from_env().is_some() {
        return Ok(()); // a test run, or managed elsewhere
    }
    // Before saving, so that a failure cannot leave it for the wrong server.
    let _ = old_entry(SERVICE).and_then(|e| Ok(e.delete_credential()?));
    save_to(SERVICE, server, token)
}

pub fn forget_token(server: &str) {
    if from_env().is_none() && !server.is_empty() {
        let _ = entry(SERVICE, server).and_then(|e| Ok(e.delete_credential()?));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use floppy_core::mode::Folders;

    #[test]
    fn reads_settings_of_other_versions() {
        let v050 = br#"{"server": "https://romm.example.org", "last_mode": "pi1541", "theme": "dark",
            "gotek": {"collection": 5, "backup": "/nas/amiga", "folder": null, "layout": {"folders": "several", "letters": true}},
            "pi1541": {"collection": 1, "backup": null, "folder": null, "layout": null},
            "testkit": false, "swap_lists": true, "updates": true}"#;
        let (s, bad) = parse(v050).unwrap();
        assert!(bad.is_empty() && !s.testkit && s.last_mode == Mode::Pi1541);
        assert_eq!(s.gotek.layout.unwrap().folders, Folders::Several);

        let newer = String::from_utf8_lossy(v050).replace("pi1541\", \"theme", "zxspectrum\", \"theme");
        let (s, bad) = parse(newer.as_bytes()).unwrap();
        assert_eq!(bad, ["last_mode"]);
        assert_eq!((s.server.as_str(), s.gotek.collection), ("https://romm.example.org", Some(5)));
        assert_eq!(s.gotek.backup.unwrap(), PathBuf::from("/nas/amiga"));
        assert!(parse(b"{\"server\": \"htt").is_none());
    }

    /// Uses the real password store, under another name: cargo test -p romm-floppy-sync -- --ignored
    #[test]
    #[ignore]
    fn tokens_belong_to_a_server() {
        let service = "romm-floppy-sync-test";
        old_entry(service).unwrap().set_password("old").unwrap();
        assert_eq!(load_from(service, "https://a").as_deref(), Some("old"), "moved from the old entry");
        assert_eq!(load_from(service, "https://b"), None);
        assert_eq!(load_from(service, "https://a").as_deref(), Some("old"));
        entry(service, "https://a").unwrap().delete_credential().unwrap();
        assert_eq!(load_from(service, "https://a"), None);
    }
}
