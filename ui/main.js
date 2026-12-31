import { explain } from "./tags.js";
import { selectDrive, volumesOf } from "./drives.js";

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

/** The devices, by id: what the program tells about them when it starts. */
let MODES = {};
const FOLDER = "folder:"; // drive list entry for a folder instead of a drive
const $ = (id) => document.getElementById(id);

const state = {
  settings: null,
  hasToken: false,
  mode: "gotek",
  collections: [],
  games: null, // null while loading
  load: 0, // which load the games are from
  drives: [],
  root: "", // where the selected drive can be opened
  key: "", // what that drive looks like, or "" for a folder
  used: {}, // the key of the last drive, by mode
  ejected: "", // the key of a drive that was ejected and may still be listed
  preview: null,
  open: new Set(),
  explained: new Set(), // ids of the files whose name is explained
  saving: new Map(), // game id -> promise
  errors: {}, // by what failed: collections, games, drives or preview
  notice: null, // something about the settings, from the start of the program
  jobs: 0, // long commands that are running
  update: null, // a newer version of this program
  request: 0, // counts loads, so that a slow answer to an old one is ignored
};

/** Create an element. Text is always set as text, never as HTML. */
function h(tag, props = {}, ...children) {
  const [name, ...classes] = tag.split(".");
  const el = document.createElement(name);
  if (classes.length) el.className = classes.join(" ");
  for (const [k, v] of Object.entries(props)) {
    if (k.startsWith("on")) el.addEventListener(k.slice(2), v);
    else if (k in el) el[k] = v;
    else el.setAttribute(k, v);
  }
  el.append(...children.flat(Infinity).filter((c) => c !== null && c !== undefined && c !== false));
  return el;
}
const size = (bytes) => (bytes < 1048576 ? `${Math.ceil(bytes / 1024)} KB` : `${(bytes / 1048576).toFixed(1)} MB`);
const diskSize = (bytes) => `${(bytes / 1e9).toFixed(bytes < 1e10 ? 1 : 0)} GB`;
const plural = (n, one, many = one + "s") => `${n} ${n === 1 ? one : many}`;
const modeSettings = () => state.settings[state.mode];

const showTheme = (theme) => (document.documentElement.dataset.theme = theme);

// ---------------------------------------------------------------- dialogs

let locked = false, shown = 0;

/** Show a dialog, in place of the one that is open. Returns a number for isShown. */
function dialog(title, body, buttons, options = {}) {
  const d = $("dialog");
  locked = options.locked ?? false;
  d.setAttribute("aria-label", title);
  d.replaceChildren(h("h2", {}, title), h("div.body", {}, body), h("div.buttons", {}, buttons));
  if (!d.open) d.showModal();
  return ++shown;
}
/** False if the user closed it, or if another took its place, while something was loading. */
const isShown = (id) => $("dialog").open && id === shown;
const closeDialog = () => { locked = false; $("dialog").close(); };
const closeButton = (text = "Close") => h("button", { type: "button", onclick: closeDialog }, text);
const stayOpen = (e) => locked && e.preventDefault();
$("dialog").addEventListener("cancel", stayOpen);
$("dialog").addEventListener("keydown", (e) => e.key === "Escape" && stayOpen(e));
// The event can come late, when another dialog is already open: leave that one alone.
$("dialog").addEventListener("close", () => {
  if ($("dialog").open) return;
  if (locked) return $("dialog").showModal(); // a browser closes it at the second Esc, whatever the page says
  showTheme(state.settings.theme); // undo an unsaved theme
});

function showError(title, error) {
  dialog(title, [h("p", {}, String(error))], [closeButton()]);
}

// ---------------------------------------------------------------- loading

async function loadCollections() {
  if (!state.hasToken || !state.settings.server) return;
  try {
    const r = await invoke("connect", { server: state.settings.server, token: null });
    state.collections = r.collections;
    delete state.errors.collections;
  } catch (e) {
    state.errors.collections = String(e);
  }
}

/** Load the games of the chosen collection. Load the preview after this. */
async function loadGames() {
  const request = ++state.request;
  const { mode } = state, { collection } = modeSettings();
  dropPreview();
  state.games = null;
  delete state.errors.games;
  state.open.clear();
  render();
  if (!(collection || MODES[mode].library) || !state.settings.server || !state.hasToken) return;
  try {
    const { load, games } = await invoke("load_games", { mode, collection });
    if (request !== state.request) return;
    Object.assign(state, { load, games });
  } catch (e) {
    if (request !== state.request) return;
    state.errors.games = String(e);
  }
  render();
}

/** Drives named by the format command, or used here before, of other devices. */
const isForeign = (v) => Object.values(MODES).some((m) => m.id !== state.mode
  && (v.view.volume.label.toUpperCase() === m.label || v.key === state.used[m.id]));

