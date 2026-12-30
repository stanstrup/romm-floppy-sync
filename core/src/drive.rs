//! Finding USB sticks and SD cards, and formatting them. The work is done by the tools of the
//! operating system: PowerShell, lsblk and mkfs.vfat, or diskutil.

use crate::files::walk;
use crate::mode::Mode;
use crate::names::suffix;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::{Command, Stdio};

/// Bigger disks may be backup disks, so they are only formatted when they are empty.
const MAX_FORMAT_SIZE: u64 = 256 << 30;
/// Windows cannot make FAT32 partitions over 32 GB, and floppy images need far less.
const MAX_PARTITION_MB: u64 = 32000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Volume {
    /// Where it can be opened, such as `F:\` or `/media/me/GOTEK`. Empty if it is not mounted.
    pub root: String,
    pub label: String,
    /// "FAT32", or what the system calls it. Empty if it is unformatted.
    pub fs: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Drive {
    /// What the system calls the whole disk: "2", "sdb" or "disk4".
    pub id: String,
    pub name: String,
    pub size: u64,
    pub sector: u64,
    /// "MBR", "GPT" or empty.
    pub table: String,
    pub volumes: Vec<Volume>,
}

impl Drive {
    /// What the user must type before the disk is erased.
    pub fn confirm_phrase(&self) -> String {
        let letter = self.volumes.iter().find_map(|v| v.root.strip_suffix(":\\"));
        match (letter, self.id.parse::<u32>()) {
            (Some(l), _) => format!("ERASE {l}"),
            (None, Ok(n)) => format!("ERASE DISK {n}"),
            (None, Err(_)) => format!("ERASE {}", self.id),
        }
    }
}

fn run(cmd: &mut Command) -> Result<String> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // no console window
    }
    let out = cmd.stdin(Stdio::null()).output().with_context(|| format!("Cannot run {name}"))?;
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let more = String::from_utf8_lossy(&out.stdout).trim().to_string();
        bail!("{}", if !text.is_empty() { text } else if !more.is_empty() { more } else { format!("{name} failed") });
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Problems and warnings about the drive itself, for one of its volumes.
pub fn check(mode: Mode, drive: &Drive, volume: &Volume) -> (Vec<String>, Vec<String>) {
    let (mut problems, mut warnings) = (vec![], vec![]);
    if drive.sector != 512 && mode == Mode::Gotek {
        problems.push(format!(
            "This stick uses {}-byte sectors, and FlashFloppy can only read 512. Formatting cannot \
             change that, so use another stick.", drive.sector));
    }
    if mode == Mode::Everdrive && volume.fs.eq_ignore_ascii_case("exFAT") && !volume.root.is_empty() {
        warnings.push("The card is exFAT. Some EverDrives can only read FAT32.".into());
    } else if volume.fs != "FAT32" {
        let is = if volume.fs.is_empty() { "not formatted" } else { &volume.fs };
        problems.push(format!("The drive is {is}, but {} needs FAT32.", mode.emulator()));
    } else if volume.root.is_empty() {
        problems.push("The drive is not mounted. Open it in your file manager, then refresh.".into());
    }
    if drive.table == "GPT" {
        warnings.push(format!(
            "The drive has a GPT partition table. If {} cannot read it, format it.", mode.emulator()));
    }
    (problems, warnings)
}

