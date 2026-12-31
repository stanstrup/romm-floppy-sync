// A small fake RomM server with invented games, for the interface test and the screenshots.
import http from "node:http";
import { createHash } from "node:crypto";
import { deflateSync, crc32 } from "node:zlib";

const GAMES = {
  1: ["Amiga selected", [
    ["Moss Keeper", ["(1991)(Fernlight)(Disk 1 of 2)[cr QTX]", "(1991)(Fernlight)(Disk 2 of 2)[cr QTX]", "(1991)(Fernlight)(Disk 1 of 2)[cr QTX][b]",
      "(1991)(Fernlight)(Disk 1 of 2)[cr QTX][a]", "(1991)(Fernlight)(Disk 2 of 2)[cr QTX][a]", "(1991)(Fernlight)(DE)(Disk 1 of 2)", "(1991)(Fernlight)(DE)(Disk 2 of 2)",
      "(1991)(Fernlight)(Disk 1 of 2)[cr LNR][t +4 LNR]", "(1991)(Fernlight)(Disk 2 of 2)[cr LNR][t +4 LNR]"], "adf", "#386641"],
    ["Star Courier", ["(1989)(Orbit Nine)", "(1989)(Orbit Nine)[v Byte]", "(1989)(Orbit Nine)[a]", "(1989)(Orbit Nine)(FR)"], "adf", "#1d3557"],
    ["Harbour Tycoon", ["(1992)(Pier 7)(M3)(Disk 1 of 2)", "(1992)(Pier 7)(M3)(Disk 2 of 2)"], "adf", "#8a5a44"],
    ["Rust Runners", ["(1990)(Oxide)[cr PDL]", "(1990)(Oxide)[cr PDL][h Zed]", "(1990)(Oxide)[cr NVA]"], "adf", "#bc4749"],
    ["Glacier Golf", ["(1993)(Polar Bit)"], "adf", "#468faf"],
    ["Kobold Kitchen", ["(1992)(Tin Ladle)", "(1992)(Tin Ladle)[b]"], "adf", "#7b2cbf"],
    ["Panzerwald", ["(1990)(Eichenlaub)(DE)"], "adf", "#5c5c46"],
    ["Signal Lost", ["(1994)(Static)(AGA)(Disk 1 of 2)", "(1994)(Static)(AGA)(Disk 2 of 2)"], "adf", "#22223b"],
  ]],
  2: ["C64 selected", [
    ["Beetle Relay", [" +3 [HLX]"], "d64", "#606c38"],
    ["Cobalt Canyon", ["_1987_[TRI]", "_1987_81"], "d64", "#3a5a9b"],
    ["Disco Submarine", [""], "d64", "#c9184a"],
    ["Marble Post", [" side A", " side B"], "d64", "#6d597a"],
    ["Turnip Wars", ["_v1.2_+6D"], "d64", "#9c6644"],
    ["Zeppelin Zoo", [""], "crt", "#457b9d"],
  ]],
};

// The Mega Drive library, which is not in a collection.
const PLATFORM = { id: 4, slug: "genesis" };
GAMES.library = ["", [
  ["16 Lanterns", [" (Unl) [!]"], "gen", "#b5838d"],
  ["Comet Pilot", [" (W) (REV00) [!]", " (W) (REV01) [!]", " (J) [T+Eng_Ada]"], "gen", "#003049"],
  ["Iron Orchard", [" (UE) [!]", " (J) [!]", " (Beta)"], "gen", "#588157"],
  ["Turbo Tapir (32X)", [" (JU) [!]"], "32x", "#9d0208"],
  ["Velvet Vandals", [" (E) (M3) [c][!]", " (U) [p1][!]"], "gen", "#6a4c93"],
]];

const content = (f) => Buffer.alloc(f.file_size_bytes, `${f.file_name}|`);
const roms = {};
let id = 0;
for (const [c, [, games]] of Object.entries(GAMES))
  roms[c] = games.map(([name, files, ext, color]) => {
    const rom = { id: ++id, name, fs_name: name, color, path_cover_small: `/assets/cover/${id}.png?ts=2026-01-01 10:00:00` };
    rom.files = files.map((v, i) => {
      const e = v.endsWith("_81") ? "d81" : ext;
      const f = { id: id * 100 + i, file_name: `${name}${v.startsWith("(") ? " " : ""}${v.replace("_81", "")}.${e}`, missing_from_fs: false,
        file_size_bytes: { adf: 901120, d64: 174848, d81: 819200, crt: 65616, gen: 524288, "32x": 1048576 }[e] };
      f.sha1_hash = createHash("sha1").update(content(f)).digest("hex");
      return f;
    });
    return rom;
  });
