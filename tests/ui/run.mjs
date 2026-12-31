// Drives the real app on Windows against a fake RomM server, and makes the README screenshots.
// They go to target, or to docs with UI_TEST_SHOTS=docs.
//   cargo build -p romm-floppy-sync && node tests/ui/run.mjs
import { spawn, execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import assert from "node:assert/strict";
import { startMock } from "./mock-romm.mjs";

const repo = path.resolve(import.meta.dirname, "../..");
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "rfs-ui-"));
const dirs = Object.fromEntries(["config", "gotek", "pi1541", "everdrive", "web"].map((d) => [d, path.join(tmp, d)]));
Object.values(dirs).forEach((d) => fs.mkdirSync(d));
const mock = await startMock();
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// Short drive letters, so that the screenshots look like real drives.
const unused = "FGHIKLMNOPQRSTUVWXYZ".split("").filter((l) => !fs.existsSync(`${l}:\\`));
const letters = [];
function letterFor(dir) {
  while (unused.length) {
    const l = unused.shift();
    try {
      execFileSync("subst", [`${l}:`, dir], { stdio: "ignore" });
      letters.push(l);
      return l;
    } catch {} // an empty CD drive, for example
  }
  throw new Error("no free drive letter");
}
const [stick, card, cart] = [letterFor(dirs.gotek), letterFor(dirs.pi1541), letterFor(dirs.everdrive)];
fs.mkdirSync(path.join(tmp, "nas/Amiga backup"), { recursive: true });
fs.mkdirSync(path.join(tmp, "nas/C64 backup"));
fs.mkdirSync(path.join(tmp, "nas/Mega Drive backup"));
const nas = letterFor(path.join(tmp, "nas"));

// A card with boot files, an own file, and a disk under another name.
fs.mkdirSync(path.join(dirs.pi1541, "1541/games"), { recursive: true });
fs.writeFileSync(path.join(dirs.pi1541, "kernel.img"), "x");
fs.writeFileSync(path.join(dirs.pi1541, "1541/games/My own disk.d64"), "mine");
const file = (name) => mock.all.flatMap((r) => r.files).find((f) => f.file_name === name);
fs.writeFileSync(path.join(dirs.pi1541, "1541/games/disco.d64"), mock.content(file("Disco Submarine.d64")));

fs.writeFileSync(path.join(dirs.config, "settings.json"), JSON.stringify({
  server: mock.url, last_mode: "gotek", testkit: false,
  gotek: { collection: 1, backup: `${nas}:\\Amiga backup`, folder: `${stick}:\\` },
  pi1541: { collection: 2, backup: `${nas}:\\C64 backup`, folder: `${card}:\\` },
  everdrive: { backup: `${nas}:\\Mega Drive backup`, folder: `${cart}:\\` },
}));

// An EverDrive with a save and one game.
const everdrive = (rel, data) => {
  const to = path.join(dirs.everdrive, rel);
  fs.mkdirSync(path.dirname(to), { recursive: true });
  fs.writeFileSync(to, data);
};
everdrive("MEGA/gamedata/Comet Pilot.srm", "SAVE");
everdrive("I/Iron Orchard/Iron Orchard (UE) [!].gen", mock.content(file("Iron Orchard (UE) [!].gen")));

