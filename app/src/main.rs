#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod settings;

use anyhow::{bail, Context, Result};
use base64::Engine;
use floppy_core::backup::{History, Version};
use floppy_core::drive::{self, Drive, Volume};
use floppy_core::mode::{Layout, Mode};
use floppy_core::picks::{self, GameView, Picks};
use floppy_core::plan::{self, Index, Plan};
use floppy_core::romm::{normalize_url, Collection, Rom, Romm};
use floppy_core::sync::{self, DriveCheck, Outcome, Request};
use floppy_core::{backup, update, Job};
use serde::Serialize;
use settings::Settings;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

/// The games of a collection or library, as last read from RomM.
#[derive(Clone, Default)]
struct Loaded {
    roms: Arc<Vec<Rom>>,
    picks: Picks,
}

#[derive(Default)]
struct State {
    settings: Mutex<Settings>,
    token: Mutex<Option<String>>,
    loaded: Mutex<HashMap<Mode, Loaded>>,
    /// The last drive that was read, so that ticking a box does not read it again.
    index: Mutex<Option<(Mode, PathBuf, Index)>>,
    busy: AtomicBool,
    cancel: AtomicBool,
}

impl State {
    fn romm(&self) -> Result<Romm> {
        let server = self.settings.lock().unwrap().server.clone();
        let token = self.token.lock().unwrap().clone();
        match token {
            Some(t) if !server.is_empty() => Ok(Romm::new(&server, &t)),
            _ => bail!("Add your RomM server and token in Settings first."),
        }
    }

    fn loaded(&self, mode: Mode) -> Result<Loaded> {
        self.loaded.lock().unwrap().get(&mode).cloned().context("Choose a collection first.")
    }

    fn backup(&self, mode: Mode) -> Option<PathBuf> {
        self.settings.lock().unwrap().mode(mode).backup.clone().filter(|p| !p.as_os_str().is_empty())
    }

    fn layout(&self, mode: Mode) -> Layout {
        self.settings.lock().unwrap().mode(mode).layout.unwrap_or(mode.default_layout())
    }

    /// One long job at a time.
    fn exclusive<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        if self.busy.swap(true, Ordering::SeqCst) {
            bail!("Something else is still running.");
        }
        self.cancel.store(false, Ordering::SeqCst);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        *self.index.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.busy.store(false, Ordering::SeqCst);
        result.unwrap_or_else(|_| bail!("Unexpected error. Please report it on GitHub."))
    }
}

/// Run work off the window's thread, and turn errors into text for the window.
async fn work<T: Send + 'static>(
    app: AppHandle,
    f: impl FnOnce(&AppHandle, &State) -> Result<T> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || f(&app, &app.state::<State>()))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("{e:#}"))
}

#[derive(Serialize)]
struct Start {
    settings: Settings,
    has_token: bool,
    version: &'static str,
}

#[tauri::command]
async fn start(app: AppHandle) -> Result<Start, String> {
    work(app, |_, s| {
        Ok(Start {
            settings: s.settings.lock().unwrap().clone(),
            has_token: s.token.lock().unwrap().is_some(),
            version: env!("CARGO_PKG_VERSION"),
        })
    })
    .await
}

#[tauri::command]
async fn save_settings(app: AppHandle, settings: Settings) -> Result<(), String> {
    work(app, move |app, s| {
        let mut settings = settings;
        let mut current = s.settings.lock().unwrap();
        settings.server = current.server.clone(); // only changed by connect
        settings.save(app)?;
        settings.apply_theme(app);
        *current = settings;
        Ok(())
    })
    .await
}

#[derive(Serialize)]
struct Connected {
    server: String,
    collections: Vec<Collection>,
    warning: Option<String>,
}

/// Try the server and token, and keep them if they work.
#[tauri::command]
async fn connect(app: AppHandle, server: String, token: Option<String>) -> Result<Connected, String> {
    work(app, move |app, s| {
        let server = normalize_url(&server);
        let new = token.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
        let old_server = s.settings.lock().unwrap().server.clone();
        let old = s.token.lock().unwrap().clone();
        // Never send a saved token to another server.
        let token = match (&new, old) {
            (Some(t), _) => t.clone(),
            (None, Some(t)) if server == old_server => t,
            (None, Some(_)) => bail!("Paste a token for this server."),
            (None, None) => bail!("Paste a RomM client API token."),
        };
        if server.is_empty() {
            bail!("Fill in the address of your RomM server.");
        }
        let collections = Romm::new(&server, &token).collections()?;
        let mut warning = None;
        if new.is_some() {
            if let Err(e) = settings::save_token(&token) {
                warning = Some(format!("The token could not be saved in the system's password store ({e:#}), so you need to paste it again next time."));
            }
        }
        *s.token.lock().unwrap() = Some(token);
        let mut settings = s.settings.lock().unwrap();
        settings.server = server.clone();
        settings.save(app)?;
        Ok(Connected { server, collections, warning })
    })
    .await
}