/// Check that a disk may be erased. Returns what the user should know first.
pub fn check_format(drive: &Drive) -> Result<Vec<String>> {
    let mut notes = vec![];
    for v in &drive.volumes {
        if v.root.is_empty() {
            if !v.fs.is_empty() {
                notes.push(format!("Its {} partition {} could not be looked at.", v.fs, v.label).replace("  ", " "));
            }
            continue;
        }
        let files = match walk(Path::new(&v.root), &|_| false) {
            Ok(f) => f,
            Err(_) if v.fs.is_empty() => continue, // unformatted
            Err(e) => bail!("Could not check {} for disk images ({e:#}), so it is not formatted.", v.root),
        };
        let image = files.iter().find(|f| {
            let ext = suffix(f);
            // Many other files have these names too, such as a Pi1541's own kernel.
            let vague = [".img", ".zip", ".bin", ".md", ".rom"].contains(&ext.as_str());
            !vague && Mode::ALL.iter().any(|m| m.is_playable(&ext))
        });
        if let Some(image) = image {
            bail!("{} has games ({image}), which may hold saved games. Back them up and delete \
                   them first.", v.root);
        }
        if drive.size > MAX_FORMAT_SIZE && !files.is_empty() {
            bail!("{} is {} GB and not empty. Disks over {} GB are only formatted when they are empty.",
                  drive.name, drive.size >> 30, MAX_FORMAT_SIZE >> 30);
        }
        if !files.is_empty() {
            notes.push(format!("{} holds {} files, which will be lost.", v.root, files.len()));
        }
    }
    Ok(notes)
}

/// Erase a disk and make it FAT32. `typed` must be the confirm phrase.
pub fn format(expected: &Drive, label: &str, typed: &str) -> Result<()> {
    if typed.trim() != expected.confirm_phrase() {
        bail!("Type {} to confirm.", expected.confirm_phrase());
    }
    // Look again: another disk may have taken its place.
    let now = list()?.into_iter().find(|d| d.id == expected.id);
    let drive = now.filter(|d| d == expected).context("The drive has changed. Refresh and try again.")?;
    check_format(&drive)?;
    os::format(&drive, label)
}

/// Finish writing and let go of the drive, so that it can be unplugged.
pub fn eject(root: &str) -> Result<()> {
    let drive = list()?.into_iter().find(|d| !root.is_empty() && d.volumes.iter().any(|v| v.root == root));
    os::eject(&drive.context("The drive is not there any more.")?)
}

/// USB sticks and memory cards. Never a disk the system runs from.
pub fn list() -> Result<Vec<Drive>> {
    let mut drives = os::list()?;
    drives.retain(|d| d.size > 0); // empty card readers
    Ok(drives)
}

#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
pub mod windows {
    use super::*;
    use base64::Engine;

    fn powershell(script: &str) -> Command {
        let mut c = Command::new("powershell.exe");
        c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand"]);
        c.arg(encode(&format!(
            "$ErrorActionPreference='Stop'; $ProgressPreference='SilentlyContinue'; \
             [Console]::OutputEncoding=[Text.Encoding]::UTF8; {script}"
        )));
        c
    }

