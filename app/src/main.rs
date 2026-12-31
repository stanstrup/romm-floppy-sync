#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod settings;

use anyhow::{bail, Context, Result};
use base64::Engine;
use floppy_core::backup::{History, Version};
use floppy_core::drive::{self, Drive, Volume};
use floppy_core::mode::{Layout, Mode};
use floppy_core::picks::{self, GameView, Picks};
use floppy_core::log::Log;
use floppy_core::plan::{self, Index, Plan};
use floppy_core::romm::{normalize_url, Collection, Rom, RomFile, Romm};
use floppy_core::saves::Saves;
use floppy_core::sync::{self, DriveCheck, Outcome, Request};
use floppy_core::{backup, update, Job};
use serde::Serialize;
use settings::Settings;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tauri_plugin_opener::OpenerExt;

const LOG: &str = "last-job.log";

/// The games of a collection or library, as last read from RomM.
#[derive(Clone, Default)]
struct Loaded {
    /// Which load this is. The window only works with the one it shows.
    load: u64,
    /// Changes with every load and pick. A sync must be of what the user reviewed.
    revision: u64,
    roms: Arc<Vec<Rom>>,
    picks: Picks,
    /// Picked files that are missing on the server, by game.
    away: Arc<HashMap<i64, Vec<RomFile>>>,
}

#[derive(Default)]
struct State {
    settings: Mutex<Settings>,
    token: Mutex<Option<String>>,
    loaded: Mutex<HashMap<Mode, Loaded>>,
    /// The last drive that was read, so that ticking a box does not read it again.
    index: Mutex<Option<(Mode, PathBuf, Index)>>,
    /// Counts loads and picks.
    counter: AtomicU64,
    /// Picks that are being saved in RomM.
    saving: AtomicUsize,
    /// What the user should know about the settings.
    notice: Mutex<Option<String>>,
    busy: AtomicBool,
    cancel: AtomicBool,
    closing: AtomicBool,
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

    fn next(&self) -> u64 {
        self.counter.fetch_add(1, Ordering::SeqCst) + 1
    }