async function loadDrives() {
  const mode = state.mode;
  $("refresh").disabled = true;
  try {
    const drives = await invoke("list_drives", { mode });
    if (mode !== state.mode) return;
    state.drives = drives;
    delete state.errors.drives;
    if (!volumesOf(drives).some((v) => v.key === state.ejected)) state.ejected = "";
    const { root, key, ejected } = state;
    const now = selectDrive(drives, { root, key, folder: modeSettings().folder, used: state.used[mode], ejected, foreign: isForeign });
    if (now.root !== root || now.key !== key) dropPreview();
    choose(now);
  } catch (e) {
    state.errors.drives = String(e);
  } finally {
    $("refresh").disabled = false;
  }
  render();
}

function choose({ root, key }) {
  Object.assign(state, { root, key });
  if (key) state.used[state.mode] = key;
}

let previews = 0;
/** Forget what a sync would do, also if that is being worked out now. */
function dropPreview() {
  previews++;
  state.preview = null;
}

/** Work out what a sync would do. Returns false if something newer took its place. */
async function loadPreview(rescan) {
  const n = ++previews;
  delete state.errors.preview;
  if (!state.root || !state.games) {
    state.preview = null;
    render();
    return true;
  }
  if (state.jobs) return true; // comes after the job
  try {
    const preview = await invoke("preview", { mode: state.mode, load: state.load, root: state.root, rescan });
    if (n !== previews) return false;
    state.preview = preview;
  } catch (e) {
    if (n !== previews) return false;
    state.preview = null;
    if (!state.jobs) state.errors.preview = String(e);
  }
  render();
  return true;
}

async function switchMode(mode) {
  if (mode === state.mode) return;
  await flushPicks();
  dropPreview();
  Object.assign(state, { mode, root: "", key: "", errors: {}, drives: [] });
  state.settings.last_mode = mode;
  saveSettings();
  await Promise.all([loadDrives(), loadGames()]);
  await loadPreview(true);
}

const saveSettings = () =>
  invoke("save_settings", { settings: state.settings }).catch((e) => showError("Settings", e));

// ---------------------------------------------------------------- picking versions

/** Save one game's ticks. Saves for the same game wait for each other. */
function setPicks(game, files) {
  if (files) {
    const ids = new Set(files);
    game.files.forEach((f) => (f.ticked = ids.has(f.id)));
  }
  game.picked = files !== null;
  const { mode, load } = state;
  const before = state.saving.get(game.id) ?? Promise.resolve();
  const save = before.then(async () => {
    if (game.latest !== save) return; // a newer tick will save everything
    try {
      const saved = await invoke("set_picks", { mode, load, game: game.id, files });
      if (game.latest === save) Object.assign(game, saved, { saveError: "" });
    } catch (e) {
      game.saveError = String(e);
    }
    if (game.latest === save) state.saving.delete(game.id);
    if (load !== state.load) return;
    render(); // the files are new objects
    await loadPreview(false);
  });
  game.latest = save;
  state.saving.set(game.id, save);
  render();
}

const ticked = (game) => game.files.filter((f) => f.ticked).map((f) => f.id);
const flushPicks = () => Promise.all(state.saving.values());

// ---------------------------------------------------------------- drawing

const selectedVolume = () => volumesOf(state.drives).find((v) => v.root === state.root && v.key === state.key) ?? null;
/** The selected drive, for commands that check that it is still the same one. */
const selectedDrive = () => selectedVolume()?.drive.drive ?? null;

function notices() {
  const out = [];
  const add = (text, bad, ...buttons) => out.push(h(bad ? "div.bad" : "div", {}, h("span.grow", {}, text), buttons.filter(Boolean)));
  const errors = [...new Set(Object.values(state.errors))];
  errors.forEach((e, i) => add(e, true, i === 0 && h("button", { onclick: () => { state.errors = {}; reload(); } }, "Try again")));
  if (state.notice) add(state.notice, true, h("button", { onclick: () => { state.notice = null; render(); } }, "OK"));
  const broken = state.games?.filter((g) => g.saveError) ?? [];
  if (broken.length) add(`Picks not saved in RomM for ${broken.map((g) => g.title).join(", ")}. ${broken[0].saveError}`, true,
    h("button", { onclick: () => broken.forEach((g) => setPicks(g, g.picked ? ticked(g) : null)) }, "Save again"));
  if (state.update) add(`Version ${state.update} of RomM Floppy Sync is available.`, false,
    h("button", { onclick: () => invoke("open_releases").catch((e) => showError("New version", e)) }, "Download"),
    h("button", { onclick: () => { state.update = null; render(); } }, "Not now"));
  const volume = selectedVolume();
  const format = () => h("button", { onclick: () => formatDialog(volume.drive) }, "Format…");
  volume?.view.problems.forEach((p, i, all) => add(p, true, volume.view.needs_format && i === all.length - 1 && format()));
  volume?.view.warnings.forEach((w) => add(w, false, format()));
  const check = state.preview?.check;
  check?.problems.forEach((p) => add(p, true, check.needs_setup && h("button", { onclick: copyDialog }, "Copy files…")));
  check?.warnings.forEach((w) => add(w, false));
  return out;
}

