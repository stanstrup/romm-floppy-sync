<h1><img src="app/icons/128x128.png" width="48" align="top" alt=""> RomM Floppy Sync</h1>

Copies games from your [RomM](https://romm.app) library to the drive of a floppy emulator or flash
cartridge, and backs up your saved games on the way. For Windows, Linux and macOS.

- **Amiga:** a Gotek with [FlashFloppy](https://github.com/keirf/flashfloppy), on a USB stick
- **C64:** a [Pi1541](https://github.com/pi1541/Pi1541), on an SD card
- **Mega Drive / Genesis:** a [Mega EverDrive](https://krikzz.com), on an SD card

![The Amiga mode, with the versions of one game opened](docs/gotek.png)

![The Mega Drive / Genesis mode, with the whole library](docs/everdrive.png)

- **Pick the versions you want.** Tick them per game. Your picks are saved in RomM, so they are the
  same on every computer.
- **Sensible defaults.** For the Amiga, bad dumps, infected disks, duplicates and other languages
  start unticked, with the reason shown.
- **A collection or everything.** The EverDrive can get your whole Mega Drive / Genesis and 32X library.
- **Saves are safe.** Games on the drive are never overwritten, and changed ones are backed up
  before every sync.
- **Light and dark.** Follows your system, or choose one in **Settings**.
- **Restore a save.** Go back to an older version of one game from the backup.
- **Swap lists** for the Pi1541, to change disks with its buttons.
- **File names explained.** Click the **i** to see what `[cr QTX]`, `[a2]`, `+6D` or `(REV01)` means.
- **Your folder layout.** Flat, a folder per game, or by first letter.
- **Your own files stay.** Games that did not come from RomM are listed and left alone.

<details>
<summary>More screenshots</summary>

| | |
|---|---|
| ![The C64 mode](docs/pi1541.png) | ![The review before a sync](docs/review.png) |
| ![Dark theme](docs/gotek-dark.png) | ![Settings](docs/settings.png) |
| ![Moving games to another folder layout](docs/layout.png) | ![The abbreviations in a file name explained](docs/explain.png) |
| ![Restoring an older save of a game](docs/restore.png) | |

The games in the screenshots are invented.
</details>

## Install

Download the file for your system from the
[latest release](https://github.com/stanstrup/romm-floppy-sync/releases).

| System | File | First start |
|---|---|---|
| Windows | `…-setup.exe` | If SmartScreen appears, choose **More info** and then **Run anyway** |
| macOS | `….dmg` | If it is blocked, allow it in **System Settings > Privacy & Security** |
| Linux | `….deb`, `….rpm` or `….AppImage` | Make the AppImage executable first |

The warnings on Windows and macOS appear because the app is not signed.

## Set up

1. In RomM, open **Client API tokens** and make a token with the scopes `roms.read`,
   `collections.read` and `roms.user.write`. The last one is only used to save your picks.
2. Start the app, open **Settings**, and fill in the address of your server and the token.
3. Choose a backup folder for each device you use.

The token is kept in your system's password store.

## Sync

1. Choose **Amiga**, **C64** or **Mega Drive**, a collection and your drive. For the Mega Drive you can
   leave it at **Whole library**.
2. Open a game to change which versions to copy.
3. Choose **Review and sync**. You see everything that will happen before it starts.
4. Choose **Eject drive** when it is done, and unplug it.

Each sync backs up the drive, deletes what you ticked for deletion, and then copies what is missing.
If it is interrupted, sync again: it continues where it stopped.

If you unplug the drive or put in another one, the app asks you to choose again. It never switches to
another drive by itself.

### Picks

Your picks are saved as a private note on the game in RomM, titled `gotek`, `pi1541` or
`everdrive`, with one file name per line. You can also write the note by hand, and use `*` and `?`:

```
*.d64
```

**Back to default** removes the note.

### Folder layout

Choose in **Settings** how games are arranged on each drive:

| Layout | One file | Several files |
|---|---|---|
| Flat, no game folders | `Tapper.d64` | `Robocop side A.d64` |
| A folder for every game | `Tapper/Tapper.d64` | `Robocop/Robocop side A.d64` |
| A folder for games with several files | `Tapper.d64` | `Robocop/Robocop side A.d64` |

**Group by first letter** works with all three, as in `T/Tapper.d64`. Games that start with anything
but A to Z go in `#`, or in `0-9` on an EverDrive.

- Without a folder, a file with a name like `Disk1.d64` also gets the name of the game.
- An unpacked `.zip` is always a folder.

If you change the layout, games that are already on the drive stay where they are and are not copied
again. To move them, tick them in the review. They are moved in the backup too.

### Deleting

Versions you untick and games you remove from the collection stay on the drive until you tick them
under **No longer needed** in the review. They are only deleted if the backup has an identical copy, or
for an EverDrive, if RomM has.

The review also lists games that are **not the same as in RomM**: damaged ones, and ones that RomM has
replaced. They stay as they are. To get RomM's version, delete them from the drive yourself and sync again.

The app keeps a list of the files it knows in `.romm-floppy-sync.json` on the drive. Without that
file, games that have left the collection and unpacked `.zip` games count as your own.

### Backups

In the backup folder, `current` mirrors the drive, and `older` has the previous version of every file
that changed, by date and time. Nothing in it is ever deleted. Use a separate backup folder for each
device, and for each stick or card if you have several.

To go back to an older save, open the game and choose **Restore a save**. What is on the drive goes to
the backup first, so you can change back.

To restore everything to an empty drive, use **Drive tools > Copy files** and choose the folder `current`.

## The modes

| | Gotek (Amiga) | Pi1541 (C64) | EverDrive (Mega Drive / Genesis) |
|---|---|---|---|
| Games go in | The root of the drive | `1541/games` | The root, or the folder that has your letter folders |
| Default layout | A folder for every game | A folder for games with several files | A folder for every game, by first letter |
| Ticked by default | The best versions | All | All |
| Copied | `.adf`, `.hfe`, `.img` and other images FlashFloppy reads | `.d64`, `.g64`, `.nib`, `.nbz`, `.t64`, `.d81`, `.prg` | `.gen`, `.md`, `.bin`, `.smd`, `.rom`, `.32x`, `.sms`, `.sg`, `.gg` |
| Unpacked | `.adz`, `.zip` | | |
| Not supported | `.dms`, `.ipf`, `.7z`, `.rar`, `.lha`, … | `.crt`, `.tap`, `.d71`, archives | Archives |
| Also added if missing | `FF.CFG`, [Amiga Test Kit](https://github.com/keirf/amiga-stuff) (optional) | | |

**Swap lists:** for games with several `.d64`, `.g64`, `.nib` or `.nbz` disks, the app makes a `.lst` file
next to them, such as `Robocop.lst`. Choose it on the Pi1541 to put in all disks at once, and change
disks with the buttons. The list only has files whose names show that they belong together. Lists you
made or changed yourself are left alone. You can turn this off in **Settings**.

**Pi1541:** the card needs the Pi1541 files first. **Drive tools > Copy files** can copy them from a
working card or a backup. For `.d81` disks, the card also needs a 1581 ROM.

**EverDrive:** saves are in the cartridge's own `MEGA` folder, which is backed up but never changed. Games
that RomM has are not backed up, because the cartridge never writes to them. To get a save back, copy
it from the backup yourself. If you turn off **Group by first letter**, note that the EverDrive only
sorts folders of up to 800 files.

<details>
<summary>How Amiga versions are chosen by default</summary>

Amiga files usually have [TOSEC](https://www.tosecdev.org) names, which describe each copy of a disk.
A disk starts unticked if it is:

- a **bad dump** or has a **virus**, and a clean copy of the same disk exists
- an **alternate** or **identical** copy of a version that is already ticked
- a crack that another group only **re-branded**
- only in languages **other than English or Danish**

Different cracks, trainers and fixed versions are all ticked. If the only copy of a disk is flawed,
it is ticked too, so look for `[b]` and `[v …]` in the name.
</details>

## Format a drive

**Drive tools > Format** makes a USB stick or SD card FAT32, which all three devices can read.
**This erases the whole drive.** To protect you, the app:

- only lists removable drives, never one your system runs from
- refuses if it finds games or saves on the drive
- refuses drives over 256 GB, unless they are empty and every partition can be read
- asks you to type the name of the drive

The new partition is at most 32 GB. On Linux, formatting needs `pkexec`, `sfdisk` and `mkfs.vfat`.
Ejecting needs `udisksctl`.

## Problems

| Message or problem | What to do |
|---|---|
| The token was rejected, or lacks a scope | Make a new token with all three scopes. |
| The drive is not in the list | Choose **Refresh**. On Linux, open it in your file manager first. |
| The stick uses 2048-byte sectors | FlashFloppy cannot read it. Use another stick. |
| Cannot read a folder, the drive may be damaged | Copy off what you need, then let your system check it for errors. If it happens again, replace it. |
| The backup folder is not available | Connect the network drive, or choose another folder. |
| `checksum mismatch` | The download was damaged and not kept. Sync again. |
| The drive has changed, or your picks have changed | Something is not as it was in the review, so nothing was done. Review again. |
| The Gotek shows no games | Check that it runs FlashFloppy and the stick is FAT32. |

If you [report a problem](https://github.com/stanstrup/romm-floppy-sync/issues), add the log of the last
job from **Drive tools > Open log**. It has the names of your games.

## New versions

When it starts, the app asks GitHub if there is a newer version. Nothing about you or your games is
sent. You can turn this off in **Settings**.

## Build it yourself

You need [Rust](https://rustup.rs), [Node.js](https://nodejs.org) and
[Tauri's requirements](https://v2.tauri.app/start/prerequisites/).

```
npm install
npx tauri dev      # run
npx tauri build    # make an installer
```

| Folder | Contents |
|---|---|
| `core` | Sync, backup, RomM and drive handling, without the window |
| `app` | The Tauri app around it |
| `ui` | The interface, in plain HTML, CSS and JavaScript |
| `tests/ui` | Drives the real app against a fake RomM server, and makes the screenshots |

```
cargo test                                                  # core and app
node --test tests/ui/tags.test.mjs tests/ui/drives.test.mjs # parts of the interface
cargo build -p romm-floppy-sync && node tests/ui/run.mjs    # the whole app, Windows only
```

The last one puts its screenshots in `target`. With `UI_TEST_SHOTS=docs` it replaces those above.

**To add a device,** start with `Mode` in `core/src/mode.rs`; the compiler shows most of the rest. It does
not show these: `Mode::ALL`, `platforms` and `saves_in_games` in the same file, the default layout in
`app/src/settings.rs`, the checks for one device in `plan.rs`, `picks.rs`, `sync.rs` and `drive.rs`, the
button in `ui/index.html`, its colour in `ui/style.css`, the example in the settings in `ui/main.js`, and
the abbreviations in `ui/tags.js`.

**To release,** set the version in `Cargo.toml` and push a tag with the same version, such as `v0.6.0`.

## Licence

[MIT](LICENSE). Not affiliated with RomM, FlashFloppy, Pi1541 or Krikzz. The app contains no games.
