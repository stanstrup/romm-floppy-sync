//! Whole syncs against a small fake RomM server.

use floppy_core::mode::{Folders, Layout, Mode};
use floppy_core::picks::{self, Picks};
use floppy_core::plan::{self, Index, Manifest, Plan};
use floppy_core::romm::{sha1_hex, Note, Rom, RomFile, Romm};
use floppy_core::saves::Saves;
use floppy_core::sync::{self, Outcome, Request};
use floppy_core::{backup, files, Job};
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct State {
    roms: Vec<Rom>,
    notes: Vec<(i64, i64, String, String)>, // game, note id, title, content
    broken: HashSet<i64>,
    /// The token may list platforms.
    platforms: bool,
}

struct Server {
    url: String,
    state: Arc<Mutex<State>>,
}

fn content(file: &RomFile) -> Vec<u8> {
    let text = format!("contents of {}", file.file_name).into_bytes();
    if !file.file_name.ends_with(".zip") {
        return text;
    }
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
    zip.start_file("x.adf", zip::write::SimpleFileOptions::default()).unwrap();
    zip.write_all(&text).unwrap();
    zip.finish().unwrap().into_inner()
}

fn rom(id: i64, fs_name: &str, names: &[&str]) -> Rom {
    let files = names.iter().enumerate().map(|(i, n)| {
        let mut f = RomFile { id: id * 100 + i as i64, file_name: n.to_string(), ..Default::default() };
        f.file_size_bytes = content(&f).len() as u64;
        f.sha1_hash = Some(sha1_hex(&content(&f)));
        f
    });
    Rom { id, fs_name: fs_name.into(), files: files.collect(), ..Default::default() }
}

impl Server {
    fn start(roms: Vec<Rom>) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State { roms, ..Default::default() }));
        let shared = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let (mut stream, shared) = (stream.unwrap(), shared.clone());
                std::thread::spawn(move || {
                    let mut r = BufReader::new(stream.try_clone().unwrap());
                    let mut line = String::new();
                    r.read_line(&mut line).unwrap();
                    let (mut len, mut auth) = (0, false);
                    loop {
                        let mut h = String::new();
                        if r.read_line(&mut h).unwrap() == 0 || h == "\r\n" {
                            break;
                        }
                        let h = h.trim().to_lowercase();
                        if let Some(n) = h.strip_prefix("content-length:") {
                            len = n.trim().parse().unwrap();
                        }
                        auth |= h == "authorization: bearer secret";
                    }
                    let mut body = vec![0; len];
                    r.read_exact(&mut body).unwrap();
                    let mut parts = line.split(' ');
                    let (method, path) = (parts.next().unwrap(), parts.next().unwrap_or("/"));
                    let (code, out) = if auth {
                        answer(&mut shared.lock().unwrap(), method, path, &body)
                    } else {
                        (401, vec![])
                    };
                    let head = format!("HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", out.len());
                    let _ = stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(&out));
                });
            }
        });
        Server { url, state }
    }

    fn client(&self) -> Romm {
        Romm::new(&self.url, "secret")
    }

    fn roms(&self) -> Vec<Rom> {
        self.client().roms(1).unwrap()
    }
}

fn answer(s: &mut State, method: &str, path: &str, body: &[u8]) -> (u16, Vec<u8>) {
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let parts: Vec<&str> = path.trim_start_matches("/api/").split('/').collect();
    let json = |v: serde_json::Value| (200, v.to_string().into_bytes());
    let id = |i: usize| parts.get(i).and_then(|p| p.parse::<i64>().ok()).unwrap_or(0);
    let num = |key: &str| query.split('&').find_map(|q| q.strip_prefix(key)).and_then(|v| v.parse::<i64>().ok());
    match (method, parts.as_slice()) {
        ("GET", ["platforms"]) if s.platforms => json(serde_json::json!([{"id": 3, "slug": "amiga"}, {"id": 4, "slug": "genesis"}])),
        ("GET", ["platforms"]) => (403, vec![]),
        // Finding platforms: the first one that is not in the list.
        ("GET", ["roms"]) if query.contains("platforms_logic=none") => {
            let found = [(3, "amiga"), (4, "genesis")].into_iter().find(|(i, _)| !query.contains(&format!("platform_ids={i}")));
            json(serde_json::json!({"items": found.map(|(i, s)| serde_json::json!({"id": 9, "slug": "a game", "platform_id": i, "platform_slug": s})).as_slice(), "total": 1}))
        }
        ("GET", ["roms"]) if query.contains("platform_ids=") && !query.contains("platform_ids=4&") => (500, vec![]),
        ("GET", ["roms"]) => {
            let page: Vec<&Rom> = s.roms.iter().skip(num("offset=").unwrap() as usize).take(2).collect();
            json(serde_json::json!({"items": page, "total": s.roms.len()}))
        }
        ("GET", ["roms", _, "notes"]) => {
            let mine = s.notes.iter().filter(|n| n.0 == id(1));
            json(mine.map(|n| serde_json::json!({"id": n.1, "title": n.2, "content": n.3, "is_public": false})).collect())
        }
        ("POST", ["roms", _, "notes"]) => {
            let v: serde_json::Value = serde_json::from_slice(body).unwrap();
            let next = s.notes.iter().map(|n| n.1).max().unwrap_or(0) + 1;
            s.notes.push((id(1), next, v["title"].as_str().unwrap().into(), v["content"].as_str().unwrap().into()));
            json(v)
        }
        ("PUT", ["roms", _, "notes", _]) => {
            let v: serde_json::Value = serde_json::from_slice(body).unwrap();
            s.notes.iter_mut().find(|n| n.1 == id(3)).unwrap().3 = v["content"].as_str().unwrap().into();
            json(v)
        }
        ("DELETE", ["roms", _, "notes", _]) => {
            s.notes.retain(|n| n.1 != id(3));
            json(serde_json::json!({}))
        }
        ("GET", ["roms", _, "content", _]) => {
            let file = s.roms.iter().flat_map(|r| &r.files).find(|f| Some(f.id) == num("file_ids=")).unwrap();
            let mut data = content(file);
            if s.broken.contains(&file.id) {
                data[0] ^= 1;
            }
            (200, data)
        }
        _ => (404, vec![]),
    }
}