const problems = () => (selectedVolume()?.view.problems.length ?? 0) + (state.preview?.check.problems.length ?? 0);

function gameRow(game, copy, kept) {
  const count = ticked(game).length;
  const toCopy = game.files.filter((f) => copy.has(f.id)).length;
  const present = game.files.filter((f) => kept.has(f.id)).length;
  const open = state.open.has(game.id);
  const toggle = () => {
    open ? state.open.delete(game.id) : state.open.add(game.id);
    render();
  };
  const about = !game.files.length ? "Nothing to copy"
    : game.files.length === 1 ? (count ? game.files[0].name : "Not selected")
    : `${count} of ${game.files.length} files selected`;
  const chips = [
    game.warnings.length > 0 && h("span.chip.warn", {}, "Needs attention"),
    game.picked && h("span.chip", { title: "Saved as a note in RomM" }, state.saving.has(game.id) ? "Saving…" : "My picks"),
    toCopy > 0 && h("span.chip.copy", {}, `Copy ${toCopy}`),
    present > 0 && !toCopy && h("span.chip.on", {}, "On drive"),
  ];
  return h(open ? "section.game.open" : "section.game", {},
    h("button.head", { "aria-expanded": String(open), onclick: toggle, "data-game": game.id },
      coverOf(game),
      h("span.titles", {}, h("div.name", {}, game.title), h("div.dim", {}, about)), chips),
    open && versions(game, copy, kept));
}

function versions(game, copy, kept) {
  const info = (f, meanings) => h("button.info", {
    type: "button", title: "What do the abbreviations mean?", "aria-label": `Explain ${f.name}`, "aria-expanded": String(state.explained.has(f.id)),
    onclick: (e) => {
      const show = !state.explained.has(f.id);
      show ? state.explained.add(f.id) : state.explained.delete(f.id);
      e.currentTarget.setAttribute("aria-expanded", String(show));
      const line = e.currentTarget.closest(".version");
      if (!show) return line.nextElementSibling.remove();
      line.after(meaning(meanings));
      line.nextElementSibling.scrollIntoView({ block: "nearest" });
    },
  }, "i");
  const meaning = (meanings) => h("dl.meaning", {}, meanings.map(([tag, text]) => [h("dt", {}, tag), h("dd", {}, text)]));
  const row = (f) => {
    const meanings = explain(state.mode, f.name);
    return [versionRow(f, meanings.length > 0 && info(f, meanings)), meanings.length > 0 && state.explained.has(f.id) && meaning(meanings)];
  };
  const versionRow = (f, explainButton) => h("label.version", {},
    h("input", {
      type: "checkbox", checked: f.ticked, "data-file": f.id,
      onchange: (e) => {
        // After a save, the game has new file objects.
        game.files.find((now) => now.id === f.id).ticked = e.target.checked;
        setPicks(game, ticked(game));
      },
    }),
    h("span.file", {}, f.name, explainButton),
    f.reason && h("span.chip", {}, f.reason),
    copy.has(f.id) && h("span.chip.copy", {}, "Copy"),
    kept.has(f.id) && h("span.chip.on", {}, "On drive"),
    h("span.dim", {}, size(f.size)));
  return h("div.versions", {},
    game.warnings.map((w) => h("div.note", {}, w)),
    h("div.actions", {},
      game.files.length > 1 && [
        h("button.link", { onclick: () => setPicks(game, game.files.map((f) => f.id)) }, "Select all"),
        h("button.link", { onclick: () => setPicks(game, []) }, "Select none"),
        game.picked && h("button.link", { onclick: () => setPicks(game, null) }, "Back to default"),
      ],
      MODES[state.mode].saves_in_games && state.preview?.backup && game.files.some((f) => kept.has(f.id))
        && h("button.link", { onclick: () => restoreDialog(game) }, "Restore a save…")),
    game.files.map(row),
    game.unusable.map((u) => h("div.version.dim", {}, u)));
}

const covers = new Map(); // "mode:id" -> data URL
const coverQueue = new IntersectionObserver((entries) => {
  for (const { isIntersecting, target } of entries) {
    if (!isIntersecting) continue;
    coverQueue.unobserve(target);
    const key = target.dataset.cover;
    const [mode, id] = key.split(":"), { load } = state;
    covers.set(key, "");
    invoke("cover", { mode, load, game: Number(id) }).then((url) => {
      covers.set(key, url);
      document.querySelectorAll(`[data-cover="${key}"]`).forEach((el) => el.replaceWith(h("img.cover", { src: url, alt: "" })));
    }).catch(() => load !== state.load && covers.delete(key)); // otherwise the letter stays
  }
});