    fn encode(script: &str) -> String {
        let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    const LIST: &str = r#"
        $removable = @(Get-CimInstance Win32_DiskDrive | Where-Object MediaType -like 'Removable*' |
            ForEach-Object Index)
        $r = @(Get-Disk | Where-Object { ($_.BusType -in 'USB','SD','MMC' -or $_.Number -in $removable) -and
                -not $_.IsSystem -and -not $_.IsBoot } | ForEach-Object {
            $d = $_
            $volumes = @($d | Get-Partition -ErrorAction SilentlyContinue | ForEach-Object {
                $v = $_ | Get-Volume -ErrorAction SilentlyContinue
                $root = if ([int][char]$_.DriveLetter) { "$($_.DriveLetter):\" } else { '' }
                @{ root=$root; label="$($v.FileSystemLabel)"; fs="$($v.FileSystem)" } })
            $table = if ("$($d.PartitionStyle)" -eq 'RAW') { '' } else { "$($d.PartitionStyle)" }
            @{ id="$($d.Number)"; name="$($d.FriendlyName)".Trim(); size=[uint64]$d.Size
               sector=[uint64]$d.LogicalSectorSize; table=$table; volumes=$volumes } })
        ConvertTo-Json -InputObject $r -Depth 5 -Compress"#;

    pub fn list() -> Result<Vec<Drive>> {
        let out = run(&mut powershell(LIST)).context("Cannot list the drives")?;
        serde_json::from_str(out.trim().trim_start_matches('\u{feff}')).context("Cannot list the drives")
    }

    /// The part that needs administrator rights. `guard` must hold for the disk `$d`.
    pub fn format_script(id: u32, size: u64, label: &str, guard: &str) -> String {
        format!(
            r#"$n = {id}
            $d = Get-Disk -Number $n
            if ($d.Size -ne {size} -or $d.IsSystem -or $d.IsBoot -or -not ({guard})) {{ throw 'The disk has changed.' }}
            $letter = @($d | Get-Partition -ErrorAction SilentlyContinue |
                Where-Object {{ [int][char]$_.DriveLetter }} | ForEach-Object DriveLetter)[0]
            if ($d.PartitionStyle -ne 'RAW') {{ Clear-Disk -Number $n -RemoveData -RemoveOEM -Confirm:$false }}
            $d = Get-Disk -Number $n
            if ($d.PartitionStyle -eq 'RAW') {{ Initialize-Disk -Number $n -PartitionStyle MBR }}
            elseif ($d.PartitionStyle -ne 'MBR') {{ Set-Disk -Number $n -PartitionStyle MBR }}
            $size = [math]::Min((Get-Disk -Number $n).LargestFreeExtent, {MAX_PARTITION_MB}MB)
            $p = @{{ DiskNumber=$n; Size=$size; MbrType='FAT32' }}
            if ($letter) {{ $p.DriveLetter = $letter }} else {{ $p.AssignDriveLetter = $true }}
            New-Partition @p | Format-Volume -FileSystem FAT32 -NewFileSystemLabel '{label}' -Confirm:$false | Out-Null"#
        )
    }

    pub fn format(drive: &Drive, label: &str) -> Result<()> {
        let script = format_script(drive.id.parse()?, drive.size, label, "$d.BusType -in 'USB','SD','MMC'");
        // The elevated process cannot be read from, so it reports through its exit code and a file.
        let report = std::env::temp_dir().join(format!("romm-floppy-sync-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&report);
        let quoted = report.display().to_string().replace('\'', "''");
        let inner = encode(&format!(
            "$ErrorActionPreference='Stop'; $ProgressPreference='SilentlyContinue'\n\
             try {{ {script} }} catch {{ [IO.File]::WriteAllText('{quoted}', \"$_\"); exit 1 }}"
        ));
        let result = run(&mut powershell(&format!(
            "$p = Start-Process powershell.exe -Verb RunAs -WindowStyle Hidden -Wait -PassThru -ArgumentList \
             '-NoProfile','-NonInteractive','-ExecutionPolicy','Bypass','-EncodedCommand','{inner}'; exit $p.ExitCode"
        )));
        let text = std::fs::read_to_string(&report).unwrap_or_default();
        let _ = std::fs::remove_file(&report);
        match result {
            Ok(_) => Ok(()),
            Err(_) if !text.is_empty() => bail!("Formatting failed: {}", text.trim()),
            Err(_) => bail!("Formatting was not allowed, or failed. Nothing was erased if you chose No."),
        }
    }

    /// Lock, dismount and eject one volume, such as `F:\\`. Needs no administrator rights for
    /// removable drives.
    #[cfg(windows)]
    pub fn eject_volume(root: &str) -> Result<()> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::Ioctl::{
            FSCTL_DISMOUNT_VOLUME, FSCTL_LOCK_VOLUME, IOCTL_STORAGE_EJECT_MEDIA, IOCTL_STORAGE_MEDIA_REMOVAL,
        };
        use windows_sys::Win32::System::IO::DeviceIoControl;

        let path = format!(r"\\.\{}", root.trim_end_matches('\\'));
        let volume = std::fs::OpenOptions::new().read(true).write(true).open(path)
            .context("Windows did not allow it. Use the eject icon in the taskbar")?;
        let control = |code: u32, input: &[u8]| {
            let mut returned = 0;
            // SAFETY: the handle and the buffers outlive the call, which is not overlapped.
            unsafe {
                DeviceIoControl(volume.as_raw_handle(), code, input.as_ptr().cast(), input.len() as u32,
                    std::ptr::null_mut(), 0, &mut returned, std::ptr::null_mut()) != 0
            }
        };
        volume.sync_all().context("Not everything could be written to the drive")?;
        // Virus scanners and Explorer often look at new files for a moment.
        let locked = (0..25).any(|i| {
            if i > 0 {
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            control(FSCTL_LOCK_VOLUME, &[])
        });
        if !locked {
            bail!("{root} is in use by another program. Close it and try again.");
        }
        let allow = [0u8]; // PREVENT_MEDIA_REMOVAL: false
        let done = control(FSCTL_DISMOUNT_VOLUME, &[]) && {
            control(IOCTL_STORAGE_MEDIA_REMOVAL, &allow);
            control(IOCTL_STORAGE_EJECT_MEDIA, &[])
        };
        if !done {
            bail!("Windows could not eject {root}. Use the eject icon in the taskbar.");
        }
        Ok(())
    }

    #[cfg(windows)]
    pub fn eject(drive: &Drive) -> Result<()> {
        drive.volumes.iter().filter(|v| !v.root.is_empty()).try_for_each(|v| eject_volume(&v.root))
    }

    /// Run a script without asking for rights. For tests.
    pub fn run_script(script: &str) -> Result<String> {
        run(&mut powershell(script))
    }
}

#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub mod linux {
    use super::*;

    #[derive(Deserialize)]
    struct Lsblk {
        blockdevices: Vec<Device>,
    }

    #[derive(Deserialize)]
    struct Device {
        name: String,
        #[serde(rename = "type")]
        kind: String,
        size: Option<u64>,
        model: Option<String>,
        vendor: Option<String>,
        tran: Option<String>,
        #[serde(default)]
        rm: bool,
        #[serde(default)]
        ro: bool,
        fstype: Option<String>,
        fsver: Option<String>,
        label: Option<String>,
        pttype: Option<String>,
        #[serde(rename = "log-sec")]
        sector: Option<u64>,
        #[serde(default)]
        mountpoints: Vec<Option<String>>,
        #[serde(default)]
        children: Vec<Device>,
    }

    impl Device {
        fn mounts(&self) -> Vec<&str> {
            let own = self.mountpoints.iter().flatten().map(String::as_str);
            own.chain(self.children.iter().flat_map(Device::mounts)).collect()
        }

        fn volume(&self) -> Volume {
            let fs = match (self.fstype.as_deref(), self.fsver.as_deref()) {
                (Some("vfat"), Some("FAT32")) => "FAT32".into(),
                (Some("vfat"), Some(v)) => v.to_string(),
                (f, _) => f.unwrap_or("").to_string(),
            };
            let root = self.mountpoints.iter().flatten().next().cloned().unwrap_or_default();
            Volume { root, label: self.label.clone().unwrap_or_default(), fs }
        }
    }

    pub fn parse(json: &str) -> Result<Vec<Drive>> {
        let all: Lsblk = serde_json::from_str(json).context("Cannot list the drives")?;
        let system = |m: &&str| {
            ["/", "/home", "/usr", "/var", "[SWAP]"].contains(m) || m.starts_with("/boot") || m.starts_with("/snap")
        };
        Ok(all
            .blockdevices
            .into_iter()
            .filter(|d| d.kind == "disk" && !d.ro)
            .filter(|d| d.rm || d.tran.as_deref() == Some("usb") || d.name.starts_with("mmcblk"))
            .filter(|d| !d.name.contains("boot") && !d.mounts().iter().any(|m| system(&m)))
            .map(|d| {
                let volumes = if d.children.is_empty() && d.fstype.is_some() {
                    vec![d.volume()] // formatted without a partition table
                } else {
                    d.children.iter().map(Device::volume).collect()
                };
                let name = [d.vendor.as_deref(), d.model.as_deref()];
                let name = name.iter().flatten().map(|s| s.trim()).collect::<Vec<_>>().join(" ");
                Drive {
                    name: if name.is_empty() { "Memory card".into() } else { name },
                    size: d.size.unwrap_or(0),
                    sector: d.sector.unwrap_or(512),
                    table: match d.pttype.as_deref() {
                        Some("dos") => "MBR".into(),
                        Some(t) => t.to_uppercase(),
                        None => String::new(),
                    },
                    volumes,
                    id: d.name,
                }
            })
            .collect())
    }

    pub fn list() -> Result<Vec<Drive>> {
        parse(&run(Command::new("lsblk").args([
            "--json", "--bytes", "--output",
            "NAME,TYPE,SIZE,MODEL,VENDOR,TRAN,RM,RO,FSTYPE,FSVER,LABEL,PTTYPE,LOG-SEC,MOUNTPOINTS",
        ]))?)
    }

    /// Runs as root. Arguments: device, its size in bytes, label.
    pub const FORMAT: &str = r#"set -eu
dev=$1; size=$2; label=$3
[ -b "$dev" ] && [ "$(blockdev --getsize64 "$dev")" = "$size" ] || { echo "The disk has changed." >&2; exit 1; }
command -v mkfs.vfat >/dev/null || { echo "mkfs.vfat is missing. Install the package dosfstools." >&2; exit 1; }
lsblk -nrpo NAME,MOUNTPOINT "$dev" | while read -r part mount; do
    [ -z "$mount" ] || umount "$part"
done
wipefs -aq "$dev"
max=$((32000 * 2048)); total=$((size / 512 - 2048))
[ "$total" -lt "$max" ] || total=$max
echo "2048,$total,c" | sfdisk -q --label dos "$dev"
blockdev --rereadpt "$dev" 2>/dev/null || true
partprobe "$dev" 2>/dev/null || true
part=$dev; case "$dev" in *[0-9]) part=${dev}p1;; *) part=${dev}1;; esac
i=0; while [ ! -b "$part" ] && [ $i -lt 50 ]; do sleep 0.1; i=$((i+1)); done
mkfs.vfat -F 32 -n "$label" "$part" >/dev/null
sync
"#;

    pub fn format(drive: &Drive, label: &str) -> Result<()> {
        let dev = format!("/dev/{}", drive.id);
        run(Command::new("pkexec").args(["sh", "-c", FORMAT, "sh", &dev, &drive.size.to_string(), label]))
            .context("Formatting failed")?;
        // Desktops usually mount it by themselves. If not, ask for it, and ignore a refusal.
        std::thread::sleep(std::time::Duration::from_secs(2));
        let part = if dev.ends_with(|c: char| c.is_ascii_digit()) { format!("{dev}p1") } else { format!("{dev}1") };
        let _ = run(Command::new("udisksctl").args(["mount", "--no-user-interaction", "-b", &part]));
        Ok(())
    }

    pub fn eject(drive: &Drive) -> Result<()> {
        for v in drive.volumes.iter().filter(|v| !v.root.is_empty()) {
            let part = run(Command::new("findmnt").args(["-n", "-o", "SOURCE", "--mountpoint", &v.root]))?;
            run(Command::new("udisksctl").args(["unmount", "-b", part.trim()])).context("Could not eject the drive")?;
        }
        // Built-in card readers cannot be switched off, and do not need to be.
        let dev = format!("/dev/{}", drive.id);
        let _ = run(Command::new("udisksctl").args(["power-off", "--no-user-interaction", "-b", &dev]));
        Ok(())
    }
}

#[cfg(any(target_os = "macos", test))]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub mod macos {
    use super::*;
    use plist::{Dictionary, Value};

