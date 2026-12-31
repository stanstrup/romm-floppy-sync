/**
 * Where the selected drive can be opened, now that these drives are connected, or "" for none.
 * `used`: a drive was selected before. If that one is gone, another must never take its place by itself.
 */
export function selectDrive(drives, root, folder, used) {
  const volumes = drives.flatMap((d) => d.volumes);
  if (root && (root === folder || volumes.some((v) => v.volume.root === root))) return root;
  // Select the only drive that is ready. With several, the user must choose.
  const ready = volumes.filter((v) => v.volume.root && !v.problems.length);
  return !used && ready.length === 1 ? ready[0].volume.root : "";
}