function coverOf(game) {
  const key = `${state.mode}:${game.id}`;
  if (covers.get(key)) return h("img.cover", { src: covers.get(key), alt: "" });
  const el = h("span.cover", { "aria-hidden": "true" }, game.title[0]?.toUpperCase() ?? "?");
  if (game.has_cover) {
    el.dataset.cover = key;
    if (!covers.has(key)) coverQueue.observe(el);
  }
  return el;
}

function emptyText() {
  if (!state.settings.server || !state.hasToken)
    return ["Connect to your RomM server to begin.", h("br"), h("button.primary", { onclick: settingsDialog }, "Open settings")];
  if (state.errors.games || state.errors.collections) return "";
  if (!modeSettings().collection && !MODES[state.mode].library) return "Choose the collection to copy.";
  if (!state.games) return "Loading games…";
  return state.games.length ? "No games match." : modeSettings().collection ? "This collection has no games." : "RomM has no games for this platform.";
}

function render() {
  if (!state.settings) return;
  document.documentElement.dataset.mode = state.mode;
  document.querySelectorAll("[data-mode]").forEach((b) => b.setAttribute("aria-checked", String(b.dataset.mode === state.mode)));

  $("collection").replaceChildren(h("option", { value: "" }, MODES[state.mode].library ? "Whole library" : "Choose…"),
    ...state.collections.map((c) => h("option", { value: c.id }, `${c.name} (${c.rom_count})`)));
  $("collection").value = modeSettings().collection ?? "";

  const volumes = state.drives.flatMap((d) => (d.volumes.length ? d.volumes : [{ volume: { root: "", label: "", fs: "" } }])
    .map(({ volume: v }) => h("option", { value: v.root, disabled: !v.root },
      `${v.root || "Not ready"} ${v.label} (${d.drive.name}, ${diskSize(d.drive.size)})`)));
  const folder = modeSettings().folder;
  $("drive").replaceChildren(
    h("option", { value: "" }, volumes.length ? "Choose…" : "No drive found"), ...volumes,
    folder ? h("option", { value: folder }, folder) : "", h("option", { value: FOLDER }, "Use a folder…"));
  $("drive").value = state.root;

  $("notices").replaceChildren(...notices());

  const plan = state.preview?.plan;
  const copy = new Set(plan?.copy.map((c) => c.file_id));
  const kept = new Set([...(plan?.kept ?? []), ...(plan?.removable ?? [])].map((k) => k.file_id));
  const text = $("search").value.trim().toLowerCase();
  const tests = {
    all: () => true,
    several: (g) => g.files.length > 1,
    picked: (g) => g.picked,
    copy: (g) => g.files.some((f) => copy.has(f.id)),
    attention: (g) => g.warnings.length > 0 || g.saveError,
  };
  const shown = (state.games ?? []).filter((g) => tests[$("filter").value](g)
    && (!text || g.title.toLowerCase().includes(text) || g.files.some((f) => f.name.toLowerCase().includes(text))));

  const main = $("games");
  const scroll = main.scrollTop;
  const focus = document.activeElement?.dataset;
  main.replaceChildren(...(shown.length ? shown.map((g) => gameRow(g, copy, kept)) : [h("div.empty", {}, emptyText())]));
  main.scrollTop = scroll;
  if (focus?.file) main.querySelector(`[data-file="${focus.file}"]`)?.focus();
  else if (focus?.game) main.querySelector(`[data-game="${focus.game}"]`)?.focus();

  $("count").textContent = state.games ? plural(shown.length, "game") : "";
  $("summary").textContent = !state.games ? "" : !state.root ? "Choose a drive to see what is missing."
    : !plan ? (state.errors.preview ? "The drive could not be read." : "Reading the drive…")
    : [`${plural(plan.copy.length, "file")} to copy (${size(plan.copy_size)})`, `${plan.kept.length} already on the drive`,
       plan.moves.length && `${plan.moves.length} in another place`,
       plan.removable.length && `${plan.removable.length} no longer needed`].filter(Boolean).join(" · ");
  $("sync").disabled = !plan || problems() > 0;
  $("tools").disabled = !state.root && !state.drives.length;
}

// ---------------------------------------------------------------- syncing