struct Setup {
    _dir: tempfile::TempDir,
    root: PathBuf,
    backup: PathBuf,
    server: Server,
    mode: Mode,
    layout: Layout,
    picks: Picks,
}

impl Setup {
    fn new(mode: Mode, roms: Vec<Rom>) -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let (root, backup) = (dir.path().join("drive"), dir.path().join("backup"));
        std::fs::create_dir_all(mode.games_path(&root)).unwrap();
        std::fs::create_dir(&backup).unwrap();
        Setup { _dir: dir, root, backup, server: Server::start(roms), mode, layout: mode.default_layout(), picks: Picks::new() }
    }

    fn sync(&self, delete: &[&str]) -> anyhow::Result<Outcome> {
        self.sync_moving(delete, &[])
    }

    fn sync_moving(&self, delete: &[&str], moves: &[String]) -> anyhow::Result<Outcome> {
        let delete: Vec<String> = delete.iter().map(|s| s.to_string()).collect();
        let req = Request {
            mode: self.mode, layout: self.layout, root: &self.root, backup: Some(&self.backup), roms: &self.server.roms(),
            picks: &self.picks, delete: &delete, moves, testkit: false, swap_lists: true,
        };
        job(|job| sync::run(&self.server.client(), &req, job))
    }

    fn plan(&self) -> Plan {
        let mut index = Index::scan(self.mode, &self.root, Some(&self.backup)).unwrap();
        plan::make(self.mode, self.layout, &self.server.roms(), &self.picks, &mut index)
    }

    fn games(&self) -> PathBuf {
        self.mode.games_path(&self.root)
    }

    fn on_drive(&self) -> Vec<String> {
        let mut all = files::walk(&self.games(), &|r| r == files::MANIFEST || r == "FF.CFG" || r.ends_with(".lst")).unwrap();
        all.sort();
        all
    }

    fn put(&self, rel: &str, data: &[u8]) {
        let path = files::join(&self.games(), rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, data).unwrap();
    }

    fn read(&self, rel: &str) -> Vec<u8> {
        std::fs::read(files::join(&self.games(), rel)).unwrap()
    }
}

fn job<T>(f: impl FnOnce(&Job) -> T) -> T {
    f(&Job { report: &|_| (), cancel: &AtomicBool::new(false) })
}

fn removable(p: &Plan) -> Vec<&str> {
    p.removable.iter().map(|r| r.rel.as_str()).collect()
}

const TURRICAN: &[&str] = &["Turrican (Disk 1 of 1)[cr A].adf", "Turrican (Disk 1 of 1)[cr A][b].adf", "readme.txt"];

#[test]
fn gotek_copies_once_and_keeps_saves() {
    let s = Setup::new(Mode::Gotek, vec![rom(1, "Turrican", TURRICAN), rom(2, "Lotus.adf", &["Lotus.adf"]), rom(3, "Zool", &["Zool.adf"])]);
    let out = s.sync(&[]).unwrap();
    assert_eq!((out.copied, out.failed.len()), (3, 0));
    assert_eq!(s.on_drive(), ["Lotus/Lotus.adf", "Turrican/Turrican (Disk 1 of 1)[cr A].adf", "Zool/Zool.adf"]);
    assert!(s.root.join("FF.CFG").exists());

    s.put("Lotus/Lotus.adf", b"SAVED GAME");
    let out = s.sync(&[]).unwrap();
    assert_eq!((out.copied, out.kept), (0, 3));
    assert_eq!(s.read("Lotus/Lotus.adf"), b"SAVED GAME");
    // It was in no backup yet, so it is new there. The next change keeps the old version.
    assert_eq!(out.backup.unwrap().new, 4); // with FF.CFG
    s.put("Lotus/Lotus.adf", b"SAVED AGAIN");
    assert_eq!(s.sync(&[]).unwrap().backup.unwrap().changed, ["Lotus/Lotus.adf"]);
    assert_eq!(std::fs::read(s.backup.join("current/Lotus/Lotus.adf")).unwrap(), b"SAVED AGAIN");
    let older = files::walk(&s.backup.join("older"), &|_| false).unwrap();
    assert_eq!(older.len(), 1);
    assert_eq!(std::fs::read(files::join(&s.backup.join("older"), &older[0])).unwrap(), b"SAVED GAME");
}

#[test]
fn pi1541_layout_recognises_files_by_content() {
    let roms = vec![rom(1, "Tapper.d64", &["Tapper.d64"]), rom(2, "Stix", &["Disk1.d64", "Stix.crt"]),
                    rom(3, "Winter Games", &["Winter (track 1).d64", "Winter (track 2).d64"])];
    let s = Setup::new(Mode::Pi1541, roms.clone());
    // Under another name, and with a save, but the original is in the backup.
    s.put("Winter A.d64", &content(&roms[2].files[0]));
    s.put("Mine.d64", b"my own");
    job(|j| backup::run(&s.root, &s.backup, &HashSet::new(), j)).unwrap();
    s.put("Winter A.d64", b"HIGH SCORE");
    let out = s.sync(&[]).unwrap();
    assert_eq!((out.copied, out.kept), (3, 1));
    assert_eq!(s.on_drive(), ["Mine.d64", "Stix.d64", "Tapper.d64", "Winter A.d64", "Winter Games/Winter (track 2).d64"]);
    assert_eq!(s.read("Winter A.d64"), b"HIGH SCORE");
    assert_eq!(s.plan().own, ["Mine.d64"]);
}