// UI_TEST_PORT: the app was built with this debugging port, see .github/workflows/build.yml.
const port = Number(process.env.UI_TEST_PORT) || 9300 + Math.floor(Math.random() * 500);
const app = spawn(path.join(repo, "target/debug/romm-floppy-sync.exe"), [], {
  env: { ...process.env, ROMM_FLOPPY_SYNC_DIR: dirs.config, ROMM_TOKEN: "demo", ROMM_FLOPPY_SYNC_RELEASES: `${mock.url}/releases`, WEBVIEW2_USER_DATA_FOLDER: dirs.web,
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}` }, stdio: "inherit",
});

let ws, next = 0;
const waiting = new Map(), errors = [];
const cdp = (method, params = {}) => new Promise((resolve) => { waiting.set(++next, resolve); ws.send(JSON.stringify({ id: next, method, params })); });
async function js(code) {
  const r = await cdp("Runtime.evaluate", { expression: `(async () => { ${code} })()`, awaitPromise: true, returnByValue: true });
  if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
  return r.result.value;
}
async function until(code, what = code) {
  for (let i = 0; i < 150; i++) {
    if (await js(`return !!(${code})`)) return;
    await sleep(100);
  }
  throw new Error(`Timed out: ${what}\n${await js("return document.body.innerText")}`);
}
const button = (text, scope = "document") => `[...${scope}.querySelectorAll("button")].find((b) => b.textContent.trim().startsWith(${JSON.stringify(text)}))`;
const click = async (text, scope) => { await until(button(text, scope), `button ${text}`); await js(`${button(text, scope)}.click()`); };
const text = (sel) => js(`return document.querySelector("${sel}").innerText`);
const openGame = (name) => js(`[...document.querySelectorAll(".head")].find((h) => h.querySelector(".name").textContent === "${name}").click()`);
const ready = () => until(`document.getElementById("summary").textContent.includes("to copy")`, "comparison");
async function choose(id, value) {
  await until(`[...document.getElementById("${id}").options].some((o) => o.value === ${JSON.stringify(value)})`);
  await js(`const s = document.getElementById("${id}"); s.value = ${JSON.stringify(value)}; s.dispatchEvent(new Event("change"))`);
}
async function shot(name) {
  await js("document.activeElement?.blur()");
  await sleep(500);
  const { data } = await cdp("Page.captureScreenshot", { format: "png" });
  fs.writeFileSync(path.join(repo, process.env.UI_TEST_SHOTS ?? "target", `${name}.png`), Buffer.from(data, "base64"));
}
const theme = (value) => cdp("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value }] });

try {
  let page;
  for (let i = 0; !page && i < 240; i++) { // the first start can be slow
    await sleep(250);
    page = await fetch(`http://127.0.0.1:${port}/json`).then((r) => r.json()).then((l) => l.find((t) => t.type === "page")).catch(() => null);
  }
  assert.ok(page, `the window did not open (exit code ${app.exitCode})`);
  ws = new WebSocket(page.webSocketDebuggerUrl);
  ws.onmessage = ({ data }) => {
    const m = JSON.parse(data);
    if (m.id) { waiting.get(m.id)(m.result ?? {}); waiting.delete(m.id); }
    if (m.method === "Runtime.exceptionThrown") errors.push(m.params.exceptionDetails.exception?.description);
    if (m.method === "Log.entryAdded" && m.params.entry.level === "error") errors.push(m.params.entry.text);
  };
  await new Promise((r) => (ws.onopen = r));
  await cdp("Runtime.enable"); await cdp("Log.enable");
  await cdp("Emulation.setDeviceMetricsOverride", { width: 1180, height: 780, deviceScaleFactor: 1.5, mobile: false });
  await theme("light");

  console.log("gotek: games and defaults");
  await until(`document.querySelectorAll(".game").length === 8`, "8 games");
  await until(`!document.getElementById("refresh").disabled`, "drives listed");
  await until(`document.getElementById("notices").innerText.includes("Version 99.1.0 of RomM Floppy Sync")`, "a new version is announced");
  await click("Not now");
  assert.equal(await text("#notices"), "");
  await choose("drive", `${stick}:\\`);
  await ready();
  assert.match(await text("#summary"), /^13 files to copy/);
  await openGame("Moss Keeper");
  await until(`document.querySelectorAll("img.cover").length > 5`, "covers");
  assert.deepEqual(await js(`return [...document.querySelectorAll(".version input")].map((i) => i.checked)`), [true, true, false, false, false, false, false, true, true]);

  console.log("picks are saved in RomM");
  const boxes = (n) => js(`document.querySelectorAll(".version input")[${n}].click()`);
  await boxes(7); await boxes(8); // two quick clicks
  await until(`document.getElementById("summary").textContent.startsWith("11 files")`);
  await until(`!document.body.innerText.includes("Saving…")`);
  assert.equal(mock.notes.length, 1);
  assert.equal(mock.notes[0].title, "gotek");
  assert.equal(mock.notes[0].content, "- `Moss Keeper (1991)(Fernlight)(Disk 1 of 2)[cr QTX].adf`\n- `Moss Keeper (1991)(Fernlight)(Disk 2 of 2)[cr QTX].adf`");
  const info = `document.querySelectorAll(".version")[7].querySelector(".info")`;
  const ticks = () => js(`return [...document.querySelectorAll(".version input")].map((i) => i.checked)`);
  const before = await ticks();
  await js(`${info}.click()`);
  assert.match(await text(".meaning"), /Trained by LNR: 4 cheats you can turn on/);
  assert.deepEqual(await ticks(), before, "the (i) button does not tick the file");
  await shot("explain");
  await js(`${info}.click()`);
  assert.equal(await js(`return document.querySelectorAll(".meaning").length`), 0);
  await shot("gotek");
  await theme("dark"); await shot("gotek-dark"); await theme("light");

  console.log("a failed save is shown, and can be repeated");
  mock.failNotes = true;
  await boxes(0);
  await until(`document.getElementById("notices").innerText.includes("roms.user.write")`);
  mock.failNotes = false;
  await boxes(0);
  await until(`!document.getElementById("notices").innerText && !document.body.innerText.includes("Saving…")`);
  await ready();

  console.log("sync");
  await click("Review and sync");
  await until(`document.querySelector("dialog[open] h2")?.textContent.startsWith("Sync to")`);
  await shot("review");
  await click("Back up and sync");
  await until(`document.querySelector("dialog h2").textContent === "Done"`);
  assert.match(await text("dialog"), /Copied 11, kept 0/);
  assert.ok(fs.existsSync(path.join(dirs.gotek, "Glacier Golf/Glacier Golf (1993)(Polar Bit).adf")));
  assert.ok(fs.existsSync(path.join(dirs.gotek, "FF.CFG")));
  await click("Close", `document.querySelector("dialog")`);

  console.log("an unticked version can be deleted, with a save in the backup");
  const rust = path.join(dirs.gotek, "Rust Runners/Rust Runners (1990)(Oxide)[cr NVA].adf");
  fs.writeFileSync(rust, "SAVED GAME");
  await openGame("Moss Keeper"); await openGame("Rust Runners");
  await boxes(2);
  await until(`document.getElementById("summary").textContent.includes("1 no longer needed")`);
  await click("Review and sync");
  await until(`document.querySelector("dialog[open] .list input")`);
  await js(`document.querySelector("dialog .list input").click()`);
  await click("Back up and sync");
  await until(`document.querySelector("dialog h2").textContent === "Done"`);
  assert.match(await text("dialog"), /Copied 0, kept 10, deleted 1/);
  assert.ok(!fs.existsSync(rust));
  assert.equal(fs.readFileSync(path.join(tmp, "nas/Amiga backup/current/Rust Runners", path.basename(rust)), "utf8"), "SAVED GAME");
  await click("Close", `document.querySelector("dialog")`);
  await click("Back to default");
  await until(`document.getElementById("summary").textContent.startsWith("1 file to copy")`);
  assert.equal(mock.notes.length, 1, "the note is gone again");

  console.log("another folder layout");
  await click("Settings"); await until(`document.querySelector("dialog[open] [data-layout=gotek]")`);
  await js(`const s = document.querySelector("[data-layout=gotek]"); s.value = "several"; s.dispatchEvent(new Event("change")); document.querySelector("[data-letters=gotek]").click()`);
  assert.match(await text("dialog"), /Example: L\/Lotus\/Lotus \(Disk 1 of 2\).adf and T\/Tapper.adf/);
  await click("Save", `document.querySelector("dialog")`);
  await until(`!document.querySelector("dialog[open]") && document.getElementById("summary").textContent.includes("10 in another place")`);
  await click("Review and sync"); await until(`document.querySelector("dialog[open] h2")?.textContent.startsWith("Sync to")`);
  await click("Select all", `document.querySelector("dialog")`);
  await shot("layout");
  await click("Back up and sync");
  await until(`document.querySelector("dialog h2").textContent === "Done"`);
  assert.match(await text("dialog"), /Copied 1, kept 10, moved 10/);
  assert.ok(fs.existsSync(path.join(dirs.gotek, "G/Glacier Golf (1993)(Polar Bit).adf")));
  assert.ok(fs.existsSync(path.join(dirs.gotek, "M/Moss Keeper")) && !fs.existsSync(path.join(dirs.gotek, "Moss Keeper")));
  await click("Close", `document.querySelector("dialog")`);

  console.log("restore a save");
  const golf = path.join(dirs.gotek, "G/Glacier Golf (1993)(Polar Bit).adf");
  const original = fs.readFileSync(golf);
  const played = Buffer.from(original).fill(1, 0, 9);
  const syncNow = async () => {
    await click("Review and sync"); await until(`document.querySelector("dialog[open] h2")?.textContent.startsWith("Sync to")`);
    await click("Back up and sync"); await until(`document.querySelector("dialog h2").textContent === "Done"`);
    await click("Close", `document.querySelector("dialog")`);
    await until(`!document.querySelector("dialog[open]") && !document.getElementById("sync").disabled`);
  };
  await syncNow();
  fs.writeFileSync(golf, played);
  await syncNow();
  fs.writeFileSync(golf, Buffer.from(original).fill(2, 0, 9)); // a save that went wrong
  await openGame("Glacier Golf");
  await click("Restore a save…");
  await until(`document.querySelectorAll("dialog .save").length === 2`, "two versions");
  assert.match(await text("dialog"), /Last backup[^]*Until .* as it came from RomM/);
  await shot("restore");
  await click("Restore", `document.querySelector("dialog .save")`);
  await until(`document.querySelector("dialog h2").textContent === "Done"`);
  assert.deepEqual(fs.readFileSync(golf), played);
  await click("Close", `document.querySelector("dialog")`);
  await ready();

  console.log("pi1541");
  await click("C64");
  await until(`document.querySelectorAll(".game").length === 6 && !document.getElementById("refresh").disabled`);
  await choose("drive", `${card}:\\`);
  await ready();
  assert.match(await text("#summary"), /^6 files to copy .* 1 already on the drive/);
  assert.match(await text("#notices"), /1581 ROM/);
  await openGame("Cobalt Canyon");
  await shot("pi1541");
  await click("Review and sync");
  await until(`document.querySelector("dialog[open] h2")?.textContent.startsWith("Sync to")`);
  assert.match(await text("dialog"), /Your own files \(1\)/);
  await click("Back up and sync");
  await until(`document.querySelector("dialog h2").textContent === "Done"`);
  assert.deepEqual(fs.readdirSync(path.join(dirs.pi1541, "1541/games")).sort(),
    ["Beetle Relay +3 [HLX].d64", "Cobalt Canyon", "Marble Post", "My own disk.d64", "Turnip Wars_v1.2_+6D.d64", "disco.d64"].sort());
  assert.match(await text("dialog"), /Updated 1 swap list/);
  assert.equal(fs.readFileSync(path.join(dirs.pi1541, "1541/games/Marble Post/Marble Post.lst"), "utf8"),
    "Marble Post side A.d64\r\nMarble Post side B.d64\r\n\0");
  await click("Close", `document.querySelector("dialog")`);

  console.log("everdrive: the whole library");
  await click("Mega Drive");
  await until(`document.querySelectorAll(".game").length === 5 && !document.getElementById("refresh").disabled`);
  assert.equal(await js(`return document.getElementById("collection").selectedOptions[0].textContent`), "Whole library");
  await choose("drive", `${cart}:\\`);
  await ready();
  assert.match(await text("#summary"), /^9 files to copy .* 1 already on the drive$/);
  assert.equal(await text("#notices"), "");
  await openGame("Comet Pilot");
  assert.deepEqual(await ticks(), [true, true, true], "every version by default");
  await shot("everdrive");
  await click("Review and sync"); await until(`document.querySelector("dialog[open] h2")?.textContent.startsWith("Sync to")`);
  await click("Back up and sync");
  await until(`document.querySelector("dialog h2").textContent === "Done"`);
  assert.match(await text("dialog"), /Copied 9, kept 1\.[^]*Backup: 1 new, 0 changed/);
  assert.deepEqual(fs.readdirSync(dirs.everdrive).filter((n) => !n.startsWith(".")).sort(), ["0-9", "C", "I", "MEGA", "T", "V"]);
  assert.ok(fs.existsSync(path.join(dirs.everdrive, "T/Turbo Tapir (32X)/Turbo Tapir (32X) (JU) [!].32x")));
  await click("Close", `document.querySelector("dialog")`);
  await ready();
  assert.match(fs.readFileSync(path.join(dirs.config, "last-job.log"), "utf8"), /Sync EverDrive[^]*Copied C\/Comet Pilot[^]*Done/);

  console.log("a slow old load does not replace a newer one");
  const games = (n) => until(`document.querySelectorAll(".game").length === ${n}`, `${n} games`);
  const review = async () => { await click("Review and sync"); await until(`document.querySelector("dialog[open] h2")?.textContent.startsWith("Sync to")`); };
  const cancel = async () => { await click("Cancel", `document.querySelector("dialog")`); await until(`!document.querySelector("dialog[open]")`); };
  await choose("collection", "2"); await games(6);
  mock.wait.library = 1500;
  await choose("collection", "");
  await sleep(200);
  await choose("collection", "1"); await games(8);
  await sleep(2000); // the library has arrived by now
  mock.wait = {};
  await ready();
  assert.equal(await js(`return document.getElementById("collection").value`), "1");
  await review();
  assert.match(await text("dialog"), /Nothing to copy/, "no Mega Drive games of the library: these are Amiga games");
  await cancel();
  await choose("collection", ""); await games(5); await ready();

  console.log("a tick is not lost while another one is being saved");
  await openGame("Comet Pilot");
  mock.wait.notes = 400;
  await boxes(0); await sleep(150); await boxes(1);
  await until(`!document.body.innerText.includes("Saving…")`);
  assert.deepEqual(await ticks(), [false, false, true]);
  await boxes(0); // the review waits for this one
  await review();
  assert.match(await text("dialog"), /No longer needed \(1\)/);
  await cancel();
  mock.wait = {};
  await click("Back to default");
  await until(`[...document.querySelectorAll(".version input")].every((i) => i.checked)`);
  await sleep(300);
  // The same just after a save, while a slow drive is being compared.
  const slowPreview = (ms) => fs.writeFileSync(path.join(dirs.config, "slow-preview"), String(ms));
  slowPreview(1000);
  await boxes(0); await sleep(500); await boxes(1); await sleep(500);
  await until(`!document.body.innerText.includes("Saving…")`);
  assert.deepEqual(await ticks(), [false, false, true]);
  slowPreview(0);
  await click("Back to default");
  await until(`!document.body.innerText.includes("My picks")`);

  console.log("a slow old comparison is not used for another device");
  slowPreview(1500);
  await js(`document.getElementById("refresh").click()`);
  await sleep(300);
  slowPreview(0);
  await click("C64"); await games(6);
  await choose("drive", `${card}:\\`); await ready();
  const c64 = await text("#summary");
  await sleep(1700);
  assert.equal(await text("#summary"), c64);
  await click("Mega Drive"); await games(5);
  await choose("drive", `${cart}:\\`); await ready();

  console.log("drives that come and go");
  const drive = (dir, name, label, serial) => ({ id: "7", name, size: 8e9, sector: 512, table: "MBR", volumes: [{ root: dir, label, fs: "FAT32", serial }] });
  const plug = async (...drives) => {
    fs.writeFileSync(path.join(dirs.config, "drives.json"), JSON.stringify(drives));
    await js(`document.getElementById("refresh").click()`);
    await until(`!document.getElementById("refresh").disabled`);
  };
  const selected = () => js(`return document.getElementById("drive").value`);
  const [real, amiga] = [path.join(tmp, "real card"), path.join(tmp, "amiga stick")];
  fs.mkdirSync(real); fs.mkdirSync(amiga); fs.writeFileSync(path.join(amiga, "mine.adf"), "mine");
  await choose("drive", "");
  await plug(drive(real, "Reader", "EVERDRIVE", "1"), drive(amiga, "Stick", "GOTEK", "2"));
  assert.equal(await selected(), "", "with two, the user chooses");
  await choose("drive", real); await ready();
  await plug(drive(amiga, "Stick", "GOTEK", "2"));
  assert.equal(await selected(), "", "the other one does not take its place");
  await click("C64"); await games(6); await click("Mega Drive"); await games(5);
  assert.equal(await selected(), "", "also not after changing the mode");
  await plug(drive(real, "Reader", "EVERDRIVE", "1"));
  assert.equal(await selected(), real, "but it comes back by itself");
  await ready();
  await plug(drive(real, "Reader", "EVERDRIVE", "3"));
  assert.equal(await selected(), "", "another card in the same place");
  await choose("drive", real); await ready();
  await review();
  assert.match(await text("dialog h2"), /EVERDRIVE \(Reader\)$/);
  // Swapped while the review is open: the program itself checks too.
  fs.writeFileSync(path.join(dirs.config, "drives.json"), JSON.stringify([drive(real, "Reader", "GOTEK", "2")]));
  await click("Back up and sync");
  await until(`document.querySelector("dialog h2").textContent === "Stopped"`);
  assert.match(await text("dialog"), /The drive has changed/);
  assert.deepEqual(fs.readdirSync(real), []);
  await click("Close", `document.querySelector("dialog")`);
  await until(`document.getElementById("drive").value === ""`);
  await plug();
  await choose("drive", `${cart}:\\`); await ready();

  console.log("theme");
  const background = () => js(`return getComputedStyle(document.body).backgroundColor`);
  const pickTheme = async (value, then) => {
    await click("Settings"); await until(`document.querySelector("dialog[open] [data-setting=theme]")`);
    await js(`const s = document.querySelector("[data-setting=theme]"); s.value = "${value}"; s.dispatchEvent(new Event("change"))`);
    // The close event of an earlier dialog can come late, when this one is already open.
    await js(`document.getElementById("dialog").dispatchEvent(new Event("close"))`);
    const shown = await background();
    await click(then, `document.querySelector("dialog")`);
    await until(`!document.querySelector("dialog[open]")`);
    return shown;
  };
  const savedTheme = () => JSON.parse(fs.readFileSync(path.join(dirs.config, "settings.json"), "utf8")).theme;
  const [light, dark] = ["rgb(246, 245, 243)", "rgb(27, 27, 31)"];
  assert.equal(await background(), light);
  assert.equal(await pickTheme("dark", "Cancel"), dark);
  await until(`getComputedStyle(document.body).backgroundColor === "${light}"`, "Cancel brings the old theme back");
  await pickTheme("dark", "Save");
  assert.deepEqual([await background(), savedTheme()], [dark, "dark"]);
  await pickTheme("system", "Save");
  assert.deepEqual([await background(), savedTheme()], [light, "system"]);
  await ready();

  console.log("tools and settings");
  await click("Drive tools"); await until(`document.querySelector("dialog[open]")`);
  assert.match(await text("dialog"), /No USB stick or memory card found/);
  await click("Close", `document.querySelector("dialog")`);
  await click("Settings"); await until(`document.querySelector("dialog[open]")`);
  await js(`document.querySelector("dialog input[type=text]").value = "https://romm.example.org"`);
  await shot("settings");
  // Two devices with one backup folder would mix their files.
  fs.writeFileSync(path.join(dirs.config, "pick-folder"), `${nas}:\\Amiga backup`);
  await js(`[...document.querySelectorAll("dialog button")].filter((b) => b.textContent === "Choose…")[1].click()`);
  await sleep(200);
  await click("Save", `document.querySelector("dialog")`);
  await until(`document.querySelector("dialog .bad")?.textContent.includes("same backup folder")`);
  await js(`[...document.querySelectorAll("dialog button")].filter((b) => b.textContent === "Clear")[1].click()`);
  await click("Save", `document.querySelector("dialog")`);
  await until(`document.querySelector("dialog .bad")?.textContent.includes("Paste a token for this server")`, "the token is not sent to another server");
  await click("Cancel", `document.querySelector("dialog")`);
  assert.deepEqual(errors, []);
  console.log("PASS");
} catch (e) {
  console.error(e, errors);
  process.exitCode = 1;
  await Promise.race([shot("../target/failed").catch(() => {}), sleep(3000)]);
} finally {
  app.kill();
  mock.server.close(); mock.server.closeAllConnections();
  await sleep(700);
  for (const l of letters) execFileSync("subst", [`${l}:`, "/d"]);
  try { fs.rmSync(tmp, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }); } catch {}
  process.exit();
}