async function reviewDialog() {
  // The dialog also keeps everything else from changing in the meantime.
  const id = dialog("Review", [h("p", {}, "Comparing the drive with RomM…")], [closeButton("Cancel")]);
  const { mode, root, key } = state;
  await flushPicks();
  if (key) await loadDrives();
  const same = state.root === root && state.key === key;
  while (same && isShown(id) && !(await loadPreview(true)));
  if (!isShown(id)) return;
  if (!same) return showError("Review", "The drive has changed or is not there any more. Choose it again.");
  if (!state.preview || problems()) return closeDialog(); // the page says why
  const drive = selectedDrive(), { load } = state, { revision } = state.preview, { saves_in_games } = MODES[mode];
  const { plan, backup } = state.preview;
  const boxes = plan.removable.map((r) => ({ r, box: h("input", { type: "checkbox", disabled: !backup }) }));
  const moves = plan.moves.map((m) => ({ m, box: h("input", { type: "checkbox" }) }));
  const names = (items) => h("ul.list", {}, items.map((i) => h("li", {}, i)));
  const all = (list) => h("button.link", { onclick: () => list.forEach((b) => (b.box.checked = true)) }, "Select all");
  const go = () => runJob("Syncing", "run_sync",
    { mode, load, revision, root, drive, delete: boxes.filter((b) => b.box.checked).map((b) => b.r.rel),
      moves: moves.filter((b) => b.box.checked).map((b) => b.m.from) }, syncResult, () => selectedVolume() && [ejectButton()]);
  dialog(`Sync to ${[root, selectedVolume()?.view.volume.label, drive && `(${drive.name})`].filter(Boolean).join(" ")}`, [
    backup ? h("p", {}, !saves_in_games ? "First, your saves and all files that RomM does not have are backed up to " : "First, new and changed files on the drive are backed up to ", h("b", {}, backup), ".")
      : h("div.note", {}, "No backup folder is set, so saved games on the drive are not backed up. ",
          h("button.link", { onclick: settingsDialog }, "Choose one in Settings")),
    h("h3", {}, plan.copy.length ? `Copy ${plural(plan.copy.length, "file")} (${size(plan.copy_size)})` : "Nothing to copy"),
    plan.copy.length > 0 && names(plan.copy.map((c) => c.rel)),
    moves.length > 0 && [
      h("h3", {}, `Not where your folder layout puts them (${moves.length})`),
      h("p.dim", {}, "Tick what to move. The rest stays where it is and keeps working. ", all(moves)),
      h("ul.list", {}, moves.map(({ m, box }) => h("li", {}, h("label", {}, box, h("span.path", {}, `${m.from} → ${m.to}`))))),
    ],
    boxes.length > 0 && [
      h("h3", {}, `No longer needed (${boxes.length})`),
      h("p.dim", {}, backup ? `Tick what to delete from the drive. It is only deleted if the backup ${saves_in_games ? "" : "or RomM "}has an identical copy. ` : "Deleting needs a backup folder.", backup && all(boxes)),
      h("ul.list", {}, boxes.map(({ r, box }) => h("li", {}, h("label", {}, box, h("span.path", {}, r.rel), h("span.chip", {}, r.why))))),
    ],
    plan.differs.length > 0 && [
      h("h3", {}, `Not the same as in RomM (${plan.differs.length})`),
      h("p.dim", {}, "These may be damaged, or an older version than RomM has now. They stay as they are. To get RomM's version, delete them from the drive yourself and sync again."),
      names(plan.differs),
    ],
    plan.own.length > 0 && [
      h("h3", {}, `Your own files (${plan.own.length})`),
      h("p.dim", {}, "These did not come from RomM and are left alone."), names(plan.own),
    ],
  ], [closeButton("Cancel"), h("button.primary", { onclick: go }, backup ? "Back up and sync" : "Sync without backup")]);
}

function syncResult(r) {
  const b = r.backup;
  return [
    r.failed.length > 0 && h("div.note.bad", {}, `${plural(r.failed.length, "file")} could not be copied. Sync again to retry.`),
    h("p", {}, `Copied ${r.copied}, kept ${r.kept}` + (r.deleted ? `, deleted ${r.deleted}` : "") + (r.moved ? `, moved ${r.moved}` : "") + "."),
    b && h("p", {}, `Backup: ${b.new} new, ${b.changed.length} changed, ${b.unchanged} unchanged.`),
    b?.changed.length > 0 && [h("h3", {}, "Changed since the last backup (saved games?)"), h("ul.list", {}, b.changed.map((c) => h("li", {}, c)))],
    r.lists > 0 && h("p", {}, `Updated ${plural(r.lists, "swap list")}.`),
    !selectedVolume() && h("p", {}, "Eject the drive before you unplug it."),
  ];
}

let onJob = () => {};
listen("job", (e) => onJob(e.payload));

/** Run a long command with a progress dialog that cannot be closed until it ends. */
async function runJob(title, command, args, result, buttons = () => null) {
  const phase = h("p", {}, "Starting…"), bar = h("progress"), detail = h("p.dim.path", {}, "\u00a0"), warnings = h("div");
  const stop = h("button", { onclick: () => { stop.disabled = true; stop.textContent = "Stopping…"; invoke("cancel"); } }, "Cancel");
  onJob = (e) => {
    if (e.kind === "phase") { phase.textContent = e.text; bar.removeAttribute("value"); detail.textContent = "\u00a0"; }
    if (e.kind === "progress") { bar.max = Math.max(e.total, 1); bar.value = e.done; detail.textContent = e.text || "\u00a0"; }
    if (e.kind === "warning") warnings.append(h("div.note", {}, e.text));
  };
  dialog(title, [phase, bar, detail, warnings], [command === "format_drive" ? null : stop].filter(Boolean), { locked: true });
  state.jobs++;
  try {
    const r = await invoke(command, args);
    dialog("Done", [result(r), warnings], [buttons() ?? [], closeButton()].flat());
  } catch (e) {
    dialog("Stopped", [h("div.note.bad", {}, String(e)), warnings], [closeButton()]);
  }
  onJob = () => {};
  state.jobs--;
  await loadDrives();
  await loadPreview(true);
}