#[tauri::command]
async fn open_token_page(app: AppHandle, server: String) -> Result<(), String> {
    work(app, move |app, _| {
        let server = normalize_url(&server);
        if !server.starts_with("https://") && !server.starts_with("http://") {
            bail!("Fill in the address of your RomM server first.");
        }
        app.opener().open_url(format!("{server}/client-api-tokens"), None::<&str>)?;
        Ok(())
    })
    .await
}

/// The games of a collection, or without one, of the whole platform.
#[tauri::command]
async fn load_games(app: AppHandle, mode: Mode, collection: Option<i64>) -> Result<Vec<GameView>, String> {
    work(app, move |_, s| {
        let romm = s.romm()?;
        let roms = match collection {
            Some(c) => romm.roms(c)?,
            None => romm.library(mode.platforms())?,
        };
        let notes = romm.all_notes(&roms)?;
        let mut picks = Picks::new();
        let mut unmatched = HashMap::new();
        for (rom, notes) in roms.iter().zip(&notes) {
            if let Some(lines) = picks::note_lines(mode, notes) {
                let (ids, bad) = picks::from_note(mode, rom, &lines);
                picks.insert(rom.id, ids);
                unmatched.insert(rom.id, bad);
            }
        }
        let none = vec![];
        let mut games: Vec<GameView> = roms
            .iter()
            .map(|r| picks::view(mode, r, &picks, unmatched.get(&r.id).unwrap_or(&none)))
            .collect();
        games.sort_by_key(|g| g.title.to_lowercase());
        s.loaded.lock().unwrap().insert(mode, Loaded { roms: Arc::new(roms), picks });
        Ok(games)
    })
    .await
}

/// Save the ticked versions of a game in RomM. No `files` means back to the default.
#[tauri::command]
async fn set_picks(app: AppHandle, mode: Mode, game: i64, files: Option<Vec<i64>>) -> Result<GameView, String> {
    work(app, move |_, s| {
        let loaded = s.loaded(mode)?;
        let rom = loaded.roms.iter().find(|r| r.id == game).context("This game is not in the collection.")?;
        let ids: Option<HashSet<i64>> = files.map(|f| f.into_iter().collect());
        let note = ids.as_ref().map(|ids| {
            let mut files = picks::playable(mode, rom);
            files.retain(|f| ids.contains(&f.id));
            picks::to_note(&files)
        });
        s.romm()?.save_note(game, mode.note_title(), note.as_deref())?;
        let mut all = s.loaded.lock().unwrap();
        let current = all.get_mut(&mode).context("Choose a collection first.")?;
        match ids {
            Some(ids) => current.picks.insert(game, ids),
            None => current.picks.remove(&game),
        };
        Ok(picks::view(mode, rom, &current.picks, &[]))
    })
    .await
}

#[tauri::command]
async fn cover(app: AppHandle, mode: Mode, game: i64) -> Result<String, String> {
    work(app, move |_, s| {
        let loaded = s.loaded(mode)?;
        let path = loaded.roms.iter().find(|r| r.id == game).and_then(|r| r.path_cover_small.clone());
        let data = s.romm()?.cover(&path.context("no cover")?)?;
        let kind = match data.as_slice() {
            [0x89, b'P', ..] => "png",
            [0xff, 0xd8, ..] => "jpeg",
            [b'R', b'I', b'F', b'F', ..] => "webp",
            _ => bail!("not a picture"),
        };
        Ok(format!("data:image/{kind};base64,{}", base64::engine::general_purpose::STANDARD.encode(data)))
    })
    .await
}

#[derive(Serialize)]
struct DriveView {
    drive: Drive,
    confirm: String,
    volumes: Vec<VolumeView>,
}

#[derive(Serialize)]
struct VolumeView {
    volume: Volume,
    problems: Vec<String>,
    warnings: Vec<String>,
}

