import test from "node:test";
import assert from "node:assert/strict";
import { selectDrive } from "../../ui/drives.js";

const drive = (root, problems = []) => ({ volumes: [{ volume: { root }, problems }] });
const [card, stick] = [drive("K:\\"), drive("F:\\")];

test("the only drive is selected at first", () => {
  assert.equal(selectDrive([stick], "", null, false), "F:\\");
  assert.equal(selectDrive([card, stick], "", null, false), "");
  assert.equal(selectDrive([drive("F:\\", ["Not FAT32"])], "", null, false), "");
  assert.equal(selectDrive([], "", null, false), "");
});

test("a selected drive stays selected", () => {
  assert.equal(selectDrive([card, stick], "K:\\", null, true), "K:\\");
  assert.equal(selectDrive([stick], "D:\\games", "D:\\games", true), "D:\\games");
});

test("another drive never replaces one that was disconnected or ejected", () => {
  assert.equal(selectDrive([stick], "K:\\", null, true), "");
  assert.equal(selectDrive([stick], "", null, true), "");
});