    fn loaded(&self, mode: Mode, load: u64) -> Result<Loaded> {
        let loaded = self.loaded.lock().unwrap().get(&mode).cloned().context("Choose a collection first.")?;
        if loaded.load != load {
            bail!("The games have changed in the meantime. Refresh and try again.");
        }
        Ok(loaded)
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
        result.unwrap_or_else(|panic| {
            let text = panic.downcast_ref::<String>().map(String::as_str).or(panic.downcast_ref::<&str>().copied());
            bail!("Unexpected error ({}). Please report it on GitHub.", text.unwrap_or("unknown"))
        })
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
struct ModeInfo {
    id: Mode,
    name: &'static str,
    /// The whole library can be copied, not only a collection.
    library: bool,
    saves_in_games: bool,
    /// The name that formatting gives a drive.
    label: &'static str,
}

#[derive(Serialize)]
struct Start {
    modes: Vec<ModeInfo>,
    notice: Option<String>,
    settings: Settings,
    has_token: bool,
    version: &'static str,
}

#[tauri::command]
async fn start(app: AppHandle) -> Result<Start, String> {
    work(app, |_, s| {
        let info = |id: Mode| ModeInfo {
            id, name: id.emulator(), library: !id.platforms().is_empty(), saves_in_games: id.saves_in_games(), label: id.volume_label(),
        };
        Ok(Start {
            modes: Mode::ALL.map(info).into(),
            notice: s.notice.lock().unwrap().take(),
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
            if let Err(e) = settings::save_token(&server, &token) {
                warning = Some(format!("The token could not be saved in the system's password store ({e:#}), so you need to paste it again next time."));
            }
        }
        *s.token.lock().unwrap() = Some(token);
        let mut settings = s.settings.lock().unwrap();
        settings.server = server.clone();
        settings.save(app)?;
        if server != old_server {
            settings::forget_token(&old_server);
        }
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

#[derive(Serialize)]
struct Games {
    load: u64,
    games: Vec<GameView>,
}

/// The games of a collection, or without one, of the whole platform.
#[tauri::command]
async fn load_games(app: AppHandle, mode: Mode, collection: Option<i64>) -> Result<Games, String> {
    // Counted when it starts: a slow old one must not replace a newer one.
    let load = app.state::<State>().next();
    work(app, move |_, s| {
        let romm = s.romm()?;
        let roms = match collection {
            Some(c) => romm.roms(c)?,
            None => romm.library(mode.platforms())?,
        };
        let notes = romm.all_notes(&roms)?;
        let mut picks = Picks::new();
        let mut unmatched = HashMap::new();
        let mut away = HashMap::new();
        for (rom, notes) in roms.iter().zip(&notes) {
            if let Some(lines) = picks::note_lines(mode, notes) {
                let (ids, bad) = picks::from_note(mode, rom, &lines);
                picks.insert(rom.id, ids);
                away.insert(rom.id, picks::away(mode, rom, &lines));
                unmatched.insert(rom.id, bad);
            }
        }
        let none = vec![];
        let mut games: Vec<GameView> = roms
            .iter()
            .map(|r| picks::view(mode, r, &picks, unmatched.get(&r.id).unwrap_or(&none)))
            .collect();
        games.sort_by_key(|g| g.title.to_lowercase());
        let mut all = s.loaded.lock().unwrap();
        if all.get(&mode).is_none_or(|l| l.load < load) {
            all.insert(mode, Loaded { load, revision: load, roms: Arc::new(roms), picks, away: Arc::new(away) });
        }
        Ok(Games { load, games })
    })
    .await
}

/// Save the ticked versions of a game in RomM. No `files` means back to the default.
#[tauri::command]
async fn set_picks(app: AppHandle, mode: Mode, load: u64, game: i64, files: Option<Vec<i64>>) -> Result<GameView, String> {
    app.state::<State>().saving.fetch_add(1, Ordering::SeqCst);
    let result = work(app.clone(), move |_, s| {
        let loaded = s.loaded(mode, load)?;
        let rom = loaded.roms.iter().find(|r| r.id == game).context("This game is not in the collection.")?;
        let ids: Option<HashSet<i64>> = files.map(|f| f.into_iter().collect());
        let note = ids.as_ref().map(|ids| {
            let mut files = picks::playable(mode, rom);
            files.retain(|f| ids.contains(&f.id));
            if !files.is_empty() {
                files.extend(loaded.away.get(&game).into_iter().flatten());
            }
            picks::to_note(&files)
        });
        s.romm()?.save_note(game, mode.note_title(), note.as_deref())?;
        let mut all = s.loaded.lock().unwrap();
        let current = all.get_mut(&mode).filter(|l| l.load == load).context("The games have changed in the meantime.")?;
        current.revision = s.next();
        match ids {
            Some(ids) => current.picks.insert(game, ids),
            None => current.picks.remove(&game),
        };
        Ok(picks::view(mode, rom, &current.picks, &[]))
    })
    .await;
    app.state::<State>().saving.fetch_sub(1, Ordering::SeqCst);
    result
}

#[tauri::command]
async fn cover(app: AppHandle, mode: Mode, load: u64, game: i64) -> Result<String, String> {
    work(app, move |_, s| {
        let loaded = s.loaded(mode, load)?;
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
    needs_format: bool,
    problems: Vec<String>,
    warnings: Vec<String>,
}

fn drives() -> Result<Vec<Drive>> {
    if settings::test_dir().is_some() {
        // Tests must not see real drives.
        return Ok(settings::test_value("drives.json").map_or(Ok(vec![]), |d| serde_json::from_str(&d))?);
    }
    drive::list()
}

/// `drive` is the one that was shown to the user, or none for a folder.
fn verify(drive: &Option<Drive>) -> Result<()> {
    drive.as_ref().map_or(Ok(()), |d| drive::verify(d, drives()?))
}

#[tauri::command]
async fn list_drives(app: AppHandle, mode: Mode) -> Result<Vec<DriveView>, String> {
    work(app, move |_, _| {
        let view = |drive: Drive| {
            let volumes = drive.volumes.iter().map(|v| {
                let (problems, warnings) = drive::check(mode, &drive, v);
                VolumeView { volume: v.clone(), needs_format: drive::needs_format(mode, v), problems, warnings }
            });
            DriveView { confirm: drive.confirm_phrase(), volumes: volumes.collect(), drive }
        };
        Ok(drives()?.into_iter().map(view).collect())
    })
    .await
}

#[derive(Serialize)]
struct Preview {
    revision: u64,
    plan: Plan,
    check: DriveCheck,
    backup: Option<PathBuf>,
}

/// What a sync would do. `rescan` reads the drive again.
#[tauri::command]
async fn preview(app: AppHandle, mode: Mode, load: u64, root: PathBuf, rescan: bool) -> Result<Preview, String> {
    work(app, move |_, s| {
        if let Some(ms) = settings::test_value("slow-preview").and_then(|v| v.parse().ok()) {
            std::thread::sleep(std::time::Duration::from_millis(ms));
        }
        if s.busy.load(Ordering::SeqCst) {
            bail!("Something else is still running.");
        }
        let loaded = s.loaded(mode, load)?;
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
            revision: loaded.revision,
            plan: plan::make(mode, s.layout(mode), &loaded.roms, &loaded.picks, index),
            check: sync::check_root(mode, &root, &loaded.roms, &loaded.picks),
            backup: s.backup(mode),
        })
    })
    .await
}

fn with_job<T>(app: &AppHandle, s: &State, title: &str, f: impl FnOnce(&Job) -> Result<T>) -> Result<T> {
    let mut log = None;
    let result = s.exclusive(|| {
        let log = log.insert(Log::start(&settings::file(app, LOG)?, title));
        let report = |e| {
            log.event(&e);
            let _ = app.emit("job", e);
        };
        f(&Job { report: &report, cancel: &s.cancel })
    });
    if let Some(log) = log {
        log.line(&result.as_ref().map_or_else(|e| format!("STOPPED: {e:#}"), |_| "Done".into()));
    }
    result
}

/// `revision` is that of the preview which the user agreed to.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn run_sync(app: AppHandle, mode: Mode, load: u64, revision: u64, root: PathBuf, drive: Option<Drive>, delete: Vec<String>, moves: Vec<String>) -> Result<Outcome, String> {
    work(app, move |app, s| {
        let (loaded, romm, dest) = (s.loaded(mode, load)?, s.romm()?, s.backup(mode));
        if loaded.revision != revision {
            bail!("Your picks have changed since the review, so nothing was done. Review again.");
        }
        let (testkit, swap_lists) = {
            let settings = s.settings.lock().unwrap();
            (settings.testkit, settings.swap_lists)
        };
        with_job(app, s, &format!("Sync {} to {}", mode.emulator(), root.display()), |job| {
            verify(&drive)?;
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

fn find_saves(s: &State, mode: Mode, load: u64, root: &Path, game: i64) -> Result<Saves> {
    let dest = s.backup(mode).context("Choose a backup folder in Settings first.")?;
    let loaded = s.loaded(mode, load)?;
    Saves::find(mode, s.layout(mode), root, &dest, &loaded.roms, &loaded.picks, game)
}

/// Other versions of a game's disks that are in the backup.
#[tauri::command]
async fn history(app: AppHandle, mode: Mode, load: u64, root: PathBuf, game: i64) -> Result<Vec<History>, String> {
    work(app, move |_, s| find_saves(s, mode, load, &root, game)?.history()).await
}

/// Put a version from the backup on the drive.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn restore(app: AppHandle, mode: Mode, load: u64, root: PathBuf, drive: Option<Drive>, game: i64, rel: String, version: Version) -> Result<(), String> {
    work(app, move |app, s| {
        with_job(app, s, "Restore a save", |job| {
            verify(&drive)?;
            job.phase(format!("Restoring {rel}"));
            find_saves(s, mode, load, &root, game)?.restore(&rel, &version)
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

#[tauri::command]
async fn open_log(app: AppHandle) -> Result<(), String> {
    work(app, |app, _| {
        let path = settings::file(app, LOG)?;
        if !path.exists() {
            bail!("There is no log yet.");
        }
        Ok(app.opener().open_path(path.to_string_lossy(), None::<&str>)?)
    })
    .await
}

/// Copy files that the drive does not have, to set up a card or to restore a backup.
#[tauri::command]
async fn copy_to_drive(app: AppHandle, from: PathBuf, root: PathBuf, drive: Option<Drive>) -> Result<usize, String> {
    work(app, move |app, s| {
        with_job(app, s, "Copy files", |job| {
            verify(&drive)?;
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
    work(app, move |app, s| with_job(app, s, "Format", |_| drive::format(&drive, mode.volume_label(), &typed))).await
}

#[tauri::command]
async fn pick_folder(app: AppHandle, title: String) -> Result<Option<PathBuf>, String> {
    work(app, move |app, _| {
        if let Some(folder) = settings::test_value("pick-folder") {
            return Ok(Some(folder.into()));
        }
        let folder = app.dialog().file().set_title(title).blocking_pick_folder();
        folder.map(|f| f.into_path().context("Cannot use this folder")).transpose()
    })
    .await
}

/// Closing the window must not cut off a job, or picks that are being saved.
fn close(app: &AppHandle) {
    let s = app.state::<State>();
    if s.closing.swap(true, Ordering::SeqCst) {
        return; // already asked
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let s = app.state::<State>();
        if s.busy.load(Ordering::SeqCst) {
            let stop = app.dialog().message("The drive is still being used. Stop and close?").title("RomM Floppy Sync")
                .kind(MessageDialogKind::Warning)
                .buttons(MessageDialogButtons::OkCancelCustom("Stop and close".into(), "Continue".into()))
                .blocking_show();
            if !stop {
                s.closing.store(false, Ordering::SeqCst);
                return;
            }
            s.cancel.store(true, Ordering::SeqCst);
        }
        while s.busy.load(Ordering::SeqCst) || s.saving.load(Ordering::SeqCst) > 0 {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        app.exit(0);
    });
}

fn main() {
    let mut builder = tauri::Builder::default();
    if settings::test_dir().is_none() {
        // Two at once could work on the same drive. This must be the first plugin.
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _, _| {
            for w in app.webview_windows().values() {
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
        }));
    }
    builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(State::default())
        .setup(|app| {
            let state = app.state::<State>();
            let (settings, notice) = Settings::load(app.handle());
            *state.notice.lock().unwrap() = notice;
            settings.apply_theme(app.handle());
            *state.token.lock().unwrap() = settings::load_token(&settings.server);
            *state.settings.lock().unwrap() = settings;
            Ok(())
        })
        .on_window_event(|window, event| {
            let s = window.state::<State>();
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if s.busy.load(Ordering::SeqCst) || s.saving.load(Ordering::SeqCst) > 0 {
                    api.prevent_close();
                    close(window.app_handle());
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            start, save_settings, connect, open_token_page, load_games, set_picks, cover, list_drives,
            preview, run_sync, copy_to_drive, cancel, check_format, format_drive, pick_folder,
            history, restore, eject, check_update, open_releases, open_log
        ])
        .run(tauri::generate_context!())
        .expect("the window could not be opened");
}