const all = Object.values(roms).flat();

function png(hex) {
  const [w, ht] = [76, 96];
  const rgb = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16));
  const raw = Buffer.alloc((w * 3 + 1) * ht);
  for (let y = 0; y < ht; y++)
    for (let x = 0; x < w; x++) {
      const light = (x - 50) ** 2 + (y - 30) ** 2 < 260 ? 90 : y > 66 + 6 * Math.sin(x / 9) ? -35 : (y >> 3) * -2;
      rgb.forEach((v, i) => (raw[y * (w * 3 + 1) + 1 + x * 3 + i] = Math.max(0, Math.min(255, v + light))));
    }
  const chunk = (type, data) => {
    const body = Buffer.concat([Buffer.from(type), data]);
    const out = Buffer.alloc(body.length + 8);
    out.writeUInt32BE(data.length);
    body.copy(out, 4);
    out.writeUInt32BE(crc32(body), body.length + 4);
    return out;
  };
  const head = Buffer.alloc(13);
  head.writeUInt32BE(w, 0); head.writeUInt32BE(ht, 4); head.set([8, 2], 8);
  return Buffer.concat([Buffer.from("89504e470d0a1a0a", "hex"), chunk("IHDR", head), chunk("IDAT", deflateSync(raw)), chunk("IEND", Buffer.alloc(0))]);
}

const sleep = (ms) => ms && new Promise((r) => setTimeout(r, ms));

export function startMock() {
  const mock = { notes: [], failNotes: false, oldToken: true, content, all, wait: {} }; // wait: milliseconds, by collection id, "library" or "notes"
  const server = http.createServer(async (req, res) => {
    let body = "";
    for await (const part of req) body += part;
    const url = new URL(req.url, "http://x");
    const parts = url.pathname.split("/").slice(1);
    const send = (code, data) => { res.writeHead(code); res.end(Buffer.isBuffer(data) ? data : JSON.stringify(data)); };
    if (parts[0] === "assets") return send(200, png(all.find((r) => r.id === parseInt(parts[2])).color));
    if (parts[0] === "releases") return send(200, [{ tag_name: "v99.1.0" }]);
    if (req.headers.authorization !== "Bearer demo") return send(401, {});
    const [, what, rom, sub, noteId] = parts;
    if (what === "collections") return send(200, Object.entries(GAMES).filter(([i]) => i !== "library").map(([i, [name, g]]) => ({ id: +i, name, rom_count: g.length })));
    if (what === "platforms") return mock.oldToken ? send(403, {}) : send(200, [PLATFORM]);
    if (what === "roms" && !rom) {
      const ids = url.searchParams.getAll("platform_ids");
      if (url.searchParams.get("platforms_logic") === "none")
        return send(200, { items: ids.length ? [] : [{ ...roms.library[0], platform_id: PLATFORM.id, platform_slug: PLATFORM.slug }], total: 0 });
      const which = ids.includes("4") ? "library" : url.searchParams.get("collection_id");
      await sleep(mock.wait[which]);
      const items = roms[which];
      return send(200, { items: items.slice(+url.searchParams.get("offset")), total: items.length });
    }
    if (sub === "content") return send(200, content(all.flatMap((r) => r.files).find((f) => f.id === +url.searchParams.get("file_ids"))));
    if (sub === "notes") {
      if (req.method === "GET") return send(200, mock.notes.filter((n) => n.rom === +rom));
      await sleep(mock.wait.notes);
      if (mock.failNotes) return send(403, {});
      if (req.method === "POST") mock.notes.push({ rom: +rom, id: Date.now(), ...JSON.parse(body) });
      if (req.method === "PUT") Object.assign(mock.notes.find((n) => n.id === +noteId), JSON.parse(body));
      if (req.method === "DELETE") mock.notes = mock.notes.filter((n) => n.id !== +noteId);
      return send(200, {});
    }
    send(404, {});
  });
  return new Promise((done) => server.listen(0, "127.0.0.1", () => done(Object.assign(mock, { server, url: `http://127.0.0.1:${server.address().port}` }))));
}
