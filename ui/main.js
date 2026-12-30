import { explain } from "./tags.js";

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const EMULATOR = { gotek: "Gotek", pi1541: "Pi1541", everdrive: "EverDrive" };
/** Devices that can get every game of a platform, not only a collection. */
const LIBRARY = { everdrive: "Whole library" };
const FOLDER = "folder:"; // drive list entry for a folder instead of a drive
const $ = (id) => document.getElementById(id);

const state = {
  settings: null,
  hasToken: false,
  mode: "gotek",
  collections: [],
  games: null, // null while loading
  drives: [],
  root: "", // where the selected drive can be opened
  preview: null,
  open: new Set(),
  explained: new Set(), // ids of the files whose name is explained
  saving: new Map(), // game id -> promise
  error: "",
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

function dialog(title, body, buttons, { locked = false } = {}) {
  const d = $("dialog");
  d.oncancel = (e) => locked && e.preventDefault();
  d.replaceChildren(h("h2", {}, title), h("div.body", {}, body), h("div.buttons", {}, buttons));
  if (!d.open) d.showModal();
  return d;
}
const closeDialog = () => $("dialog").close();
const closeButton = (text = "Close") => h("button", { type: "button", onclick: closeDialog }, text);

function showError(title, error) {
  dialog(title, [h("p", {}, String(error))], [closeButton()]);
}

// ---------------------------------------------------------------- loading

async function loadCollections() {
  if (!state.hasToken || !state.settings.server) return;
  try {
    const r = await invoke("connect", { server: state.settings.server, token: null });
    state.collections = r.collections;
  } catch (e) {
    state.error = String(e);
  }
}

async function loadGames() {
  const request = ++state.request;
  const collection = modeSettings().collection;
  Object.assign(state, { games: null, preview: null });
  state.open.clear();
  render();
  if (!(collection || LIBRARY[state.mode]) || !state.settings.server || !state.hasToken) return;
  try {
    const games = await invoke("load_games", { mode: state.mode, collection });
    if (request !== state.request) return;
    Object.assign(state, { games, error: "" });
  } catch (e) {
    if (request !== state.request) return;
    state.error = String(e);
  }
  render();
  await loadPreview(true);
}

async function loadDrives() {
  const mode = state.mode;
  $("refresh").disabled = true;
  try {
    const drives = await invoke("list_drives", { mode });
    if (mode !== state.mode) return;
    state.drives = drives;
    const roots = drives.flatMap((d) => d.volumes.map((v) => v.volume.root)).filter(Boolean);
    if (!roots.includes(state.root) && state.root !== modeSettings().folder) state.root = "";
    // Select the only drive that is ready. With several, the user must choose.
    const ready = drives.flatMap((d) => d.volumes).filter((v) => !v.problems.length);
    if (!state.root && ready.length === 1) state.root = ready[0].volume.root;
  } catch (e) {
    state.error = String(e);
  } finally {
    $("refresh").disabled = false;
  }
  render();
}

let previews = 0;
async function loadPreview(rescan) {
  const n = ++previews;
  if (!state.root || !state.games) {
    state.preview = null;
    return render();
  }
  try {
    const preview = await invoke("preview", { mode: state.mode, root: state.root, rescan });
    if (n !== previews) return;
    state.preview = preview;
  } catch (e) {
    if (n !== previews) return;
    state.preview = null;
    state.error = String(e);
  }
  render();
}

async function switchMode(mode) {
  if (mode === state.mode) return;
  await flushPicks();
  Object.assign(state, { mode, root: "", preview: null, error: "", drives: [] });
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
  const mode = state.mode;
  const before = state.saving.get(game.id) ?? Promise.resolve();
  const save = before.then(async () => {
    if (game.latest !== save) return; // a newer tick will save everything
    try {
      const saved = await invoke("set_picks", { mode, game: game.id, files });
      if (game.latest === save) Object.assign(game, saved, { saveError: "" });
    } catch (e) {
      game.saveError = String(e);
    }
    if (game.latest === save) state.saving.delete(game.id);
    if (mode === state.mode) await loadPreview(false);
  });
  game.latest = save;
  state.saving.set(game.id, save);
  render();
}

const ticked = (game) => game.files.filter((f) => f.ticked).map((f) => f.id);
const flushPicks = () => Promise.all(state.saving.values());

// ---------------------------------------------------------------- drawing

function selectedVolume() {
  for (const d of state.drives)
    for (const v of d.volumes) if (v.volume.root && v.volume.root === state.root) return { drive: d, view: v };
  return null;
}

function notices() {
  const out = [];
  const add = (text, bad, ...buttons) => out.push(h(bad ? "div.bad" : "div", {}, h("span.grow", {}, text), buttons));
  if (state.error) add(state.error, true, h("button", { onclick: () => { state.error = ""; reload(); } }, "Try again"));
  const broken = state.games?.filter((g) => g.saveError) ?? [];
  if (broken.length) add(`Picks not saved in RomM for ${broken.map((g) => g.title).join(", ")}. ${broken[0].saveError}`, true,
    h("button", { onclick: () => broken.forEach((g) => setPicks(g, g.picked ? ticked(g) : null)) }, "Save again"));
  if (state.update) add(`Version ${state.update} of RomM Floppy Sync is available.`, false,
    h("button", { onclick: () => invoke("open_releases").catch((e) => showError("New version", e)) }, "Download"),
    h("button", { onclick: () => { state.update = null; render(); } }, "Not now"));
  const volume = selectedVolume();
  const format = () => h("button", { onclick: () => formatDialog(volume.drive) }, "Format…");
  volume?.view.problems.forEach((p) => add(p, true, p.includes("needs FAT32") && format()));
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
        f.ticked = e.target.checked;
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
      state.mode !== "everdrive" && state.preview?.backup && game.files.some((f) => kept.has(f.id))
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
    const [mode, id] = key.split(":");
    covers.set(key, "");
    invoke("cover", { mode, game: Number(id) }).then((url) => {
      covers.set(key, url);
      document.querySelectorAll(`[data-cover="${key}"]`).forEach((el) => el.replaceWith(h("img.cover", { src: url, alt: "" })));
    }).catch(() => {}); // the letter stays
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
  if (state.error) return "";
  if (!modeSettings().collection && !LIBRARY[state.mode]) return "Choose the collection to copy.";
  if (!state.games) return "Loading games…";
  return state.games.length ? "No games match." : modeSettings().collection ? "This collection has no games." : "RomM has no games for this platform.";
}

function render() {
  if (!state.settings) return;
  document.documentElement.dataset.mode = state.mode;
  document.querySelectorAll("[data-mode]").forEach((b) => b.setAttribute("aria-checked", String(b.dataset.mode === state.mode)));

  $("collection").replaceChildren(h("option", { value: "" }, LIBRARY[state.mode] ?? "Choose…"),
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
    : !plan ? "Reading the drive…"
    : [`${plural(plan.copy.length, "file")} to copy (${size(plan.copy_size)})`, `${plan.kept.length} already on the drive`,
       plan.moves.length && `${plan.moves.length} in another place`,
       plan.removable.length && `${plan.removable.length} no longer needed`].filter(Boolean).join(" · ");
  $("sync").disabled = !plan || problems() > 0;
  $("tools").disabled = !state.root && !state.drives.length;
}

// ---------------------------------------------------------------- syncing

async function reviewDialog() {
  $("sync").disabled = true;
  await flushPicks();
  await loadPreview(true);
  if (!state.preview || problems()) return;
  const { plan, backup } = state.preview;
  const boxes = plan.removable.map((r) => ({ r, box: h("input", { type: "checkbox", disabled: !backup }) }));
  const moves = plan.moves.map((m) => ({ m, box: h("input", { type: "checkbox" }) }));
  const names = (items) => h("ul.list", {}, items.map((i) => h("li", {}, i)));
  const all = (list) => h("button.link", { onclick: () => list.forEach((b) => (b.box.checked = true)) }, "Select all");
  const go = () => runJob("Syncing", "run_sync",
    { mode: state.mode, root: state.root, delete: boxes.filter((b) => b.box.checked).map((b) => b.r.rel),
      moves: moves.filter((b) => b.box.checked).map((b) => b.m.from) }, syncResult, () => selectedVolume() && [ejectButton()]);
  dialog(`Sync to ${state.root}`, [
    backup ? h("p", {}, state.mode === "everdrive" ? "First, your saves and all files that RomM does not have are backed up to " : "First, new and changed files on the drive are backed up to ", h("b", {}, backup), ".")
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
      h("p.dim", {}, backup ? "Tick what to delete from the drive. It is only deleted if the backup has an identical copy. " : "Deleting needs a backup folder.", backup && all(boxes)),
      h("ul.list", {}, boxes.map(({ r, box }) => h("li", {}, h("label", {}, box, h("span.path", {}, r.rel), h("span.chip", {}, r.why))))),
    ],
    plan.own.length > 0 && [
      h("h3", {}, `Your own files (${plan.own.length})`),
      h("p.dim", {}, "These did not come from RomM and are left alone."), names(plan.own),
    ],
  ], [closeButton("Cancel"), h("button.primary", { onclick: go }, backup ? "Back up and sync" : "Sync without backup")]);
  render();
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
  try {
    const r = await invoke(command, args);
    dialog("Done", [result(r), warnings], [buttons() ?? [], closeButton()].flat());
  } catch (e) {
    dialog("Stopped", [h("div.note.bad", {}, String(e)), warnings], [closeButton()]);
  }
  onJob = () => {};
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
  const { mode, root } = state;
  const title = `Restore a save of ${game.title}`;
  dialog(title, [h("p", {}, "Looking in the backup…")], [closeButton("Cancel")]);
  let files;
  try {
    files = await invoke("history", { mode, root, game: game.id });
  } catch (e) {
    return showError(title, e);
  }
  if (!$("dialog").open) return; // cancelled
  const row = (rel, v) => h("div.row.save", {},
    h("span.path", {}, v.from === "current" ? "Last backup" : `Until ${when(v.from)}`, v.original && h("span.dim", {}, " · as it came from RomM")),
    h("button", {
      onclick: () => runJob("Restoring", "restore", { mode, root, game: game.id, rel, version: v },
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
  try {
    await invoke("eject", { root });
  } catch (e) {
    return showError("The drive was not ejected", e);
  }
  if (state.root === root) state.root = "";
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
  ], [closeButton()]);
}

async function copyDialog() {
  const from = await invoke("pick_folder", { title: "Folder to copy from" }).catch((e) => showError("Copy files", e));
  if (!from) return;
  dialog("Copy files to the drive", [
    h("p", {}, "Copy everything in ", h("b", {}, from), " to ", h("b", {}, state.root), "?"),
    h("p.dim", {}, "Files that are already on the drive are not replaced. To restore a backup, choose the folder named “current”."),
  ], [closeButton("Cancel"), h("button.primary", {
    onclick: () => runJob("Copying", "copy_to_drive", { from, root: state.root }, (n) => h("p", {}, `Copied ${plural(n, "file")}.`)),
  }, "Copy")]);
}

async function formatDialog(d) {
  const { drive, confirm } = d;
  dialog("Format", [h("p", {}, "Checking the drive…")], [closeButton("Cancel")]);
  let notes;
  try {
    notes = await invoke("check_format", { drive });
  } catch (e) {
    return showError("This drive is not formatted", e);
  }
  const input = h("input", { type: "text", autocomplete: "off", spellcheck: false, oninput: () => (go.disabled = input.value.trim() !== confirm) });
  const go = h("button.danger", {
    disabled: true,
    onclick: () => runJob("Formatting", "format_drive", { mode: state.mode, drive, typed: input.value },
      () => h("p", {}, "The drive is now FAT32. If it does not show up, unplug it and plug it in again.")),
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
      const f = await invoke("pick_folder", { title: `Backup folder for the ${EMULATOR[mode]}` }).catch((e) => say(e, true));
      if (f) show(f);
    };
    return h("div.row", {}, h("b", {}, EMULATOR[mode]), path, h("button", { onclick: choose }, "Choose…"), clear);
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
    const select = h("select", { "aria-label": `Folders on the ${EMULATOR[mode]}`, "data-layout": mode, onchange: () => { layout.folders = select.value; show(); } },
      h("option", { value: "never" }, "Flat, no game folders"),
      h("option", { value: "always" }, "A folder for every game"),
      h("option", { value: "several" }, "A folder for games with several files"));
    select.value = layout.folders;
    const letters = h("input", { type: "checkbox", checked: layout.letters, "data-letters": mode, onchange: () => { layout.letters = letters.checked; show(); } });
    show();
    return [h("div.row", {}, h("b", {}, EMULATOR[mode]), select, h("label.row", {}, letters, "Group by first letter")), example];
  };
  const save = async () => {
    go.disabled = true;
    try {
      let warning = null;
      if (token.value.trim() || server.value.trim() !== state.settings.server || !state.collections.length) {
        say("Connecting…");
        const r = await invoke("connect", { server: server.value, token: token.value || null });
        state.collections = r.collections;
        state.hasToken = true;
        if (r.server !== state.settings.server) {
          for (const m of Object.keys(EMULATOR)) draft[m].collection = null;
          covers.clear();
        }
        draft.server = r.server;
        warning = r.warning;
      }
      draft.testkit = testkit.checked;
      await invoke("save_settings", { settings: draft });
      state.settings = draft;
      showTheme(draft.theme);
      state.error = "";
      warning ? showError("Settings", warning) : closeDialog();
      await reload();
    } catch (e) {
      say(String(e), true);
      go.disabled = false;
    }
  };
  const go = h("button.primary", { onclick: save }, "Save");
  dialog("Settings", [
    h("div.row", {}, h("label.field", {}, "Theme", theme)),
    h("label.stack", {}, "RomM server", server),
    h("label.stack", {}, "Client API token", token),
    h("p.dim", {}, "Make one in RomM with the scopes ", h("b", {}, "roms.read"), ", ", h("b", {}, "collections.read"), " and ",
      h("b", {}, "roms.user.write"), ". The last one is for saving your picks. ",
      h("button.link", { onclick: () => invoke("open_token_page", { server: server.value }).catch((e) => say(e, true)) }, "Open RomM's token page")),
    h("h3", {}, "Backup folders"),
    h("p.dim", {}, "Before each sync, new and changed files on the drive are copied here, so saved games are kept."),
    Object.keys(EMULATOR).map(backupRow),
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
  ], [closeButton("Cancel"), go]);
}

// ---------------------------------------------------------------- start

async function reload() {
  if (!state.collections.length) await loadCollections();
  await Promise.all([loadDrives(), loadGames()]);
  await loadPreview(true);
}

$("collection").onchange = async (e) => {
  await flushPicks();
  modeSettings().collection = Number(e.target.value) || null;
  saveSettings();
  loadGames();
};
$("drive").onchange = async (e) => {
  if (e.target.value === FOLDER) {
    const folder = await invoke("pick_folder", { title: `Folder to use as the ${EMULATOR[state.mode]} drive` }).catch((err) => showError("Folder", err));
    if (folder) {
      state.root = modeSettings().folder = folder;
      saveSettings();
    }
  } else state.root = e.target.value;
  state.preview = null;
  state.error = "";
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
Object.assign(state, { settings: first.settings, hasToken: first.has_token, mode: first.settings.last_mode });
showTheme(state.settings.theme);
// Undo an unsaved theme. The event can come late, when another dialog is already open: leave that one alone.
$("dialog").addEventListener("close", () => $("dialog").open || showTheme(state.settings.theme));
render();
if (state.settings.updates) invoke("check_update").then((v) => { state.update = v; render(); }).catch(() => {}); // offline, perhaps
await reload();