#[test]
fn name_match_before_first_backup() {
    let s = Setup::new(Mode::Pi1541, vec![rom(1, "Tapper", &["Tapper v1.d64", "Tapper v2.d64"])]);
    let size = content(&s.server.roms()[0].files[0]).len();
    s.put("Tapper v1.d64", &vec![7; size]); // a save from before the first backup
    s.put("other/Tapper v2.d64", b"another size");
    let p = s.plan();
    assert_eq!(p.kept.iter().map(|k| k.rel.as_str()).collect::<Vec<_>>(), ["Tapper v1.d64"]);
    assert_eq!(p.copy.len(), 1);
    assert_eq!(p.own, ["other/Tapper v2.d64"]);
}

#[test]
fn unticked_and_removed_games_are_only_deleted_on_request() {
    for mode in [Mode::Gotek, Mode::Pi1541] {
        let ext = if mode == Mode::Gotek { "adf" } else { "d64" };
        let names = [format!("Robo A.{ext}"), format!("Robo B.{ext}")];
        let mut s = Setup::new(mode, vec![rom(1, "Robo", &[&names[0], &names[1]]), rom(2, "Gone", &[&format!("Gone.{ext}")])]);
        s.put("Mine/mine.d81", b"my own");
        s.sync(&[]).unwrap();
        s.picks.insert(1, HashSet::from([100]));
        s.server.state.lock().unwrap().roms.pop();
        let p = s.plan();
        let gone = if mode == Mode::Gotek { "Gone/Gone.adf" } else { "Gone.d64" };
        let unticked = format!("Robo/Robo B.{ext}");
        assert_eq!(removable(&p), [unticked.as_str(), gone]);
        assert_eq!((p.copy.len(), p.own.as_slice()), (0, &["Mine/mine.d81".to_string()][..]));

        assert_eq!(s.sync(&[]).unwrap().deleted, 0);
        assert_eq!(s.on_drive().len(), 4);
        // Own files and ticked games cannot be deleted, even if asked for.
        let out = s.sync(&[gone, "Mine/mine.d81", &format!("Robo/Robo A.{ext}")]).unwrap();
        assert_eq!(out.deleted, 1);
        assert_eq!(removable(&s.plan()), [unticked.as_str()]);
        s.sync(&[&unticked]).unwrap();
        assert_eq!(s.on_drive(), ["Mine/mine.d81".to_string(), format!("Robo/Robo A.{ext}")]);
        assert!(!s.games().join("Gone").exists(), "empty folders go too");
        // Ticking it again brings it back.
        s.picks.clear();
        assert_eq!(s.sync(&[]).unwrap().copied, 1);
    }
}

#[test]
fn empty_collection_removes_nothing() {
    let s = Setup::new(Mode::Gotek, vec![rom(1, "A", &["A.adf"])]);
    s.sync(&[]).unwrap();
    s.server.state.lock().unwrap().roms.clear();
    assert!(s.plan().removable.is_empty());
    assert_eq!(s.sync(&["A/A.adf"]).unwrap().deleted, 0);
    // And the drive still knows where the file came from.
    s.server.state.lock().unwrap().roms.push(rom(2, "B", &["B.adf"]));
    assert_eq!(removable(&s.plan()), ["A/A.adf"]);
}

#[test]
fn damaged_downloads_are_not_kept() {
    let s = Setup::new(Mode::Gotek, vec![rom(1, "A", &["A.adf"]), rom(2, "B", &["B.adf"])]);
    s.server.state.lock().unwrap().broken.insert(100);
    let out = s.sync(&[]).unwrap();
    assert_eq!((out.copied, out.failed.len()), (1, 1));
    assert_eq!(s.on_drive(), ["B/B.adf"]);
    s.server.state.lock().unwrap().broken.clear();
    assert_eq!(s.sync(&[]).unwrap().copied, 1);
}

#[test]
fn stops_without_a_safe_backup() {
    let mut s = Setup::new(Mode::Gotek, vec![rom(1, "A", &["A.adf"])]);
    let good = s.backup.clone();
    s.backup = good.join("nas not connected");
    assert!(s.sync(&[]).unwrap_err().to_string().contains("not available"));
    s.backup = s.root.join("inside");
    std::fs::create_dir(&s.backup).unwrap();
    assert!(s.sync(&[]).unwrap_err().to_string().contains("inside each other"));
    std::fs::remove_dir(&s.backup).unwrap();
    assert!(s.on_drive().is_empty());
}

#[test]
fn cancelling_stops_the_sync() {
    let s = Setup::new(Mode::Gotek, vec![rom(1, "A", &["A.adf"])]);
    let req = Request { mode: s.mode, layout: s.layout, root: &s.root, backup: None, roms: &s.server.roms(), picks: &s.picks, delete: &[], moves: &[], testkit: false, swap_lists: true };
    let job = Job { report: &|_| (), cancel: &AtomicBool::new(true) };
    assert!(sync::run(&s.server.client(), &req, &job).unwrap_err().to_string().starts_with("Cancelled"));
    assert!(s.on_drive().is_empty());
}

