import test from "node:test";
import assert from "node:assert/strict";
import { selectDrive, volumesOf } from "../../ui/drives.js";

const drive = (root, label, { serial = label, problems = [] } = {}) =>
  ({ drive: { name: "Reader", size: 8e9 }, volumes: [{ volume: { root, label, fs: "FAT32", serial }, problems }] });
const [card, stick] = [drive("K:\\", "EVERDRIVE"), drive("F:\\", "GOTEK")];
const key = (d) => volumesOf([d])[0].key;
const none = { root: "", key: "" };
const selected = (d) => ({ root: d.volumes[0].volume.root, key: key(d) });

test("the only drive is selected at first", () => {
  assert.deepEqual(selectDrive([stick], {}), selected(stick));
  assert.deepEqual(selectDrive([card, stick], {}), none);
  assert.deepEqual(selectDrive([drive("F:\\", "X", { problems: ["Not FAT32"] })], {}), none);
  assert.deepEqual(selectDrive([], {}), none);
  assert.deepEqual(selectDrive([stick], { foreign: (v) => v.view.volume.label === "GOTEK" }), none, "it is for another device");
});

test("a selected drive stays selected", () => {
  assert.deepEqual(selectDrive([card, stick], { ...selected(card), used: key(card) }), selected(card));
  assert.deepEqual(selectDrive([stick], { root: "D:\\games", folder: "D:\\games" }), { root: "D:\\games", key: "" });
});

test("another drive never replaces one that was disconnected or ejected", () => {
  assert.deepEqual(selectDrive([stick], { ...selected(card), used: key(card) }), none);
  assert.deepEqual(selectDrive([stick], { used: key(card) }), none);
  assert.deepEqual(selectDrive([card], { used: key(card), ejected: key(card) }), none);
});

test("another card with the same drive letter is not the same drive", () => {
  const other = drive("K:\\", "GOTEK");
  assert.deepEqual(selectDrive([other], { ...selected(card), used: key(card) }), none);
  const twin = drive("K:\\", "EVERDRIVE", { serial: "another" });
  assert.deepEqual(selectDrive([twin], { ...selected(card), used: key(card) }), none);
});

test("the same drive is selected again when it returns, also under another letter", () => {
  const back = drive("M:\\", "EVERDRIVE");
  assert.deepEqual(selectDrive([stick, back], { used: key(card) }), selected(back));
});
