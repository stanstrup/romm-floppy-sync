//! Reading and writing on the drive. Nothing here ever overwrites a file.

use crate::names::{safe, split_ext, suffix};
use crate::mode::Mode;
use anyhow::{bail, Context, Result};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

pub const PART: &str = ".romm-part";
/// List of the files this program put on the drive, in its root.
pub const MANIFEST: &str = ".romm-floppy-sync.json";
const SYSTEM: &[&str] = &[
    "system volume information", "$recycle.bin", "lost+found", ".spotlight-v100", ".trashes",
    ".fseventsd", ".temporaryitems", ".ds_store",
];
/// No floppy image is near this size: stops a broken archive from filling the memory.
const MAX_UNPACKED: u64 = 256 << 20;

/// Files and folders that the operating system keeps on drives.
pub fn is_system(name: &str) -> bool {
    SYSTEM.contains(&name.to_lowercase().as_str()) || name.starts_with("._") || name.starts_with(".Trash-")
}

/// All files below `root`, as relative paths with forward slashes. An unreadable folder is an
/// error, because it could hide saved games. Links are not followed.
pub fn walk(root: &Path, skip: &dyn Fn(&str) -> bool) -> Result<Vec<String>> {
    fn go(dir: &Path, prefix: &str, skip: &dyn Fn(&str) -> bool, out: &mut Vec<String>) -> Result<()> {
        let damaged = || format!("Cannot read {}. The drive may be damaged: let your system check it for errors", dir.display());
        let entries = fs::read_dir(dir).with_context(damaged)?;
        for e in entries {
            let e = e.with_context(damaged)?;
            let name = e.file_name().to_string_lossy().into_owned();
            let rel = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
            if is_system(&name) || skip(&rel) {
                continue;
            }
            let kind = e.file_type()?;
            if kind.is_dir() {
                go(&e.path(), &rel, skip, out)?;
            } else if kind.is_file() {
                out.push(rel);
            }
        }
        Ok(())
    }
    let mut out = vec![];
    go(root, "", skip, &mut out)?;
    out.sort();
    Ok(out)
}

/// Join a relative path with forward slashes.
pub fn join(root: &Path, rel: &str) -> PathBuf {
    rel.split('/').filter(|p| !p.is_empty()).fold(root.to_path_buf(), |p, part| p.join(part))
}

pub fn exists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

fn part_of(target: &Path) -> PathBuf {
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(PART);
    target.with_file_name(name)
}

pub fn write_synced(path: &Path, data: &[u8]) -> Result<()> {
    let mut f = File::create(path)?;
    f.write_all(data)?;
    f.sync_all()?;
    Ok(())
}

/// Rename, but never onto something that exists.
pub fn rename_new(from: &Path, to: &Path) -> Result<()> {
    if exists(to) {
        bail!("{} already exists", to.display());
    }
    fs::rename(from, to)?;
    Ok(())
}

fn remove_part(part: &Path) -> Result<()> {
    if part.is_dir() {
        fs::remove_dir_all(part)?;
    } else if exists(part) {
        fs::remove_file(part)?;
    }
    Ok(())
}

/// Write beside the target and then rename, so that a file is there in full or not at all.
fn put(target: &Path, fill: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    if exists(target) {
        bail!("{} already exists", target.display());
    }
    fs::create_dir_all(target.parent().context("no folder")?)?;
    let part = part_of(target);
    remove_part(&part)?; // left over from an interrupted run
    let result = fill(&part).and_then(|()| rename_new(&part, target));
    if result.is_err() {
        let _ = remove_part(&part);
    }
    result
}

pub fn write_new(target: &Path, data: &[u8]) -> Result<()> {
    put(target, |part| write_synced(part, data))
}

/// Replace a file this program owns, such as the manifest or a backup copy.
pub fn replace(target: &Path, data: &[u8]) -> Result<()> {
    let part = part_of(target);
    write_synced(&part, data)?;
    fs::rename(&part, target)?;
    Ok(())
}

