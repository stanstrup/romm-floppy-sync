/** What a drive looks like, apart from where it is. Another card in the same reader differs. */
export const keyOf = (drive, volume) => [drive.name, drive.size, volume.label, volume.fs, volume.serial].join("|");

/** All volumes that can be opened, each with its key. */
export const volumesOf = (drives) => drives.flatMap((d) => d.volumes.filter((v) => v.volume.root)
  .map((view) => ({ drive: d, view, root: view.volume.root, key: keyOf(d.drive, view.volume) })));

/**
 * Which drive is selected, now that these are connected. The root is "" for none.
 * - `root`, `key`: what was selected
 * - `folder`: a folder that is used as a drive
 * - `used`: the key of the drive that was last used in this mode. Another never takes its place by itself.
 * - `ejected`: the key of a drive that is about to be unplugged
 * - `foreign`: says whether a volume looks like that of another device
 */
export function selectDrive(drives, { root = "", key = "", folder = null, used = "", ejected = "", foreign = () => false }) {
  if (root && root === folder) return { root, key: "" };
  const volumes = volumesOf(drives);
  if (root && volumes.some((v) => v.root === root && v.key === key)) return { root, key };
  const ready = volumes.filter((v) => !v.view.problems.length && v.key !== ejected);
  const found = used ? ready.filter((v) => v.key === used) : ready.length === 1 && !foreign(ready[0]) ? ready : [];
  // With several, the user must choose.
  return found.length === 1 ? { root: found[0].root, key: found[0].key } : { root: "", key: "" };
}
