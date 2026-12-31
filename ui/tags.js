// Explains the abbreviations in file names.
// Amiga: the TOSEC naming convention, https://www.tosecdev.org/tosec-naming-convention
// C64: the letters that crackers add, as in "+6DH", https://www.lemon64.com/forum/viewtopic.php?t=70594
// Only what the name really says is explained. Unknown abbreviations are left out.

const GROUPS = {
  CSL: "Crystal", DLT: "Delight", FLT: "Fairlight", HLM: "Hoodlum", OCL: "Oracle", PDX: "Paradox", PDY: "Prodigy",
  PNA: "Paranoimia", QTX: "Quartex", RZR: "Razor 1911", SR: "Skid Row", TRSI: "Tristar & Red Sector", VF: "Vision Factory",
};
const group = (text) => text.split(/ ([-+&]) /).map((g, i) => (i % 2 ? "and" : GROUPS[g] ? `${GROUPS[g]} (${g})` : g)).join(" ");
const by = (text) => (text ? ` by ${group(text)}` : "");

const language = new Intl.DisplayNames("en", { type: "language", fallback: "none" });
const country = new Intl.DisplayNames("en", { type: "region", fallback: "none" });
const list = (codes, names) => {
  const all = codes.split("-").map((c) => names.of(c));
  return all.every(Boolean) ? all.join(" and ") : "";
};

const AGA = "AGA Amigas (A1200, A4000, CD32)";
const CHIPS = { OCS: "OCS (A500, A1000, A2000)", ECS: "ECS (A500+, A600, A3000)", AGA: "AGA (A1200, A4000, CD32)" };

/** Codes in round brackets. */
const ROUND = {
  AGA: `Needs one of the ${AGA}`,
  PAL: "For PAL, the European TV system", NTSC: "For NTSC, the American TV system",
  CDTV: "For the Commodore CDTV", CD32: "For the Amiga CD32",
  PD: "Public domain, free to copy", FW: "Freeware", SW: "Shareware", "SW-R": "Shareware, registered version", LW: "Licenceware, a low-cost licensed program",
  CW: "Cardware, the author asks for a postcard", "CW-R": "Cardware, registered version", GW: "Giftware, the author asks for a gift", "GW-R": "Giftware, registered version",
  alpha: "Early, unfinished version", beta: "Test version, not finished", preview: "Preview, not the full game",
  "pre-release": "Version from before the release", proto: "Prototype",
  demo: "Demo, not the full game", "demo-playable": "Playable demo, not the full game",
  "demo-rolling": "Demo that plays by itself", "demo-kiosk": "Demo for shops", "demo-slideshow": "Demo that only shows pictures",
};

function round(tag) {
  if (Object.hasOwn(ROUND, tag)) return ROUND[tag];
  let m;
  if ((m = /^M(\d+)$/.exec(tag))) return `${m[1]} languages to choose from`;
  if (/^(OCS|ECS|AGA)(-(OCS|ECS|AGA))+$/.test(tag)) return `Works with the graphics chips ${tag.split("-").map((c) => CHIPS[c]).join(" and ")}`;
  if (tag === "EU") return "Released in Europe";
  if (tag === "US" || tag === "GB") return `Released in the ${country.of(tag)}`;
  if (/^[A-Z]{2}(-[A-Z]{2})*$/.test(tag)) return list(tag, country) && `Released in ${list(tag, country)}`;
  if (/^[a-z]{2}(-[a-z]{2})*$/.test(tag)) return list(tag, language) && `In ${list(tag, language)}`;
}