#[tauri::command]
async fn list_drives(app: AppHandle, mode: Mode) -> Result<Vec<DriveView>, String> {
    work(app, move |_, _| {
        if std::env::var_os("ROMM_FLOPPY_SYNC_DIR").is_some() {
            return Ok(vec![]); // tests must not see real drives
        }
        let view = |drive: Drive| {
            let volumes = drive.volumes.iter().map(|v| {
                let (problems, warnings) = drive::check(mode, &drive, v);
                VolumeView { volume: v.clone(), problems, warnings }
            });
            DriveView { confirm: drive.confirm_phrase(), volumes: volumes.collect(), drive }
        };
        Ok(drive::list()?.into_iter().map(view).collect())
    })
    .await
}

#[derive(Serialize)]
struct Preview {
    plan: Plan,
    check: DriveCheck,
    backup: Option<PathBuf>,
}

/// What a sync would do. `rescan` reads the drive again.
#[tauri::command]
async fn preview(app: AppHandle, mode: Mode, root: PathBuf, rescan: bool) -> Result<Preview, String> {
    work(app, move |_, s| {
        if s.busy.load(Ordering::SeqCst) {
            bail!("Something else is still running.");
        }
        let loaded = s.loaded(mode)?;
        let mut cached = s.index.lock().unwrap();
        if rescan || !matches!(&*cached, Some((m, r, _)) if *m == mode && *r == root) {
            if !root.is_dir() {
                bail!("{} is not there. Is the drive still connected?", root.display());
            }
            let index = Index::scan(mode, &root, s.backup(mode).as_deref())?;
            *cached = Some((mode, root.clone(), index));
        }
        let index = &mut cached.as_mut().unwrap().2;
        Ok(Preview {
            plan: plan::make(mode, s.layout(mode), &loaded.roms, &loaded.picks, index),
            check: sync::check_root(mode, &root, &loaded.roms, &loaded.picks),
            backup: s.backup(mode),
        })
    })
    .await
}

fn with_job<T>(app: &AppHandle, s: &State, f: impl FnOnce(&Job) -> Result<T>) -> Result<T> {
    let report = |e| {
        let _ = app.emit("job", e);
    };
    s.exclusive(|| f(&Job { report: &report, cancel: &s.cancel }))
}

#[tauri::command]
async fn run_sync(app: AppHandle, mode: Mode, root: PathBuf, delete: Vec<String>, moves: Vec<String>) -> Result<Outcome, String> {
    work(app, move |app, s| {
        let (loaded, romm, dest) = (s.loaded(mode)?, s.romm()?, s.backup(mode));
        let (testkit, swap_lists) = {
            let settings = s.settings.lock().unwrap();
            (settings.testkit, settings.swap_lists)
        };
        with_job(app, s, |job| {
            let check = sync::check_root(mode, &root, &loaded.roms, &loaded.picks);
            if let Some(p) = check.problems.first() {
                bail!("{p}");
            }
            let request = Request {
                mode, layout: s.layout(mode), root: &root, backup: dest.as_deref(), roms: &loaded.roms, picks: &loaded.picks,
                delete: &delete, moves: &moves, testkit, swap_lists,
            };
            sync::run(&romm, &request, job)
        })
    })
    .await
}

/// What is needed to find a game's files in the backup.
struct Saves {
    dest: PathBuf,
    /// Path below the root of the drive, earlier places, and RomM's checksum.
    files: Vec<(String, Vec<String>, String)>,
}

impl Saves {
    fn find(s: &State, mode: Mode, root: &Path, game: i64) -> Result<Saves> {
        let dest = s.backup(mode).context("Choose a backup folder in Settings first.")?;
        if !root.is_dir() {
            bail!("{} is not there. Is the drive still connected?", root.display());
        }
        let loaded = s.loaded(mode)?;
        let mut index = Index::scan(mode, root, Some(&dest))?;
        let plan = plan::make(mode, s.layout(mode), &loaded.roms, &loaded.picks, &mut index);
        let ticked = plan.kept.iter().map(|k| k.file_id).collect();
        let places = plan::places(mode, &loaded.roms, &ticked);
        let files = plan.kept.iter().filter(|k| k.rom_id == game).map(|k| {
            let rel = index.from_root(&k.rel);
            let earlier = places.get(&k.file_id).into_iter().flatten().map(|p| index.from_root(p)).collect();
            let sha1 = plan.manifest.files.get(&rel).cloned().unwrap_or_default();
            (rel, earlier, sha1)
        });
        Ok(Saves { dest, files: files.collect() })
    }