    fn text(d: &Dictionary, key: &str) -> String {
        d.get(key).and_then(Value::as_string).unwrap_or("").trim().to_string()
    }

    fn flag(d: &Dictionary, key: &str) -> bool {
        d.get(key).and_then(Value::as_boolean).unwrap_or(false)
    }

    fn diskutil(args: &[&str]) -> Result<Dictionary> {
        let out = run(Command::new("diskutil").args(args))?;
        let value: Value = plist::from_bytes(out.as_bytes()).context("Cannot read diskutil's answer")?;
        value.into_dictionary().context("Cannot read diskutil's answer")
    }

    /// Turn `diskutil info` of a disk and its partitions into a drive, if it is a removable one.
    pub fn parse(disk: &Dictionary, parts: &[Dictionary], images_too: bool) -> Option<Drive> {
        let image = text(disk, "BusProtocol") == "Disk Image" || text(disk, "VirtualOrPhysical") == "Virtual";
        let removable = flag(disk, "RemovableMediaOrExternalDevice") || flag(disk, "RemovableMedia");
        let system = flag(disk, "SystemImage") || parts.iter().any(|p| text(p, "MountPoint") == "/");
        if !removable || system || image && !images_too || !flag(disk, "WritableMedia") {
            return None;
        }
        let volumes = parts
            .iter()
            .filter(|p| text(p, "Content") != "EFI")
            .map(|p| {
                let root = text(p, "MountPoint");
                let shown = text(p, "FilesystemUserVisibleName");
                let fs = if shown.contains("FAT32") { "FAT32".to_string() }
                    else if !shown.is_empty() { shown } else { text(p, "FilesystemType") };
                Volume { root, label: text(p, "VolumeName"), fs }
            })
            .collect();
        let number = |key: &str| disk.get(key).and_then(Value::as_unsigned_integer);
        Some(Drive {
            id: text(disk, "DeviceIdentifier"),
            name: text(disk, "MediaName"),
            size: number("TotalSize").or(number("Size")).unwrap_or(0),
            sector: number("DeviceBlockSize").unwrap_or(512),
            table: match text(disk, "Content").as_str() {
                "FDisk_partition_scheme" => "MBR".into(),
                "GUID_partition_scheme" => "GPT".into(),
                _ => String::new(),
            },
            volumes,
        })
    }

