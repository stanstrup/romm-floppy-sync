import test from "node:test";
import assert from "node:assert/strict";
import { explain } from "../../ui/tags.js";

const amiga = (name) => Object.fromEntries(explain("gotek", name));
const c64 = (name) => Object.fromEntries(explain("pi1541", name));

test("TOSEC flags", () => {
  assert.deepEqual(amiga("Game (1991)(PD)(DE)(M3)(Disk 1 of 2)[cr QTX - XYZ][t +4 LNR][a2].adf"), {
    "(DE)": "Released in Germany",
    "(M3)": "3 languages to choose from",
    "[cr QTX - XYZ]": "Cracked by Quartex (QTX) and XYZ: the copy protection is removed",
    "[t +4 LNR]": "Trained by LNR: 4 cheats you can turn on",
    "[a2]": "Alternate: another copy of the same version, with small differences",
  });
  assert.match(amiga("G (1990)(X)[f AGA NOMAD].adf")["[f AGA NOMAD]"], /^Fixed to work on AGA Amigas .* by NOMAD$/);
  assert.equal(amiga("G (1990)(X)[tr en-partial].adf")["[tr en-partial]"], "Translated to English, but not all of it");
  assert.equal(amiga("G (1990)(X)[tr es TOAD].adf")["[tr es TOAD]"], "Translated to Spanish by TOAD");
  assert.equal(amiga("G (1990)(X)(en-de).adf")["(en-de)"], "In English and German");
  assert.equal(amiga("G (1990)(X)[HD, CD32 rip, odd].adf")["[HD, CD32 rip, odd]"], "For a hard disk. Copied from the CD32 CD version");
  assert.equal(amiga("G (1990)(X)[512k].adf")["[512k]"], "For 512 K of memory");
  assert.equal(amiga("G (1990)(X)(US).adf")["(US)"], "Released in the United States");
  assert.equal(amiga("G (1990)(X)[m HD MST].adf")["[m HD MST]"], "Modified to work from a hard disk by MST");
  assert.match(amiga("G (1990)(X)[v Saddam 1].adf")["[v Saddam 1]"], /virus: Saddam 1/);
});

test("C64 letters", () => {
  assert.deepEqual(c64("Zeta_Wing_v1.2.2_+6D_[ExCeSs].d64"), {
    "+6D": "6 cheats you can turn on, instructions", "[ExCeSs]": "Probably the group that cracked it: ExCeSs",
  });
  assert.deepEqual(c64("NeutronV1.2+6HD.d64"), { "+6HD": "6 cheats you can turn on, saves high scores, instructions" });
  assert.deepEqual(c64("stix+5dgh.D64"), { "+5dgh": "5 cheats you can turn on, instructions, added picture, saves high scores" });
  assert.deepEqual(Object.keys(c64("Batman +4 (Ocean)[dsc-hrs-inc-tal][b].d64")), ["+4", "[b]"]);
  assert.deepEqual(c64("Zynaps +.d64"), { "+": "Has a cheat, often endless lives" });
});

test("Mega Drive codes", () => {
  const md = (name) => Object.fromEntries(explain("everdrive", name));
  assert.deepEqual(md("Doom (32X) (JU) (REV01) [!].32x"), {
    "(32X)": "Needs the 32X, an add-on for the Mega Drive", "(JU)": "Released in Japan and the United States",
    "(REV01)": "Revision 1: a later release with corrections", "[!]": "Checked: known to be a good copy",
  });
  assert.equal(md("G (J) [T-Eng_DeJap+Demiforce].gen")["[T-Eng_DeJap+Demiforce]"], "Translated to English by DeJap and Demiforce. There is a newer translation");
  assert.equal(md("G (J) [T+Por1.1_TRAP].gen")["[T+Por1.1_TRAP]"], "Translated to Portuguese by TRAP");
  assert.match(md("G (W) [f1+2C].gen")["[f1+2C]"], /^Fixed/);
  assert.deepEqual(md("G (Vol 1) (Sep 01) [odd] (1).gen"), {});
});

test("nothing to explain", () => {
  for (const name of ["Disk1+2.d64", "Side1+2.d64", "Disk 1+2.d64", "Disk2+Cheats.d64", "IK+.d64", "Tapper.d64", "Batman + Robin.d64", "Lotus (1990)(Gremlin)(Disk 1 of 2).adf"])
    assert.deepEqual([c64(name), amiga(name)], [{}, {}], name);
});