/** Dump flags in square brackets: the code, and what follows it. */
const FLAGS = {
  cr: (x) => `Cracked${by(x)}: the copy protection is removed`,
  t: (x) => {
    const [, n, who] = /^(?:\+(\d+))? ?(.*)$/.exec(x);
    return `Trained${by(who)}: ${n ? `${n} ${n === "1" ? "cheat" : "cheats"} you can turn on` : "with cheats you can turn on"}`;
  },
  h: (x) => `Hacked${by(x)}: changed, for example with another intro or text`,
  f: (x) => {
    const [, what, who] = /^(?:(AGA|NTSC|PAL)(?= |$))? ?(.*)$/.exec(x);
    if (what) return `Fixed to work on ${what === "AGA" ? AGA : `${what} machines`}${by(who)}`;
    return GROUPS[who] ? `Fixed${by(who)}` : `Fixed to work better${who && `: ${who}`}`;
  },
  m: (x) => /^HD( |$)/.test(x) ? `Modified to work from a hard disk${by(x.slice(3))}` : `Modified${x && `: ${x}`}. The disk was changed after it was made`,
  p: (x) => `Pirate version${by(x)}`,
  tr: (x) => {
    const [, codes, who] = /^([a-z]{2}(?:-(?:partial|[a-z]{2}))*)? ?(.*)$/.exec(x);
    const to = codes && list(codes.replaceAll("-partial", ""), language);
    return `Translated${to ? ` to ${to}` : ""}${by(who)}${codes?.includes("-partial") ? ", but not all of it" : ""}`;
  },
  o: () => "Overdump: the file has more data than the disk. It usually works",
  u: () => "Underdump: data is missing. It may not work",
  v: (x) => `Has a virus${x && `: ${x}`}. Choose another version if you can`,
  b: (x) => `Bad dump${x && ` (${x})`}: the copy has errors and may not work`,
  a: (x) => `Alternate: another copy of the same version, with small differences${x && ` (${x})`}`,
  "!": () => "Checked: known to be a good copy",
};

/** Other notes in square brackets, which can hold several with commas. */
const NOTES = [
  [/^HD$/, () => "For a hard disk"],
  [/^FD-HD$/, () => "For floppy and hard disk"],
  [/^FD installed$/, () => "Already installed on floppy disks"],
  [/^(CD32|CDTV) rip$/, (m) => `Copied from the ${m[1]} CD version`],
  [/^KS ?(\d\.\d)$/, (m) => `For Kickstart ${m[1]}, the system ROM in the Amiga`],
  [/^WB$/, () => "For Workbench, the Amiga desktop"],
  [/^(\d+) ?(k|mb)( chip| fast)?$/i, (m) => `For ${m[1]} ${m[2].toUpperCase()} of ${(m[3] ?? "").trim().toLowerCase()} memory`.replace("  ", " ")],
  [/^(680\d0)$/, (m) => `For the faster ${m[1]} processor`],
  [/^req\. (.+)$/, (m) => `Needs ${m[1]}`],
  [/^aka (.+)$/, (m) => `Also known as ${m[1]}`],
  [/^cp (manual code|code ?wheel)$/, (m) => `Copy protection: asks for a code from the ${m[1] === "manual code" ? "manual" : "code wheel"}`],
  [/^codes on disk$/, () => "The copy protection codes are on the disk"],
  [/^bootable$/, () => "Starts by itself when the Amiga is turned on"],
  [/^data ?disk$/, () => "Extra data. Needs the main game"],
  [/^docs$/, () => "Instructions"],
  [/^budget$/, () => "Cheaper re-release"],
  [/^promo$/, () => "Promotional version"],
  [/^unreleased$/, () => "Never sold"],
  [/^extended adf$/, () => "A disk image with copy protection data. Not all emulators read it"],
  [/^(.+) archive$/, (m) => `Packed with ${m[1]}. Has to be unpacked first`],
  [/^([a-z]{2}) language$/, (m) => language.of(m[1]) && `In ${language.of(m[1])}`],
];
const note = (text) => {
  for (const [pattern, say] of NOTES) {
    const m = pattern.exec(text);
    if (m) return say(m);
  }
};

const LETTERS = {
  D: "instructions", H: "saves high scores", F: "fixed for PAL or NTSC", I: "works with IDE64 hard disks", R: "uses extra memory (REU)",
  M: "a map or in-game cheat keys", G: "added picture", T: "translated", S: "a solution", P: "passwords",
};