// ---------------------------------------------------------------- saved games

/** "2026-12-30_193000" as a date in the user's own format. */
function when(stamp) {
  const m = /^(\d+)-(\d+)-(\d+)_(\d\d)(\d\d)(\d\d)/.exec(stamp);
  return m ? new Date(m[1], m[2] - 1, m[3], m[4], m[5], m[6]).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" }) : stamp;
}

async function restoreDialog(game) {
  const { mode, load, root } = state, drive = selectedDrive();
  const title = `Restore a save of ${game.title}`;
  const id = dialog(title, [h("p", {}, "Looking in the backup…")], [closeButton("Cancel")]);
  let files;
  try {
    files = await invoke("history", { mode, load, root, game: game.id });
  } catch (e) {
    return isShown(id) && showError(title, e);
  }
  if (!isShown(id)) return; // cancelled
  const row = (rel, v) => h("div.row.save", {},
    h("span.path", {}, v.from === "current" ? "Last backup" : `Until ${when(v.from)}`, v.original && h("span.dim", {}, " · as it came from RomM")),
    h("button", {
      onclick: () => runJob("Restoring", "restore", { mode, load, root, drive, game: game.id, rel, version: v },
        () => h("p", {}, "The saved version is back on the drive. The one it replaced is in the backup.")),
    }, "Restore"));
  const found = files.filter((f) => f.versions.length);
  dialog(title, [
    found.length === 0 ? h("p", {}, "The backup has no other version of this game than the one on the drive.")
      : h("p.dim", {}, "These versions differ from what is on the drive now. The date is when a newer version replaced it. What is on the drive now goes to the backup first, so you can always change back."),
    found.map((f) => [h("h3", {}, f.rel.split("/").pop()), f.versions.map((v) => row(f.rel, v))]),
  ], [closeButton()]);
}

// ---------------------------------------------------------------- drive tools

const ejectButton = (root = state.root) => h("button", { onclick: () => eject(root) }, "Eject drive");

async function eject(root) {
  dialog("Ejecting", [h("p", {}, "Finishing up…")], [], { locked: true });
  state.jobs++;
  try {
    await invoke("eject", { root });
  } catch (e) {
    return showError("The drive was not ejected", e);
  } finally {
    state.jobs--;
  }
  state.ejected = volumesOf(state.drives).find((v) => v.root === root)?.key ?? "";
  if (state.root === root) {
    dropPreview();
    choose({ root: "", key: "" });
  }
  dialog("Ejected", [h("p", {}, "You can unplug the drive now.")], [closeButton()]);
  await loadDrives();
  await loadPreview(true);
}

function toolsDialog() {
  const row = (title, text, button) => h("div.row", {}, h("div.path", {}, h("b", {}, title), h("div.dim", {}, text)), button);
  dialog("Drive tools", [
    row("Copy files to the drive", state.mode === "pi1541"
      ? "Set up a new card from the files of a working one, or restore a backup. Existing files stay as they are."
      : "Restore a backup. Existing files stay as they are.",
      h("button", { disabled: !state.root, onclick: copyDialog }, "Copy files…")),
    h("h3", {}, "Drives"),
    state.drives.length === 0 && h("p.dim", {}, "No USB stick or memory card found."),
    state.drives.map((d) => row(d.drive.name,
      [diskSize(d.drive.size), ...d.volumes.map((v) => `${v.volume.root} ${v.volume.label} ${v.volume.fs}`.trim())].join(" · "),
      [d.volumes.some((v) => v.volume.root) && ejectButton(d.volumes.find((v) => v.volume.root).volume.root),
        h("button", { onclick: () => formatDialog(d) }, "Format…")])),
    h("h3", {}, "Problems"),
    row("Log", "What the last sync or other job did. Add it when you report a problem. It has the names of your games.",
      h("button", { onclick: () => invoke("open_log").catch((e) => showError("Log", e)) }, "Open log")),
  ], [closeButton()]);
}