#[test]
fn picks_are_kept_in_notes() {
    let s = Setup::new(Mode::Gotek, vec![rom(1, "Turrican", TURRICAN), rom(2, "B", &["B.adf"]), rom(3, "C", &["C.adf"])]);
    s.server.state.lock().unwrap().notes.push((1, 1, "my own note".into(), "keep".into()));
    let romm = s.server.client();
    let roms = s.server.roms();
    let read = || -> Option<Vec<i64>> {
        let notes: Vec<Vec<Note>> = romm.all_notes(&roms).unwrap();
        let lines = picks::note_lines(Mode::Gotek, &notes[0])?;
        let (ids, bad) = picks::from_note(Mode::Gotek, &roms[0], &lines);
        assert!(bad.is_empty());
        let mut ids: Vec<i64> = ids.into_iter().collect();
        ids.sort();
        Some(ids)
    };
    assert_eq!(read(), None);
    for want in [vec![0, 1], vec![1], vec![]] {
        let files: Vec<&RomFile> = want.iter().map(|&i| &roms[0].files[i]).collect();
        romm.save_note(1, "gotek", Some(&picks::to_note(&files))).unwrap();
        assert_eq!(read(), Some(files.iter().map(|f| f.id).collect()));
        assert_eq!(s.server.state.lock().unwrap().notes.len(), 2);
    }
    romm.save_note(1, "gotek", None).unwrap();
    assert_eq!(read(), None);
    assert_eq!(s.server.state.lock().unwrap().notes[0].3, "keep");
}

#[test]
fn wrong_token_is_explained() {
    let s = Setup::new(Mode::Gotek, vec![]);
    let err = Romm::new(&s.server.url, "wrong").roms(1).unwrap_err().to_string();
    assert!(err.contains("rejected the token"), "{err}");
}

#[test]
fn restoring_adds_only_missing_files() {
    let dir = tempfile::tempdir().unwrap();
    let (from, to): (&Path, &Path) = (&dir.path().join("a"), &dir.path().join("b"));
    std::fs::create_dir_all(from.join("x")).unwrap();
    std::fs::create_dir(to).unwrap();
    std::fs::write(from.join("x/1"), b"1").unwrap();
    std::fs::write(from.join("2"), b"2").unwrap();
    std::fs::write(to.join("2"), b"mine").unwrap();
    assert_eq!(job(|j| backup::copy_missing(from, to, j)).unwrap(), 1);
    assert_eq!(std::fs::read(to.join("2")).unwrap(), b"mine");
}

fn layout_roms(ext: &str) -> Vec<Rom> {
    let n = |s: &str| format!("{s}.{ext}");
    vec![rom(1, "Tapper", &[&n("Tapper v1")]), rom(2, "Stix", &[&n("Disk1")]), rom(3, "Elvira", &[&n("Disk1"), &n("Disk2")]),
         rom(4, "1942", &[&n("1942 (Capcom)")]), rom(5, "Robo", &[&n("Robo A"), &n("Robo B")])]
}

#[test]
fn layouts() {
    let plain = |folders| Layout { folders, letters: false };
    let expected = [
        (Folders::Never, ["1942 (Capcom)", "Elvira Disk1", "Elvira Disk2", "Robo A", "Robo B", "Stix", "Tapper v1"]),
        (Folders::Always, ["1942/1942 (Capcom)", "Elvira/Disk1", "Elvira/Disk2", "Robo/Robo A", "Robo/Robo B", "Stix/Disk1", "Tapper/Tapper v1"]),
        (Folders::Several, ["1942 (Capcom)", "Elvira/Disk1", "Elvira/Disk2", "Robo/Robo A", "Robo/Robo B", "Stix", "Tapper v1"]),
    ];
    for (mode, ext) in [(Mode::Gotek, "adf"), (Mode::Pi1541, "d64")] {
        let roms = layout_roms(ext);
        let get = |layout| {
            let mut t: Vec<String> = plan::targets(mode, layout, &roms, &|_, _| true).into_iter().map(|t| t.rel).collect();
            t.sort();
            t
        };
        for (folders, want) in &expected {
            assert_eq!(get(plain(*folders)), want.map(|w| format!("{w}.{ext}")));
            let mut lettered: Vec<String> = want.iter().map(|w| {
                let l = if w.starts_with('1') { "#" } else { &w[..1] };
                format!("{l}/{w}.{ext}")
            }).collect();
            lettered.sort();
            assert_eq!(get(Layout { folders: *folders, letters: true }), lettered);
        }
    }
}

#[test]
fn changing_the_layout_recognises_and_moves_games() {
    std::thread::scope(|threads| {
        for from in Layout::all() {
            threads.spawn(move || change_layout(Mode::Gotek, "adf", from));
            threads.spawn(move || change_layout(Mode::Pi1541, "d64", from));
        }
    });
}

fn change_layout(mode: Mode, ext: &str, from: Layout) {
    for to in Layout::all().filter(|to| *to != from) {
        for with_manifest in [true, false] {
            let mut s = Setup::new(mode, layout_roms(ext));
            s.layout = from;
            s.sync(&[]).unwrap();
            // A save, which keeps the size of the disk, and an unticked version.
            let tapper = s.on_drive().into_iter().find(|f| f.contains("Tapper v1")).unwrap();
            let save = vec![7; s.read(&tapper).len()];
            s.put(&tapper, &save);
            s.put("Mine/own.d81", b"mine");
            if !with_manifest {
                std::fs::remove_file(s.root.join(files::MANIFEST)).unwrap();
            }
            s.layout = to;
            let before = s.on_drive();
            let p = s.plan();
            let case = format!("{mode:?} {from:?} -> {to:?} {with_manifest}");
            assert_eq!((p.copy.len(), p.kept.len(), p.removable.len()), (0, 7, 0), "{case}");
            assert_eq!(p.own, ["Mine/own.d81"], "{case}");

            // Nothing moves unless asked for.
            assert_eq!(s.sync(&[]).unwrap().moved, 0);
            assert_eq!(s.on_drive(), before);
            let all: Vec<String> = p.moves.iter().map(|m| m.from.clone()).collect();
            let out = s.sync_moving(&[], &all).unwrap();
            assert_eq!((out.moved, out.copied), (all.len(), 0), "{case}");
            let mut want: Vec<String> = plan::targets(mode, to, &s.server.roms(), &|_, _| true).into_iter().map(|t| t.rel).collect();
            want.push("Mine/own.d81".into());
            want.sort();
            assert_eq!(s.on_drive(), want, "{case}");
            let p = s.plan();
            assert!(p.moves.is_empty() && p.copy.is_empty(), "{case}");
            // The save came along, and the backup still mirrors the drive.
            let tapper = want.iter().find(|f| f.contains("Tapper v1")).unwrap();
            assert_eq!(s.read(tapper), save);
            let again = s.sync(&[]).unwrap().backup.unwrap();
            assert_eq!((again.new, again.changed.len()), (0, 0), "{case}");
            let current = files::walk(&mode.games_path(&s.backup.join("current")), &|r| r == "FF.CFG" || !with_manifest && r.ends_with(".lst")).unwrap();
            assert_eq!(current, want, "{case}");
        }
    }
}

