//! Formats a virtual disk with the real code. Needs administrator rights, so it only runs when
//! asked for: cargo test -p floppy-core --test format -- --ignored
#![allow(unused_imports)]

use floppy_core::drive;
use std::path::Path;
use std::process::Command;

fn sh(cmd: &str, args: &[&str]) -> String {
    let out = Command::new(cmd).args(args).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    assert!(out.status.success(), "{cmd} {args:?}: {text} {}", String::from_utf8_lossy(&out.stderr));
    text
}

#[cfg(target_os = "linux")]
#[test]
#[ignore]
fn formats_a_virtual_disk() {
    for (mb, want_mb) in [(300u64, 299u64), (40_000, 32_000)] {
        let image = std::env::temp_dir().join(format!("floppy-{mb}.img"));
        std::fs::File::create(&image).unwrap().set_len(mb << 20).unwrap(); // sparse
        let dev = sh("losetup", &["-Pf", "--show", image.to_str().unwrap()]);
        let size = (mb << 20).to_string();
        let run = |size: &str| Command::new("sh")
            .args(["-c", drive::linux::FORMAT, "sh", &dev, size, "PI1541"]).output().unwrap();
        assert!(!run("12345").status.success(), "a disk of another size is refused");
        for _ in 0..2 { // also when it already has a partition
            let out = run(&size);
            let err = String::from_utf8_lossy(&out.stderr).into_owned();
            let table = sh("sfdisk", &["-d", &dev]);
            assert!(out.status.success(), "{err}");
            assert!(table.contains("label: dos") && table.contains("type=c"), "{table}");
            let sectors: u64 = table.split("size=").nth(1).unwrap().split(',').next().unwrap().trim().parse().unwrap();
            assert_eq!(sectors / 2048, want_mb);
            let info = sh("blkid", &["-p", &format!("{dev}p1")]);
            assert!(info.contains("FAT32") && info.contains("PI1541"), "{info}");
        }
        sh("losetup", &["-d", &dev]);
        std::fs::remove_file(image).unwrap();
    }
}

#[cfg(target_os = "macos")]
#[test]
#[ignore]
fn formats_a_virtual_disk() {
    for mb in [300u64, 40_000] {
        let image = std::env::temp_dir().join(format!("floppy-{mb}"));
        let path = format!("{}.sparseimage", image.display());
        sh("hdiutil", &["create", "-size", &format!("{mb}m"), "-type", "SPARSE", "-layout", "NONE", image.to_str().unwrap()]);
        let dev = sh("hdiutil", &["attach", "-nomount", &path]);
        let id = dev.split_whitespace().next().unwrap().trim_start_matches("/dev/").to_string();
        let find = || drive::macos::list_with(true).unwrap().into_iter().find(|d| d.id == id).expect("listed");
        assert!(!drive::list().unwrap().iter().any(|d| d.id == id), "disk images are normally hidden");
        for _ in 0..2 {
            drive::macos::format(&find(), "PI1541").unwrap();
            let d = find();
            assert_eq!((d.table.as_str(), d.sector, d.volumes.len()), ("MBR", 512, 1), "{d:?}");
            assert_eq!((d.volumes[0].fs.as_str(), d.volumes[0].label.as_str()), ("FAT32", "PI1541"));
            std::fs::write(Path::new(&d.volumes[0].root).join("test.d64"), b"x").unwrap();
            assert!(drive::check_format(&d).is_err(), "has a disk image");
        }
        drive::macos::eject(&find()).unwrap();
        assert!(!drive::macos::list_with(true).unwrap().iter().any(|d| d.id == id), "ejected");
        std::fs::remove_file(path).unwrap();
    }
}

#[cfg(windows)]
#[test]
#[ignore]
fn formats_a_virtual_disk() {
    for mb in [300u64, 40_000] {
        let image = std::env::temp_dir().join(format!("floppy-{mb}.vhdx"));
        let _ = std::fs::remove_file(&image);
        let script = std::env::temp_dir().join("floppy-diskpart.txt");
        let diskpart = |text: String| {
            std::fs::write(&script, text).unwrap();
            sh("diskpart", &["/s", script.to_str().unwrap()]);
        };
        let file = image.display();
        diskpart(format!("create vdisk file=\"{file}\" maximum={mb} type=expandable\r\nselect vdisk file=\"{file}\"\r\nattach vdisk\r\n"));
        let ps = |s: &str| drive::windows::run_script(s).unwrap().trim().to_string();
        let n: u32 = ps(&format!("(Get-DiskImage '{file}').Number")).parse().unwrap();
        let size = mb << 20;
        let guard = "$d.BusType -eq 'File Backed Virtual'";
        let expected = drive::Drive { id: n.to_string(), name: "".into(), size, sector: 512, table: "".into(), volumes: vec![] };
        let bad = drive::windows::format_script(n, size, "PI1541", &drive::windows::guard(&expected));
        assert!(drive::windows::run_script(&bad).is_err(), "not a USB drive");
        assert!(drive::windows::run_script(&drive::windows::format_script(n, 12345, "X", guard)).is_err(), "other size");
        for _ in 0..2 {
            ps(&drive::windows::format_script(n, size, "PI1541", guard));
            let got = ps(&format!("$p = Get-Partition -DiskNumber {n}; $v = $p | Get-Volume; \
                \"$((Get-Disk {n}).PartitionStyle) $($v.FileSystem) $($v.FileSystemLabel) $([int]($p.Size/1MB)) $([bool]$p.DriveLetter)\""));
            let want = if mb == 300 { "MBR FAT32 PI1541 29" } else { "MBR FAT32 PI1541 32000" };
            assert!(got.starts_with(want) && got.ends_with("True"), "{got}");
        }
        // The part of the guard that knows the card by its serial number.
        let letter = ps(&format!("(Get-Partition -DiskNumber {n}).DriveLetter"));
        let serial = ps(&format!("(Get-CimInstance Win32_LogicalDisk -Filter \"DeviceID='{letter}:'\").VolumeSerialNumber"));
        for (serial, same) in [(serial.as_str(), "True"), ("0BAD0BAD", "False")] {
            let v = drive::Volume { root: format!("{letter}:\\"), label: "".into(), fs: "FAT32".into(), serial: serial.into() };
            let guard = drive::windows::guard(&drive::Drive { volumes: vec![v], ..expected.clone() });
            let (_, by_serial) = guard.split_once(" -and ").unwrap();
            assert_eq!(ps(by_serial), same);
        }
        // A virtual disk cannot be ejected, but it can be locked, unless a file is open.
        let root = format!("{}:\\", ps(&format!("(Get-Partition -DiskNumber {n}).DriveLetter")));
        let open = std::fs::File::create(Path::new(&root).join("open.txt")).unwrap();
        assert!(drive::windows::eject_volume(&root).unwrap_err().to_string().contains("in use"));
        drop(open);
        if let Err(e) = drive::windows::eject_volume(&root) {
            assert!(!e.to_string().contains("in use"), "{e:#}");
        }
        println!("{mb} MB: formatted twice, now cleaning up");
        ps(&format!("Dismount-DiskImage '{file}' | Out-Null"));
        let _ = std::fs::remove_file(&image);
    }
}