async function copyDialog() {
  const { root } = state, drive = selectedDrive();
  const from = await invoke("pick_folder", { title: "Folder to copy from" }).catch((e) => showError("Copy files", e));
  if (!from) return;
  dialog("Copy files to the drive", [
    h("p", {}, "Copy everything in ", h("b", {}, from), " to ", h("b", {}, root), "?"),
    h("p.dim", {}, "Files that are already on the drive are not replaced. To restore a backup, choose the folder named “current”."),
  ], [closeButton("Cancel"), h("button.primary", {
    onclick: () => runJob("Copying", "copy_to_drive", { from, root, drive }, (n) => h("p", {}, `Copied ${plural(n, "file")}.`)),
  }, "Copy")]);
}

async function formatDialog(d) {
  const { drive, confirm } = d;
  const id = dialog("Format", [h("p", {}, "Checking the drive…")], [closeButton("Cancel")]);
  let notes;
  try {
    notes = await invoke("check_format", { drive });
  } catch (e) {
    return isShown(id) && showError("This drive is not formatted", e);
  }
  if (!isShown(id)) return; // cancelled
  const input = h("input", { type: "text", autocomplete: "off", spellcheck: false, oninput: () => (go.disabled = input.value.trim() !== confirm) });
  const go = h("button.danger", {
    disabled: true,
    onclick: () => runJob("Formatting", "format_drive", { mode: state.mode, drive, typed: input.value },
      () => delete state.used[state.mode] && h("p", {}, "The drive is now FAT32. If it does not show up, unplug it and plug it in again.")),
  }, "Erase and format");
  dialog(`Format ${drive.name}?`, [
    h("div.note.bad", {}, `This permanently erases everything on ${drive.name} (${diskSize(drive.size)}).`),
    notes.map((n) => h("p", {}, n)),
    h("p.dim", {}, "It gets one FAT32 partition of at most 32 GB. Your system may ask for an administrator password."),
    h("label.stack", {}, `Type ${confirm} to continue`, input),
  ], [closeButton("Cancel"), go]);
  input.focus();
}

// ---------------------------------------------------------------- settings

function settingsDialog() {
  const server = h("input", { type: "text", value: state.settings.server, placeholder: "https://romm.example.org", spellcheck: false });
  const token = h("input", { type: "password", autocomplete: "off", placeholder: state.hasToken ? "Saved. Paste a new one to replace it" : "Paste a client API token" });
  const message = h("div");
  const say = (text, bad) => message.replaceChildren(h(bad ? "div.note.bad" : "div.note", {}, text));
  const draft = structuredClone(state.settings);
  const testkit = h("input", { type: "checkbox", checked: draft.testkit });
  const option = (key) => h("input", { type: "checkbox", checked: draft[key], "data-setting": key, onchange: (e) => (draft[key] = e.target.checked) });
  const theme = h("select", { "data-setting": "theme", onchange: () => showTheme((draft.theme = theme.value)) },
    h("option", { value: "system" }, "Same as the system"), h("option", { value: "light" }, "Light"), h("option", { value: "dark" }, "Dark"));
  theme.value = draft.theme;
  const backupRow = (mode) => {
    const path = h("span.path", {});
    const clear = h("button", { onclick: () => show(null) }, "Clear");
    const show = (value) => {
      draft[mode].backup = value;
      path.textContent = value ?? "Not set: saved games are not backed up";
      path.classList.toggle("dim", !value);
      clear.hidden = !value;
    };
    show(draft[mode].backup);
    const choose = async () => {
      const f = await invoke("pick_folder", { title: `Backup folder for the ${MODES[mode].name}` }).catch((e) => say(e, true));
      if (f) show(f);
    };
    return h("div.row", {}, h("b", {}, MODES[mode].name), path, h("button", { onclick: choose }, "Choose…"), clear);
  };
  const layoutRow = (mode, game, files, other = "Tapper") => {
    const layout = draft[mode].layout;
    const example = h("div.dim.path");
    const show = () => {
      const place = { never: files[0], always: `${game}/${files[0]}`, several: `${game}/${files[0]}` }[layout.folders];
      const single = { never: other, always: `${other}/${other}`, several: other }[layout.folders] + files[0].slice(-4);
      const letter = (name) => (layout.letters ? `${name[0]}/` : "");
      example.textContent = `Example: ${letter(game)}${place} and ${letter(other)}${single}`;
    };
    const select = h("select", { "aria-label": `Folders on the ${MODES[mode].name}`, "data-layout": mode, onchange: () => { layout.folders = select.value; show(); } },
      h("option", { value: "never" }, "Flat, no game folders"),
      h("option", { value: "always" }, "A folder for every game"),
      h("option", { value: "several" }, "A folder for games with several files"));
    select.value = layout.folders;
    const letters = h("input", { type: "checkbox", checked: layout.letters, "data-letters": mode, onchange: () => { layout.letters = letters.checked; show(); } });
    show();
    return [h("div.row", {}, h("b", {}, MODES[mode].name), select, h("label.row", {}, letters, "Group by first letter")), example];
  };
  const save = async () => {
    const folders = Object.keys(MODES).map((m) => draft[m].backup).filter(Boolean);
    if (new Set(folders).size < folders.length) return say("Two devices have the same backup folder. Choose one for each, or their files get mixed.", true);
    // Not halfway: the new server and its collections belong together.
    locked = go.disabled = cancel.disabled = true;
    try {
      await flushPicks();
      let warning = null;
      if (token.value.trim() || server.value.trim() !== state.settings.server || !state.collections.length) {
        say("Connecting…");
        const r = await invoke("connect", { server: server.value, token: token.value || null });
        state.collections = r.collections;
        state.hasToken = true;
        if (r.server !== state.settings.server) {
          for (const m of Object.keys(MODES)) draft[m].collection = null;
          covers.clear();
        }
        draft.server = r.server;
        warning = r.warning;
      }
      draft.testkit = testkit.checked;
      await invoke("save_settings", { settings: draft });
      state.settings = draft;
      showTheme(draft.theme);
      state.errors = {};
      warning ? showError("Settings", warning) : closeDialog();
      await reload();
    } catch (e) {
      say(String(e), true);
      locked = go.disabled = cancel.disabled = false;
    }
  };
  const go = h("button.primary", { onclick: save }, "Save"), cancel = closeButton("Cancel");
  dialog("Settings", [
    h("div.row", {}, h("label.field", {}, "Theme", theme)),
    h("label.stack", {}, "RomM server", server),
    h("label.stack", {}, "Client API token", token),
    h("p.dim", {}, "Make one in RomM with the scopes ", h("b", {}, "roms.read"), ", ", h("b", {}, "collections.read"), " and ",
      h("b", {}, "roms.user.write"), ". The last one is for saving your picks. ",
      h("button.link", { onclick: () => invoke("open_token_page", { server: server.value }).catch((e) => say(e, true)) }, "Open RomM's token page")),
    h("h3", {}, "Backup folders"),
    h("p.dim", {}, "Before each sync, new and changed files on the drive are copied here, so saved games are kept."),
    Object.keys(MODES).map(backupRow),
    h("h3", {}, "Folder layout"),
    layoutRow("gotek", "Lotus", ["Lotus (Disk 1 of 2).adf"]), layoutRow("pi1541", "Robocop", ["Robocop side A.d64"]),
    layoutRow("everdrive", "Sonic", ["Sonic (W) [!].gen"], "Zoop"),
    h("p.dim", {}, "Games that are already on a drive only move if you tick them in the review."),
    h("h3", {}, "Pi1541 swap lists"),
    h("div.row", {}, h("label.row", {}, option("swap_lists"), "Make a list for games with several disks. Choose it on the Pi1541 to change disks with its buttons")),
    h("h3", {}, "Amiga Test Kit"),
    h("div.row", {}, h("label.row", {}, testkit, "Add this free disk to Gotek sticks. It tests joysticks, memory and more")),
    h("h3", {}, "New versions"),
    h("div.row", {}, h("label.row", {}, option("updates"), `Look for a new version on GitHub at start. This is ${first.version}`)),
    message,
  ], [cancel, go]);
}