#[test]
fn moving_never_overwrites() {
    let mut s = Setup::new(Mode::Gotek, vec![rom(1, "A", &["Lotus.adf"])]);
    s.sync(&[]).unwrap();
    s.layout.folders = Folders::Never;
    let p = s.plan();
    assert_eq!((p.moves[0].from.as_str(), p.moves[0].to.as_str()), ("A/Lotus.adf", "Lotus.adf"));
    std::fs::create_dir(s.root.join("Lotus.adf")).unwrap(); // in the way
    let out = s.sync_moving(&[], &["A/Lotus.adf".into()]).unwrap();
    assert_eq!(out.moved, 0);
    assert_eq!(s.on_drive(), ["A/Lotus.adf"]);
}

#[test]
fn old_versions_can_be_restored() {
    let mut s = Setup::new(Mode::Gotek, vec![rom(1, "Lotus", &["Lotus.adf"]), rom(2, "Zool", &["Zool.adf"])]);
    s.sync(&[]).unwrap();
    s.sync(&[]).unwrap(); // the backup comes before the copying, so this one has the games
    let original = s.read("Lotus/Lotus.adf");
    let save = |n: u8| original.iter().map(|b| b ^ n).collect::<Vec<u8>>(); // the same size
    s.put("Lotus/Lotus.adf", &save(1));
    s.sync(&[]).unwrap();
    s.put("Lotus/Lotus.adf", &save(2));
    s.sync(&[]).unwrap();
    // The game moves, and saves again. Its old versions are still found.
    s.layout = Layout { folders: Folders::Never, letters: true };
    s.sync_moving(&[], &["Lotus/Lotus.adf".into()]).unwrap();
    let rel = "L/Lotus.adf";
    s.put(rel, &save(3));

    let saves = || Saves::find(s.mode, s.layout, &s.root, &s.backup, &s.server.roms(), &s.picks, 1).unwrap();
    let find = || {
        let all = saves().history().unwrap();
        assert_eq!((all.len(), all[0].rel.as_str()), (1, rel));
        all[0].versions.clone()
    };
    let stored = |v: &backup::Version| {
        let dir = if v.from == "current" { s.backup.clone() } else { s.backup.join("older") };
        std::fs::read(files::join(&dir.join(&v.from), &v.rel)).unwrap()
    };
    let versions = find();
    assert_eq!(versions.iter().map(stored).collect::<Vec<_>>(), [save(2), save(1), original.clone()]);
    assert_eq!(versions.iter().map(|v| v.original).collect::<Vec<_>>(), [false, false, true]);

    let unknown = backup::Version { from: "current".into(), rel: "Zool/Zool.adf".into(), original: true };
    assert!(saves().restore(rel, &unknown).is_err(), "a version of another game");
    saves().restore(rel, &versions[1]).unwrap();
    assert_eq!(s.read(rel), save(1));
    // What was replaced had never been backed up. Now it is, and nothing else is lost.
    let after: Vec<Vec<u8>> = find().iter().map(stored).collect();
    assert_eq!(after.len(), 3);
    assert!([save(3), save(2), original.clone()].iter().all(|v| after.contains(v)));
    backup::restore(&s.root, &s.backup, rel, &find()[0]).unwrap();
    assert_eq!(s.read(rel), save(3));
    let plan = s.plan();
    assert_eq!((plan.copy.len(), plan.kept.len()), (0, 2), "still known as the RomM file");

    std::fs::rename(&s.backup, s.backup.with_extension("gone")).unwrap();
    assert!(backup::restore(&s.root, &s.backup, rel, &versions[0]).is_err());
    assert_eq!(s.read(rel), save(3));
}