/** What a C64 name says after a plus, such as "+6DH". */
function plus(stem) {
  // "Disk1+2" is two disks, and "IK+" is a title.
  const m = /(?:[ _]|[a-z](?=\+\d+[a-z])|(?<!(?:disk|side|part)s?[ _]?)\d)\+(\d*)([A-Z]*)(?=$|[ _[(])/di.exec(stem);
  if (!m || (!m[1] && !m[2] && !/^[ _]*([[(]|$)/.test(stem.slice(m.index + m[0].length)))) return [];
  const [, n, letters] = m;
  if (![letters.toUpperCase(), letters.toLowerCase()].includes(letters) || (!n && letters)) return [];
  const extras = [...letters.toUpperCase().replace(/HIGH|HI|HS/, "H")].map((l) => LETTERS[l]).filter(Boolean);
  const cheats = n === "0" ? "No cheats" : !n ? "Has a cheat, often endless lives" : `${n} ${n === "1" ? "cheat" : "cheats"} you can turn on`;
  return [[`+${n}${letters}`, [cheats, ...extras].join(", ")]];
}

// Mega Drive: the GoodTools codes, https://datacrystal.tcrf.net/wiki/GoodTools

const PLACES = { U: "the United States", J: "Japan", E: "Europe", W: "the whole world", F: "France", G: "Germany", K: "Korea", Ch: "China", S: "Spain", I: "Italy", A: "Australia" };
const GOOD_ROUND = {
  F: "Released in France, or a version for the whole world",
  B: "Released in Brazil, or another country outside the United States",
  "32X": "Needs the 32X, an add-on for the Mega Drive", Unl: "Unlicensed: made without Sega's permission", PD: "Public domain, free to copy",
  "J-Cart": "The cartridge had two extra controller ports",
  Prototype: "Prototype, not finished", Alpha: "Early, unfinished version", Sample: "Sample, not the full game",
};
const GOOD_LANGUAGES = {
  Eng: "English", Rus: "Russian", Spa: "Spanish", Por: "Portuguese", Bra: "Brazilian Portuguese", Fre: "French", Ita: "Italian", Ger: "German", Chi: "Chinese",
  Dut: "Dutch", Swe: "Swedish", Nor: "Norwegian", Dan: "Danish", Fin: "Finnish", Pol: "Polish", Gre: "Greek", Kor: "Korean", Jap: "Japanese",
};
const GOOD_FLAGS = {
  "!": "Checked: known to be a good copy", c: "The checksum inside the game is wrong. That is how it was sold",
  a: "Alternate: another copy of the same version, with small differences", b: "Bad dump: the copy has errors and may not work",
  f: "Fixed: changed to work better, for example on consoles from another region", h: "Hacked: changed, for example with another intro or text",
  o: "Overdump: the file has more data than the cartridge. It usually works", p: "Pirate version", t: "Trained: with cheats",
};

function good(tag, square) {
  let m;
  if (square) {
    if ((m = /^T([+-])([A-Z][a-z]{2})[^_]*(?:_(.+))?$/.exec(tag)) && GOOD_LANGUAGES[m[2]])
      return `Translated to ${GOOD_LANGUAGES[m[2]]}${m[3] ? ` by ${m[3].replaceAll("+", " and ")}` : ""}${m[1] === "-" ? ". There is a newer translation" : ""}`;
    m = /^(?:[!c]$|[abfhopt](?=[\dI]))/.exec(tag);
    return m && GOOD_FLAGS[m[0]];
  }
  if (Object.hasOwn(GOOD_ROUND, tag)) return GOOD_ROUND[tag];
  if (Object.hasOwn(PLACES, tag)) return `Released in ${PLACES[tag]}`;
  if (/^[JUE]{2,3}$/.test(tag)) return `Released in ${[...tag].map((c) => PLACES[c]).join(" and ")}`;
  if ((m = /^M(\d+)$/.exec(tag))) return `${m[1]} languages to choose from`;
  if ((m = /^REV0*(\d+)$/.exec(tag))) return m[1] === "0" ? "The first release" : `Revision ${m[1]}: a later release with corrections`;
  if (/^Beta( \d+)?$/.test(tag)) return "Test version, not finished";
}

/** List [abbreviation, meaning] for a file name. Empty if nothing can be told from it. */
export function explain(mode, name) {
  const stem = name.replace(/\.[^.]*$/, "");
  if (mode === "everdrive")
    return [...stem.matchAll(/\(([^()]*)\)|\[([^[\]]*)\]/g)].map(([tag, r, s]) => [tag, good(r ?? s, r === undefined)]).filter(([, text]) => text);
  const out = mode === "pi1541" ? plus(stem) : [];
  const trained = out.length > 0;
  let publisher = false; // the bracket after the year is the publisher, whatever it looks like
  for (const [tag, r, s] of stem.matchAll(/\(([^()]*)\)|\[([^[\]]*)\]/g)) {
    let text;
    if (r !== undefined) {
      text = publisher ? "" : round(r);
      publisher = /^(19|20)[\dx]{2}(-|$)/.test(r);
    } else {
      const m = /^(cr|tr|[thfmpouvba]|!)(\d*)(?: (.*))?$/.exec(s);
      if (m) text = FLAGS[m[1]](m[3] ?? "");
      else text = note(s) || s.split(", ").map(note).filter(Boolean).join(". ");
      if (!text && trained && !/-.*-/.test(s)) text = `Probably the group that cracked it: ${s}`;
    }
    if (text) out.push([tag, text]);
  }
  return out;
}