// ---------------------------------------------------------------- start

async function reload() {
  await flushPicks();
  if (!state.collections.length) await loadCollections();
  await Promise.all([loadDrives(), loadGames()]);
  await loadPreview(true);
}

$("collection").onchange = async (e) => {
  const { mode } = state;
  state.settings[mode].collection = Number(e.target.value) || null;
  dropPreview();
  await flushPicks();
  saveSettings();
  if (mode !== state.mode) return;
  await loadGames();
  await loadPreview(true);
};
$("drive").onchange = async (e) => {
  const { mode } = state;
  let { value } = e.target;
  if (value === FOLDER) {
    value = await invoke("pick_folder", { title: `Folder to use as the ${MODES[mode].name} drive` }).catch((err) => showError("Folder", err));
    if (mode !== state.mode) return;
    if (value) {
      modeSettings().folder = value;
      saveSettings();
    } else value = state.root;
  }
  const volume = volumesOf(state.drives).find((v) => v.root === value);
  choose({ root: value, key: volume?.key ?? "" });
  dropPreview();
  render();
  loadPreview(true);
};
$("refresh").onclick = async () => { await loadDrives(); await loadPreview(true); };
$("search").oninput = $("filter").onchange = render;
$("sync").onclick = reviewDialog;
$("tools").onclick = toolsDialog;
$("open-settings").onclick = settingsDialog;
document.querySelectorAll(".modes button").forEach((b) => (b.onclick = () => switchMode(b.dataset.mode)));

const first = await invoke("start");
MODES = Object.fromEntries(first.modes.map((m) => [m.id, m]));
Object.assign(state, { notice: first.notice, settings: first.settings, hasToken: first.has_token, mode: first.settings.last_mode });
showTheme(state.settings.theme);
render();
if (state.settings.updates) invoke("check_update").then((v) => { state.update = v; render(); }).catch(() => {}); // offline, perhaps
await reload();