fn read_limited(r: impl Read) -> Result<Vec<u8>> {
    let mut data = vec![];
    r.take(MAX_UNPACKED + 1).read_to_end(&mut data)?;
    if data.len() as u64 > MAX_UNPACKED {
        bail!("the archive unpacks to more than any floppy image");
    }
    Ok(data)
}

/// Put a download on the drive. A .zip becomes a folder with the images inside, and an .adz
/// becomes an .adf.
pub fn install(mode: Mode, target: &Path, source_name: &str, data: &[u8]) -> Result<()> {
    match suffix(source_name).as_str() {
        ".zip" => {
            let mut zip = zip::ZipArchive::new(Cursor::new(data)).context("damaged zip")?;
            let mut images = vec![];
            for i in 0..zip.len() {
                let member = zip.by_index(i).context("damaged zip")?;
                let name = member.name().replace('\\', "/");
                if member.is_file() && mode.is_image(&suffix(&name)) {
                    images.push((name, read_limited(member)?));
                }
            }
            if images.is_empty() {
                bail!("no disk images inside the zip");
            }
            put(target, |part| {
                fs::create_dir(part)?;
                let mut used = HashSet::new();
                for (name, data) in &images {
                    let mut out = safe(name.rsplit('/').next().unwrap_or(name));
                    if used.contains(&out.to_lowercase()) {
                        out = safe(name);
                    }
                    let (stem, ext) = split_ext(&out);
                    let (stem, ext) = (stem.to_string(), ext.to_string());
                    let mut n = 2;
                    while !used.insert(out.to_lowercase()) {
                        out = format!("{stem} ({n}){ext}");
                        n += 1;
                    }
                    write_synced(&part.join(out), data)?;
                }
                Ok(())
            })
        }
        ".adz" => {
            let data = read_limited(flate2::read::GzDecoder::new(data)).context("damaged adz")?;
            write_new(target, &data)
        }
        _ => write_new(target, data),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("a.adf");
        write_new(&f, b"old").unwrap();
        assert!(write_new(&f, b"new").is_err());
        assert!(install(Mode::Gotek, &f, "a.adf", b"new").is_err());
        fs::write(dir.path().join("b"), b"x").unwrap();
        assert!(rename_new(&dir.path().join("b"), &f).is_err());
        assert_eq!(fs::read(&f).unwrap(), b"old");
    }

    #[test]
    fn unpacks() {
        let dir = tempfile::tempdir().unwrap();
        let mut zip = zip::ZipWriter::new(Cursor::new(vec![]));
        for (n, d) in [("x/Disk.adf", "1"), ("y/disk.adf", "2"), ("../../evil.adf", "3"), ("read.me", "4")] {
            zip.start_file(n, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(d.as_bytes()).unwrap();
        }
        let data = zip.finish().unwrap().into_inner();
        let target = dir.path().join("game/set");
        install(Mode::Gotek, &target, "set.zip", &data).unwrap();
        assert_eq!(walk(dir.path(), &|_| false).unwrap(),
                   ["game/set/Disk.adf", "game/set/evil.adf", "game/set/y_disk.adf"]);
        let mut gz = flate2::write::GzEncoder::new(vec![], Default::default());
        gz.write_all(b"disk").unwrap();
        let adf = dir.path().join("a.adf");
        install(Mode::Gotek, &adf, "a.adz", &gz.finish().unwrap()).unwrap();
        assert_eq!(fs::read(adf).unwrap(), b"disk");
        // A failure leaves nothing behind.
        assert!(install(Mode::Gotek, &dir.path().join("bad"), "bad.zip", b"junk").is_err());
        assert!(install(Mode::Gotek, &dir.path().join("bad.adf"), "bad.adz", b"junk").is_err());
        assert_eq!(walk(dir.path(), &|_| false).unwrap().len(), 4);
    }
}