#[test]
fn swap_lists() {
    let sides = ["Robocop side B.d64", "Robocop side A.d64"];
    let mut s = Setup::new(Mode::Pi1541, vec![rom(1, "Robocop", &sides), rom(2, "Tapper", &["Tapper.d64"])]);
    let list = |s: &Setup| {
        let all = files::walk(&s.games(), &|r| !r.ends_with(".lst") && r.contains('.')).unwrap();
        all.into_iter().map(|r| (r.clone(), String::from_utf8(s.read(&r)).unwrap())).collect::<Vec<_>>()
    };
    let text = "Robocop side A.d64\r\nRobocop side B.d64\r\n\0".to_string();
    assert_eq!(s.sync(&[]).unwrap().lists, 1);
    assert_eq!(list(&s), [("Robocop/Robocop.lst".to_string(), text.clone())]);
    assert_eq!(s.sync(&[]).unwrap().lists, 0);
    assert!(s.backup.join("current/1541/games/Robocop").exists());
    assert!(!s.backup.join("current/1541/games/Robocop/Robocop.lst").exists(), "it can be made again");

    // They follow the games, also away.
    s.layout = Layout { folders: Folders::Never, letters: false };
    let moves: Vec<String> = s.plan().moves.into_iter().map(|m| m.from).collect();
    s.sync_moving(&[], &moves).unwrap();
    assert_eq!(list(&s), [("Robocop.lst".to_string(), text)]);
    assert!(!s.games().join("Robocop").exists());
    s.picks.insert(1, HashSet::from([101]));
    s.sync(&["Robocop side B.d64"]).unwrap();
    assert_eq!(list(&s), []);

    // A list the user made or changed is theirs, and is backed up.
    s.put("Robocop.lst", b"mine");
    s.picks.clear();
    assert_eq!(s.sync(&[]).unwrap().lists, 0);
    assert_eq!(list(&s), [("Robocop.lst".to_string(), "mine".to_string())]);
    assert!(s.backup.join("current/1541/games/Robocop.lst").exists());

    // Games of another collection stay, and so do their lists.
    std::fs::remove_file(s.games().join("Robocop.lst")).unwrap();
    s.sync(&[]).unwrap();
    s.server.state.lock().unwrap().roms.remove(0);
    s.sync(&[]).unwrap();
    assert_eq!(list(&s).len(), 1);
}

#[test]
fn everdrive_gets_the_whole_library() {
    let sonic: &[&str] = &["Sonic (W) [!].gen", "Sonic (J) [b1].gen"];
    let mut gone = rom(5, "B", &["B.gen"]);
    gone.missing_from_fs = true;
    let roms = vec![rom(1, "Sonic", sonic), rom(2, "3 Ninjas", &["3 Ninjas.gen"]), rom(3, "Doom (32X)", &["Doom.32x", "manual.pdf"]),
                    rom(4, "Zoop", &["Zoop.gen"]), gone];
    let s = Setup::new(Mode::Everdrive, roms);
    for platforms in [true, false] {
        s.server.state.lock().unwrap().platforms = platforms;
        let ids: Vec<i64> = s.server.client().library(Mode::Everdrive.platforms()).unwrap().iter().map(|r| r.id).collect();
        assert_eq!(ids, [1, 2, 3, 4], "without the game that is gone");
    }
    assert!(s.server.client().library(&["no such platform"]).unwrap().is_empty());
    // A server that does not know the filter.
    s.server.state.lock().unwrap().roms[3].platform_slug = Some("sms".into());
    assert_eq!(s.server.client().library(Mode::Everdrive.platforms()).unwrap().len(), 3);
    s.server.state.lock().unwrap().roms[3].platform_slug = Some("genesis".into());

    s.put("MEGA/gamedata/Sonic/save.srm", b"SAVE 1");
    s.put("MEGA/bios/mcd.bin", b"bios");
    s.put("Homebrew/mine.bin", b"my own");
    s.put("Elsewhere/zoop.gen", &content(&s.server.roms()[3].files[0])); // recognised by content
    let all = ["0-9/3 Ninjas/3 Ninjas.gen", "D/Doom (32X)/Doom.32x", "Elsewhere/zoop.gen", "Homebrew/mine.bin",
               "MEGA/bios/mcd.bin", "MEGA/gamedata/Sonic/save.srm", "S/Sonic/Sonic (J) [b1].gen", "S/Sonic/Sonic (W) [!].gen"];
    let out = s.sync(&[]).unwrap();
    assert_eq!((out.copied, out.kept, out.failed.len()), (4, 1, 0));
    assert_eq!(s.on_drive(), all);
    assert_eq!(s.plan().own, ["Homebrew/mine.bin"], "nothing in MEGA is a game");

    // Saves and own files are backed up, but not the games, which RomM has.
    s.put("MEGA/gamedata/Sonic/save.srm", b"SAVE 2");
    let out = s.sync(&[]).unwrap();
    assert_eq!((out.copied, out.kept), (0, 5));
    assert_eq!(out.backup.unwrap().changed, ["MEGA/gamedata/Sonic/save.srm"]);
    let saved = files::walk(&s.backup.join("current"), &|_| false).unwrap();
    assert_eq!(saved, ["Homebrew/mine.bin", "MEGA/bios/mcd.bin", "MEGA/gamedata/Sonic/save.srm"]);
}

#[test]
fn everdrive_finds_the_folder_with_games() {
    let s = Setup::new(Mode::Everdrive, vec![rom(1, "Zoop", &["Zoop.gen"]), rom(2, "3 Ninjas", &["3 Ninjas.gen"])]);
    s.put("MEGA/A/x.dat", b"system");
    assert_eq!(s.games(), s.root);
    std::fs::create_dir_all(s.root.join("My games/Z")).unwrap();
    assert_eq!(s.games(), s.root.join("My games"));
    let out = s.sync(&[]).unwrap();
    assert_eq!((out.copied, out.failed.len()), (2, 0));
    assert_eq!(s.on_drive(), ["0-9/3 Ninjas/3 Ninjas.gen", "Z/Zoop/Zoop.gen"]);
    let p = s.plan();
    assert_eq!((p.kept.len(), p.moves.len(), p.own.len()), (2, 0, 0));
    std::fs::create_dir_all(s.root.join("Other/B")).unwrap();
    assert_eq!(s.games(), s.root, "not clear which one");
}