    pub fn list_with(images_too: bool) -> Result<Vec<Drive>> {
        let all = diskutil(&["list", "-plist"]).context("Cannot list the drives")?;
        let mut out = vec![];
        for d in all.get("AllDisksAndPartitions").and_then(Value::as_array).into_iter().flatten() {
            let Some(d) = d.as_dictionary() else { continue };
            // A disk can go away while we look, so skip those that do not answer.
            let Ok(disk) = diskutil(&["info", "-plist", &text(d, "DeviceIdentifier")]) else { continue };
            let ids = d.get("Partitions").and_then(Value::as_array).into_iter().flatten()
                .filter_map(Value::as_dictionary).map(|p| text(p, "DeviceIdentifier"));
            let mut parts: Vec<Dictionary> =
                ids.filter_map(|id| diskutil(&["info", "-plist", &id]).ok()).collect();
            if parts.is_empty() && !text(&disk, "FilesystemType").is_empty() {
                parts.push(disk.clone()); // formatted without a partition table
            }
            out.extend(parse(&disk, &parts, images_too));
        }
        Ok(out)
    }

    pub fn list() -> Result<Vec<Drive>> {
        list_with(false)
    }

    pub fn format(drive: &Drive, label: &str) -> Result<()> {
        let (disk, max) = (format!("/dev/{}", drive.id), format!("{MAX_PARTITION_MB}M"));
        let mut args = vec!["partitionDisk", &disk, "MBR", "MS-DOS FAT32", label];
        if drive.size > (MAX_PARTITION_MB + 100) * 1_000_000 {
            args.extend([max.as_str(), "Free Space", "none", "R"]);
        } else {
            args.push("R");
        }
        run(Command::new("diskutil").args(args)).context("Formatting failed")?;
        Ok(())
    }