    fn history(&self, root: &Path) -> Result<Vec<History>> {
        let all: Result<Vec<_>> =
            self.files.iter().map(|(rel, places, sha1)| backup::history(root, &self.dest, rel, places, sha1)).collect();
        Ok(all?.into_iter().flatten().collect())
    }
}

/// Other versions of a game's disks that are in the backup.
#[tauri::command]
async fn history(app: AppHandle, mode: Mode, root: PathBuf, game: i64) -> Result<Vec<History>, String> {
    work(app, move |_, s| Saves::find(s, mode, &root, game)?.history(&root)).await
}

/// Put a version from the backup on the drive.
#[tauri::command]
async fn restore(app: AppHandle, mode: Mode, root: PathBuf, game: i64, rel: String, version: Version) -> Result<(), String> {
    work(app, move |app, s| {
        with_job(app, s, |job| {
            job.phase("Restoring");
            let saves = Saves::find(s, mode, &root, game)?;
            // Only what the backup really has for this game.
            let known = saves.history(&root)?.into_iter().any(|h| h.rel == rel && h.versions.contains(&version));
            if !known {
                bail!("This version is not in the backup any more.");
            }
            backup::restore(&root, &saves.dest, &rel, &version)
        })
    })
    .await
}

#[tauri::command]
async fn eject(app: AppHandle, root: String) -> Result<(), String> {
    work(app, move |_, s| {
        s.exclusive(|| {
            let _reading = s.index.lock().unwrap(); // wait until nothing reads the drive
            drive::eject(&root)
        })
    })
    .await
}

/// The newest version, if it is newer than this one.
#[tauri::command]
async fn check_update(app: AppHandle) -> Result<Option<String>, String> {
    work(app, |_, _| {
        let url = std::env::var("ROMM_FLOPPY_SYNC_RELEASES"); // for tests
        update::check(url.as_deref().unwrap_or(update::RELEASES), env!("CARGO_PKG_VERSION"))
    })
    .await
}

#[tauri::command]
async fn open_releases(app: AppHandle) -> Result<(), String> {
    work(app, |app, _| {
        app.opener().open_url("https://github.com/stanstrup/romm-floppy-sync/releases", None::<&str>)?;
        Ok(())
    })
    .await
}

/// Copy files that the drive does not have, to set up a card or to restore a backup.
#[tauri::command]
async fn copy_to_drive(app: AppHandle, from: PathBuf, root: PathBuf) -> Result<usize, String> {
    work(app, move |app, s| {
        with_job(app, s, |job| {
            if !root.is_dir() || !from.is_dir() {
                bail!("One of the folders is not there.");
            }
            job.phase("Copying files");
            backup::copy_missing(Path::new(&from), &root, job)
        })
    })
    .await
}

#[tauri::command]
fn cancel(app: AppHandle) {
    app.state::<State>().cancel.store(true, Ordering::SeqCst);
}

#[tauri::command]
async fn check_format(app: AppHandle, drive: Drive) -> Result<Vec<String>, String> {
    work(app, move |_, _| drive::check_format(&drive)).await
}

#[tauri::command]
async fn format_drive(app: AppHandle, mode: Mode, drive: Drive, typed: String) -> Result<(), String> {
    work(app, move |_, s| s.exclusive(|| drive::format(&drive, mode.volume_label(), &typed))).await
}

#[tauri::command]
async fn pick_folder(app: AppHandle, title: String) -> Result<Option<PathBuf>, String> {
    work(app, move |app, _| {
        let folder = app.dialog().file().set_title(title).blocking_pick_folder();
        folder.map(|f| f.into_path().context("Cannot use this folder")).transpose()
    })
    .await
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(State::default())
        .setup(|app| {
            let state = app.state::<State>();
            let settings = Settings::load(app.handle());
            settings.apply_theme(app.handle());
            *state.settings.lock().unwrap() = settings;
            *state.token.lock().unwrap() = settings::load_token();
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            start, save_settings, connect, open_token_page, load_games, set_picks, cover, list_drives,
            preview, run_sync, copy_to_drive, cancel, check_format, format_drive, pick_folder,
            history, restore, eject, check_update, open_releases
        ])
        .run(tauri::generate_context!())
        .expect("the window could not be opened");
}