#[test]
fn everdrive_deletes_only_what_romm_or_the_backup_has() {
    let names: &[&str] = &["Sonic (W).gen", "Sonic (J).gen", "Sonic (E).gen"];
    let mut s = Setup::new(Mode::Everdrive, vec![rom(1, "Sonic", names), rom(2, "Gone", &["Gone.gen"])]);
    s.sync(&[]).unwrap();
    s.picks.insert(1, HashSet::from([100]));
    s.server.state.lock().unwrap().roms.pop();
    // Same size, so it looks like RomM's, but it is a patched game.
    let size = s.read("S/Sonic/Sonic (E).gen").len();
    s.put("S/Sonic/Sonic (E).gen", &vec![7; size]);
    let out = s.sync(&["S/Sonic/Sonic (J).gen", "S/Sonic/Sonic (E).gen", "G/Gone/Gone.gen"]).unwrap();
    assert_eq!(out.deleted, 2);
    assert_eq!(s.on_drive(), ["S/Sonic/Sonic (E).gen", "S/Sonic/Sonic (W).gen"]);
    let saved = files::walk(&s.backup.join("current"), &|_| false).unwrap();
    assert_eq!(saved, ["G/Gone/Gone.gen"], "RomM does not have it any more");
}

fn kept(p: &Plan) -> Vec<(i64, &str)> {
    p.kept.iter().map(|k| (k.file_id, k.rel.as_str())).collect()
}

#[test]
fn a_zip_never_stands_for_other_games_in_its_folder() {
    let mut s = Setup::new(Mode::Gotek, vec![rom(1, "Lotus", &["Lotus.zip", "Lotus v2.adf"])]);
    s.layout.folders = Folders::Several;
    s.sync(&[]).unwrap();
    s.sync(&[]).unwrap(); // so that the backup has them
    assert_eq!(s.on_drive(), ["Lotus/Lotus v2.adf", "Lotus/Lotus/x.adf"]);
    s.picks.insert(1, HashSet::from([101]));
    let p = s.plan();
    assert_eq!((kept(&p), removable(&p)), (vec![(101, "Lotus/Lotus v2.adf")], vec!["Lotus/Lotus"]));
    s.sync(&["Lotus", "Lotus/Lotus"]).unwrap();
    assert_eq!(s.on_drive(), ["Lotus/Lotus v2.adf"]);
}

#[test]
fn a_zip_never_claims_the_users_folder() {
    for folders in [Folders::Always, Folders::Several, Folders::Never] {
        let mut s = Setup::new(Mode::Gotek, vec![rom(1, "Turrican", &["Turrican.zip"])]);
        s.layout.folders = folders;
        s.put("Turrican/mine.adf", b"mine");
        s.picks.insert(1, HashSet::new());
        let p = s.plan();
        assert_eq!((removable(&p), p.own.as_slice()), (vec![], &["Turrican/mine.adf".to_string()][..]), "{folders:?}");
        s.picks.clear();
        assert_eq!(s.sync(&[]).unwrap().failed.len(), 0, "{folders:?}");
        s.sync(&[]).unwrap();
        s.picks.insert(1, HashSet::new());
        let all: Vec<String> = s.plan().removable.into_iter().map(|r| r.rel).collect();
        s.sync(&all.iter().map(String::as_str).collect::<Vec<_>>()).unwrap();
        assert_eq!(s.on_drive(), ["Turrican/mine.adf"], "{folders:?}");
    }
}

#[test]
fn own_files_in_the_folder_of_a_zip_survive() {
    // A zip and another version share a folder, and switching between them mixes nothing up.
    let mut s = Setup::new(Mode::Gotek, vec![rom(1, "Turrican", &["Turrican.zip", "Turrican [a].adf"])]);
    s.layout.folders = Folders::Several;
    s.picks.insert(1, HashSet::from([101]));
    s.put("Turrican/Turrican [a].adf", &content(&s.server.roms()[0].files[1]));
    s.sync(&[]).unwrap();
    s.picks.insert(1, HashSet::from([100]));
    let out = s.sync(&[]).unwrap();
    assert_eq!((out.copied, out.failed.len()), (1, 0));
    let p = s.plan();
    assert_eq!((p.kept.len(), removable(&p)), (1, vec!["Turrican/Turrican [a].adf"]));
}

#[test]
fn zips_move_between_layouts() {
    for from in Layout::all() {
        for to in Layout::all().filter(|to| *to != from) {
            let case = format!("{from:?} -> {to:?}");
            let mut s = Setup::new(Mode::Gotek, vec![rom(1, "Lotus", &["Lotus.zip"])]);
            s.layout = from;
            s.sync(&[]).unwrap();
            let there = s.on_drive()[0].clone();
            s.put(&there, b"SAVE");
            s.sync(&[]).unwrap();
            s.layout = to;
            let moves: Vec<String> = s.plan().moves.into_iter().map(|m| m.from).collect();
            let out = s.sync_moving(&[], &moves).unwrap();
            assert_eq!((out.moved, out.copied), (moves.len(), 0), "{case}");
            let p = s.plan();
            assert_eq!((p.moves.len(), p.copy.len(), p.kept.len()), (0, 0, 1), "{case}");
            assert_eq!(s.on_drive().len(), 1, "{case}");
            assert_eq!(s.read(&s.on_drive()[0]), b"SAVE", "{case}");
        }
    }
}