    pub fn eject(drive: &Drive) -> Result<()> {
        run(Command::new("diskutil").args(["eject", &drive.id])).context("Could not eject the drive")?;
        Ok(())
    }
}

#[cfg(target_os = "linux")]
use linux as os;
#[cfg(target_os = "macos")]
use macos as os;
#[cfg(windows)]
use windows as os;

#[cfg(test)]
mod tests {
    use super::*;

    fn drive(root: &str, size: u64) -> Drive {
        Drive {
            id: "2".into(), name: "Stick".into(), size, sector: 512, table: "MBR".into(),
            volumes: vec![Volume { root: root.into(), label: "X".into(), fs: "FAT32".into() }],
        }
    }

    #[test]
    fn lists_without_failing() {
        list().unwrap();
    }

    #[test]
    fn confirm_phrases() {
        assert_eq!(drive("F:\\", 1).confirm_phrase(), "ERASE F");
        assert_eq!(drive("", 1).confirm_phrase(), "ERASE DISK 2");
        assert_eq!(Drive { id: "sdb".into(), ..drive("/media/x", 1) }.confirm_phrase(), "ERASE sdb");
    }

    #[test]
    fn refuses_to_erase_saves() {
        let dir = tempfile::tempdir().unwrap();
        let d = drive(dir.path().to_str().unwrap(), 8 << 30);
        assert!(check_format(&d).unwrap().is_empty());
        std::fs::write(dir.path().join("kernel.img"), b"x").unwrap();
        assert_eq!(check_format(&d).unwrap().len(), 1);
        assert!(check_format(&drive(dir.path().to_str().unwrap(), 512 << 30)).is_err());
        std::fs::create_dir(dir.path().join("Game")).unwrap();
        std::fs::write(dir.path().join("Game/save.ADF"), b"x").unwrap();
        assert!(check_format(&d).is_err());
        assert!(format(&d, "X", "ERASE").is_err());
        assert!(format(&drive("Q:\\", 12345), "X", "ERASE Q").is_err(), "not a real drive");
    }

    #[test]
    fn checks_drives() {
        let mut d = drive("F:\\", 1);
        assert_eq!(check(Mode::Gotek, &d, &d.volumes[0]), (vec![], vec![]));
        d.sector = 2048;
        assert_eq!(check(Mode::Gotek, &d, &d.volumes[0]).0.len(), 1);
        let ntfs = Volume { fs: "NTFS".into(), ..d.volumes[0].clone() };
        assert_eq!(check(Mode::Pi1541, &d, &ntfs).0, ["The drive is NTFS, but Pi1541 needs FAT32."]);
    }

    #[test]
    fn reads_lsblk() {
        let json = r#"{"blockdevices":[
          {"name":"sda","type":"disk","size":500,"model":"SSD","vendor":"ATA","tran":"sata","rm":false,"ro":false,"fstype":null,"fsver":null,"label":null,"pttype":"gpt","log-sec":512,"mountpoints":[null],
           "children":[{"name":"sda1","type":"part","size":1,"model":null,"vendor":null,"tran":null,"rm":false,"ro":false,"fstype":"ext4","fsver":"1.0","label":null,"pttype":"gpt","log-sec":512,"mountpoints":["/"]}]},
          {"name":"sdb","type":"disk","size":8000,"model":"Cruzer ","vendor":"SanDisk ","tran":"usb","rm":true,"ro":false,"fstype":null,"fsver":null,"label":null,"pttype":"dos","log-sec":512,"mountpoints":[null],
           "children":[{"name":"sdb1","type":"part","size":1,"model":null,"vendor":null,"tran":null,"rm":true,"ro":false,"fstype":"vfat","fsver":"FAT32","label":"GOTEK","pttype":"dos","log-sec":512,"mountpoints":["/media/me/GOTEK"]}]},
          {"name":"mmcblk0","type":"disk","size":9000,"model":null,"vendor":null,"tran":null,"rm":false,"ro":false,"fstype":null,"fsver":null,"label":null,"pttype":"dos","log-sec":512,"mountpoints":[null],
           "children":[{"name":"mmcblk0p2","type":"part","size":1,"model":null,"vendor":null,"tran":null,"rm":false,"ro":false,"fstype":"ext4","fsver":"1.0","label":null,"pttype":"dos","log-sec":512,"mountpoints":["/"]}]}]}"#;
        let found = linux::parse(json).unwrap();
        assert_eq!(found.len(), 1, "only the USB stick, not disks the system runs from");
        assert_eq!((found[0].name.as_str(), found[0].table.as_str()), ("SanDisk Cruzer", "MBR"));
        assert_eq!(found[0].volumes[0], Volume { root: "/media/me/GOTEK".into(), label: "GOTEK".into(), fs: "FAT32".into() });
    }
}