#[test]
fn games_with_the_same_file_name_are_not_mixed_up() {
    for old_manifest in [false, true] {
        for gone in [false, true] {
            let mut a = rom(1, "Tapper", &["Tapper.d64"]);
            let mut b = rom(2, "Tapper II", &["Tapper.d64"]);
            // Files of the same size, but not the same.
            a.files[0].sha1_hash = Some("a".repeat(40));
            b.files[0].sha1_hash = Some("b".repeat(40));
            let mut s = Setup::new(Mode::Pi1541, vec![a, b]);
            let size = content(&s.server.roms()[0].files[0]).len();
            s.put("Tapper.d64", &vec![1; size]);
            s.put("Tapper (200).d64", &vec![2; size]);
            let mut json = serde_json::json!({"files": {
                "1541/games/Tapper.d64": "a".repeat(40), "1541/games/Tapper (200).d64": "b".repeat(40)}});
            if !old_manifest {
                json["ids"] = serde_json::json!({"1541/games/Tapper.d64": 100, "1541/games/Tapper (200).d64": 200});
            }
            std::fs::write(s.root.join(files::MANIFEST), json.to_string()).unwrap();
            assert_eq!(kept(&s.plan()), [(100, "Tapper.d64"), (200, "Tapper (200).d64")]);
            if gone {
                s.server.state.lock().unwrap().roms.remove(0);
            } else {
                s.picks.insert(1, HashSet::new());
            }
            for _ in 0..2 {
                let p = s.plan();
                let case = format!("old {old_manifest} gone {gone}");
                assert_eq!(kept(&p), [(200, "Tapper (200).d64")], "{case}");
                assert_eq!(removable(&p), ["Tapper.d64"], "{case}");
                assert!(p.moves.is_empty() && p.copy.is_empty(), "nothing can move there yet: {case}");
                s.sync(&[]).unwrap();
            }
            s.sync(&["Tapper.d64"]).unwrap();
            assert_eq!(s.read("Tapper (200).d64"), vec![2; size]);
            assert_eq!(s.on_drive(), ["Tapper (200).d64"]);
        }
    }
}

#[test]
fn a_new_game_does_not_take_the_file_of_another() {
    let s = Setup::new(Mode::Pi1541, vec![rom(1, "Tapper", &["Tapper.d64"])]);
    s.sync(&[]).unwrap();
    let size = s.read("Tapper.d64").len();
    s.put("Tapper.d64", &vec![7; size]); // saved
    let mut new = rom(2, "Another", &["Tapper.d64"]);
    new.files[0].sha1_hash = None; // the server's copy cannot be told apart by its name
    s.server.state.lock().unwrap().roms = vec![new];
    let mut other = rom(3, "Third", &["Tapper.d64"]);
    other.files[0].sha1_hash = Some("c".repeat(40));
    s.server.state.lock().unwrap().roms = vec![other];
    let p = s.plan();
    assert_eq!((kept(&p), removable(&p), p.copy.len()), (vec![], vec!["Tapper.d64"], 1));
    assert_eq!(p.copy[0].rel, "Tapper (300).d64", "beside the one that is there");
}

#[test]
fn files_that_differ_from_romm_are_reported() {
    let s = Setup::new(Mode::Everdrive, vec![rom(1, "Sonic", &["Sonic.gen"]), rom(2, "Zoop", &["Zoop.gen"])]);
    s.sync(&[]).unwrap();
    assert!(s.plan().differs.is_empty());
    s.put("S/Sonic/Sonic.gen", b"cut off");
    assert_eq!(s.plan().differs, ["S/Sonic/Sonic.gen"]);
    // Replaced in RomM: the drive keeps its own, but says so, also after the next sync.
    s.server.state.lock().unwrap().roms[1].files[0].sha1_hash = Some("d".repeat(40));
    for _ in 0..2 {
        assert_eq!(s.plan().differs, ["S/Sonic/Sonic.gen", "Z/Zoop/Zoop.gen"]);
        s.sync(&[]).unwrap();
    }
}

#[test]
fn everdrive_games_folder_stays_the_same() {
    let mut s = Setup::new(Mode::Everdrive, vec![rom(1, "Zoop", &["Zoop.gen"])]);
    std::fs::create_dir_all(s.root.join("My games/Z")).unwrap();
    s.sync(&[]).unwrap();
    s.server.state.lock().unwrap().roms.push(rom(2, "Sonic", &["Sonic.gen"]));
    s.layout.letters = false;
    let out = s.sync_moving(&[], &["Z/Zoop/Zoop.gen".into()]).unwrap();
    assert_eq!((out.moved, out.copied), (1, 1));
    let games = || files::walk(&s.root, &|r| r == files::MANIFEST).unwrap();
    assert_eq!(games(), ["My games/Sonic/Sonic.gen", "My games/Zoop/Zoop.gen"]);
    let p = s.plan();
    assert_eq!((p.kept.len(), p.moves.len(), p.copy.len()), (2, 0, 0));

    // The same for games in the root, when another folder looks like a games folder.
    let mut s = Setup::new(Mode::Everdrive, vec![rom(1, "Zoop", &["Zoop.gen"])]);
    s.layout.letters = false;
    s.sync(&[]).unwrap();
    std::fs::create_dir_all(s.root.join("Homebrew/A")).unwrap();
    assert_eq!(kept(&s.plan()), [(100, "Zoop/Zoop.gen")]);
}

#[test]
fn an_interrupted_sync_remembers_what_it_copied() {
    let names: Vec<String> = (0..3).map(|i| format!("Game {i}.zip")).collect();
    let roms = names.iter().enumerate().map(|(i, n)| rom(i as i64 + 1, &n[..6], &[n])).collect();
    let s = Setup::new(Mode::Gotek, roms);
    let req = Request { mode: s.mode, layout: s.layout, root: &s.root, backup: None, roms: &s.server.roms(), picks: &s.picks, delete: &[], moves: &[], testkit: false, swap_lists: true };
    let seen = Mutex::new(None);
    let report = |e| {
        if matches!(e, floppy_core::Event::Progress { done: 2, .. }) {
            *seen.lock().unwrap() = Some(Manifest::load(&s.root).files.len()); // the stick is pulled out here
        }
    };
    sync::run(&s.server.client(), &req, &Job { report: &report, cancel: &AtomicBool::new(false) }).unwrap();
    assert!(seen.lock().unwrap().unwrap() >= 1);
}
