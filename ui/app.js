// q-share UI: File Explorer style (Large icons) plus a Properties window.
// Plain JS, no framework. All logic lives in Rust.
"use strict";

const tauri = window.__TAURI__;
const invoke = tauri ? tauri.core.invoke : async () => { throw new Error("Not running inside q-share."); };
const listen = tauri ? tauri.event.listen : async () => {};
const $ = (id) => document.getElementById(id);

// ---------- shared helpers ----------

function esc(s) {
  return String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
}

const ICONS = {
  video: '<svg viewBox="0 0 16 16"><rect x="2" y="3.5" width="12" height="9" rx="1"/><path d="M6.5 6v4l3.5-2z"/></svg>',
  folder: '<svg class="folder" viewBox="0 0 16 16"><path d="M1.5 4.5v8h13v-7h-6.5l-1.5-1.5h-5z"/></svg>',
  chevron: '<svg class="sep" viewBox="0 0 16 16"><path d="M6 4l4 4-4 4"/></svg>',
  pc: '<svg viewBox="0 0 16 16"><rect x="2" y="3" width="12" height="8" rx="1"/><path d="M6 13.5h4M8 11v2.5"/></svg>',
  openFolder: '<svg viewBox="0 0 16 16"><path d="M1.5 12.5v-8h4.5l1.5 1.5h5v2M1.5 12.5l2-4.5h11l-2 4.5z"/></svg>',
  copy: '<svg viewBox="0 0 16 16"><rect x="5" y="5" width="8.5" height="9" rx="1"/><path d="M3 10.5v-8h7"/></svg>',
  info: '<svg viewBox="0 0 16 16"><circle cx="8" cy="8" r="6"/><path d="M8 7v4.5M8 4.6v.1"/></svg>',
  check: '<svg viewBox="0 0 16 16"><path d="M3 8.5l3 3 7-7"/></svg>',
  dot: '<svg viewBox="0 0 16 16"><circle cx="8" cy="8" r="2.5" style="fill:currentColor"/></svg>',
};

const CODECS = { h264: "H.264", hevc: "HEVC (H.265)", av1: "AV1", vp9: "VP9", vp8: "VP8", aac: "AAC", opus: "Opus", mp3: "MP3", mpeg4: "MPEG-4" };
const codecName = (c) => (c ? CODECS[c] || c.toUpperCase() : "");
const extOf = (name) => (name.includes(".") ? name.split(".").pop().toUpperCase() : "");
const typeOf = (name) => (extOf(name) ? `${extOf(name)} File` : "File");

function sizeShort(b) {
  if (b == null) return "";
  const u = ["bytes", "KB", "MB", "GB", "TB"];
  let i = 0, v = b;
  while (v >= 1024 && i < u.length - 1) { v /= 1024; i++; }
  if (i === 0) return `${v} bytes`;
  return `${v >= 100 ? Math.round(v) : v >= 10 ? v.toFixed(1) : v.toFixed(2)} ${u[i]}`;
}

const dateLong = new Intl.DateTimeFormat(undefined, { dateStyle: "full", timeStyle: "medium" });
const fmtDateLong = (ms) => (ms ? dateLong.format(new Date(ms)) : "");

function fmtDuration(s) {
  if (s == null) return "";
  const t = Math.round(s);
  const h = Math.floor(t / 3600), m = Math.floor((t % 3600) / 60), sec = t % 60;
  return `${String(h).padStart(2, "0")}:${String(m).padStart(2, "0")}:${String(sec).padStart(2, "0")}`;
}

function errorText(e) {
  return `Error: ${e && e.message ? e.message : e}`;
}

async function copyText(text) {
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    const ta = document.createElement("textarea");
    ta.value = text;
    document.body.appendChild(ta);
    ta.select();
    document.execCommand("copy");
    ta.remove();
  }
}

// ---------- context menu (shared) ----------

const menuEl = $("menu");
let menuClose = null;

function openMenu(items, x, y) {
  closeMenu();
  menuEl.innerHTML = items
    .map((it, i) =>
      it === "-"
        ? "<hr>"
        : `<button class="mi${it.bold ? " bold" : ""}" data-i="${i}" type="button" role="menuitem">` +
          `<span class="ico">${it.icon || ""}</span><span>${esc(it.label)}</span>` +
          (it.key ? `<span class="key">${esc(it.key)}</span>` : "") +
          "</button>"
    )
    .join("");
  menuEl.hidden = false;
  const r = menuEl.getBoundingClientRect();
  const left = Math.min(x, window.innerWidth - r.width - 4);
  const top = y + r.height > window.innerHeight - 4 ? Math.max(4, y - r.height) : y;
  menuEl.style.left = `${Math.max(4, left)}px`;
  menuEl.style.top = `${top}px`;

  const onClick = (e) => {
    const b = e.target.closest(".mi");
    if (b && menuEl.contains(b)) {
      const it = items[Number(b.dataset.i)];
      closeMenu();
      it.run();
    } else if (!menuEl.contains(e.target)) {
      closeMenu();
    }
  };
  const onKey = (e) => {
    const btns = [...menuEl.querySelectorAll(".mi")];
    let i = btns.findIndex((b) => b.classList.contains("focus"));
    if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); closeMenu(); return; }
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault(); e.stopPropagation();
      btns[i]?.classList.remove("focus");
      i = e.key === "ArrowDown" ? (i + 1) % btns.length : (i - 1 + btns.length) % btns.length;
      btns[i].classList.add("focus");
    } else if (e.key === "Enter" && i >= 0) {
      e.preventDefault(); e.stopPropagation();
      btns[i].click();
    }
  };
  setTimeout(() => {
    document.addEventListener("mousedown", onClick, true);
    document.addEventListener("keydown", onKey, true);
    window.addEventListener("blur", closeMenu);
  });
  menuClose = () => {
    document.removeEventListener("mousedown", onClick, true);
    document.removeEventListener("keydown", onKey, true);
    window.removeEventListener("blur", closeMenu);
  };
}

function closeMenu() {
  menuEl.hidden = true;
  if (menuClose) { menuClose(); menuClose = null; }
}

// =====================================================================
// Main window: icon rail, clip grid, settings page
// =====================================================================

const TILE_W = 188;   // tile 184 + 4 gap
const TILE_H = 148;   // tile 144 + 4 gap
const PAD = 12;
const OVERSCAN_ROWS = 2;

const rows = new Map();     // id -> clip row
let view = [];              // ids after search and sort
let folders = [];
let startupErrors = [];
let thumbnails = true;
let query = "";
let sort = { key: "mtime", dir: -1 };
let selectedId = null;
let cols = 1;
let page = "clips";

const content = $("content");
const grid = $("grid");
const searchEl = $("search");

const SORTS = [
  { key: "name", label: "Name", val: (r) => r.name.toLowerCase(), dir: 1 },
  { key: "mtime", label: "Date modified", val: (r) => r.mtime, dir: -1 },
  { key: "type", label: "Type", val: (r) => extOf(r.name), dir: 1 },
  { key: "size", label: "Size", val: (r) => r.size, dir: -1 },
  { key: "duration", label: "Length", val: (r) => r.duration ?? -1, dir: -1 },
];

const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });

function rebuildView() {
  const tokens = query.toLowerCase().split(/\s+/).filter(Boolean);
  const s = SORTS.find((x) => x.key === sort.key);
  const list = [];
  for (const r of rows.values()) {
    if (tokens.length) {
      const hay = `${r.name} ${r.game || ""}`.toLowerCase();
      if (!tokens.every((t) => hay.includes(t))) continue;
    }
    list.push(r);
  }
  list.sort((a, b) => {
    const va = s.val(a), vb = s.val(b);
    const c = (typeof va === "string" ? collator.compare(va, vb) : va - vb) * sort.dir;
    return c || collator.compare(a.name, b.name);
  });
  view = list.map((r) => r.id);
  if (selectedId != null && !view.includes(selectedId)) selectedId = null;
  layout();
  renderEmpty();
  renderNote();
}

// ---------- virtual grid ----------

const rendered = new Map(); // id -> { el, key }
let lastVisible = "";
let visibleTimer = 0;

function layout() {
  cols = Math.max(1, Math.floor((content.clientWidth - PAD * 2) / TILE_W));
  const nRows = Math.ceil(view.length / cols);
  grid.style.height = `${nRows * TILE_H + PAD * 2}px`;
  renderTiles(true);
}

function tileKey(r) {
  return [r.name, r.thumb, r.state, r.mtime].join("|");
}

function tileHtml(r) {
  const pic = thumbnails && r.thumb
    ? `<img src="http://thumb.localhost/${r.id}?v=${r.mtime}" alt="" draggable="false" loading="lazy">`
    : ICONS.video;
  return `<div class="pic">${pic}</div><div class="name">${esc(r.name)}</div>`;
}

function renderTiles(force) {
  const top = content.scrollTop;
  const h = content.clientHeight;
  const firstRow = Math.max(0, Math.floor((top - PAD) / TILE_H) - OVERSCAN_ROWS);
  const lastRow = Math.ceil((top + h - PAD) / TILE_H) + OVERSCAN_ROWS;
  const first = firstRow * cols;
  const last = Math.min(view.length, lastRow * cols);

  const want = new Set(view.slice(first, last));
  for (const [id, item] of rendered) {
    if (!want.has(id) || (force && !rows.has(id))) { item.el.remove(); rendered.delete(id); }
  }
  for (let i = first; i < last; i++) {
    const id = view[i];
    const r = rows.get(id);
    if (!r) continue;
    let item = rendered.get(id);
    const key = tileKey(r);
    if (!item) {
      const el = document.createElement("div");
      el.className = "tile";
      el.dataset.id = id;
      el.innerHTML = tileHtml(r);
      grid.appendChild(el);
      item = { el, key };
      rendered.set(id, item);
    } else if (item.key !== key) {
      item.el.innerHTML = tileHtml(r);
      item.key = key;
    }
    item.el.style.left = `${PAD + (i % cols) * TILE_W}px`;
    item.el.style.top = `${PAD + Math.floor(i / cols) * TILE_H}px`;
    item.el.classList.toggle("sel", id === selectedId);
    item.el.classList.toggle("err", r.state === "error");
    item.el.title = r.state === "error" ? `${r.name}\nError: ${r.error || "unreadable"}` : r.name;
  }

  // Tell the prober which tiles are on screen.
  const vFirst = Math.max(0, Math.floor((top - PAD) / TILE_H)) * cols;
  const vLast = Math.min(view.length, Math.ceil((top + h - PAD) / TILE_H) * cols);
  const visible = view.slice(vFirst, vLast);
  const vk = visible.join(",");
  if (vk !== lastVisible) {
    lastVisible = vk;
    clearTimeout(visibleTimer);
    visibleTimer = setTimeout(() => invoke("set_visible", { ids: visible }).catch(() => {}), 120);
  }
}

let rafPending = false;
content.addEventListener("scroll", () => {
  closeMenu();
  if (rafPending) return;
  rafPending = true;
  requestAnimationFrame(() => { rafPending = false; renderTiles(false); });
});
new ResizeObserver(() => { if (page === "clips") layout(); }).observe(content);

// ---------- selection ----------

function select(id, scroll) {
  selectedId = id;
  for (const [rid, item] of rendered) item.el.classList.toggle("sel", rid === id);
  if (scroll) scrollToSelected();
}

function scrollToSelected() {
  const i = view.indexOf(selectedId);
  if (i < 0) return;
  const y = PAD + Math.floor(i / cols) * TILE_H;
  if (y < content.scrollTop) content.scrollTop = y - PAD;
  else if (y + TILE_H > content.scrollTop + content.clientHeight) content.scrollTop = y + TILE_H - content.clientHeight + PAD;
}

function move(delta) {
  if (!view.length) return;
  const i = view.indexOf(selectedId);
  if (i < 0) { select(view[0], true); return; }
  const next = i + delta;
  if (next < 0 || next >= view.length) {
    if (Math.abs(delta) > cols) select(view[next < 0 ? 0 : view.length - 1], true);
    return;
  }
  select(view[next], true);
}

grid.addEventListener("mousedown", (e) => {
  const tile = e.target.closest(".tile");
  if (e.button === 0 || e.button === 2) select(tile ? Number(tile.dataset.id) : null, false);
  content.focus({ preventScroll: true });
});

content.addEventListener("mousedown", (e) => {
  if (e.target === content || e.target === grid) select(null, false);
});

content.addEventListener("contextmenu", (e) => {
  e.preventDefault();
  const tile = e.target.closest(".tile");
  if (tile) clipMenu(Number(tile.dataset.id), e.clientX, e.clientY);
  else viewMenu(e.clientX, e.clientY);
});

// ---------- menus ----------

function clipMenu(id, x, y) {
  if (!rows.get(id)) return;
  openMenu(
    [
      { label: "Open file location", icon: ICONS.openFolder, run: () => invoke("reveal", { id }).catch(showError) },
      { label: "Copy as path", icon: ICONS.copy, key: "Ctrl+Shift+C", run: () => copyPath(id) },
      "-",
      { label: "Properties", icon: ICONS.info, key: "Alt+Enter", run: () => openProperties(id) },
    ],
    x,
    y
  );
}

function viewMenu(x, y) {
  const items = SORTS.map((s) => ({
    label: `Sort by ${s.label.toLowerCase()}`,
    icon: sort.key === s.key ? ICONS.dot : "",
    run: () => setSort(s.key, s.dir),
  }));
  items.push("-");
  items.push({ label: "Ascending", icon: sort.dir > 0 ? ICONS.check : "", run: () => setSort(sort.key, 1) });
  items.push({ label: "Descending", icon: sort.dir < 0 ? ICONS.check : "", run: () => setSort(sort.key, -1) });
  items.push("-");
  items.push({ label: "Refresh", key: "F5", run: refresh });
  openMenu(items, x, y);
}

function setSort(key, dir) {
  sort = { key, dir };
  rebuildView();
  if (selectedId != null) scrollToSelected();
}

function refresh() {
  invoke("rescan").catch(showError);
}

function copyPath(id) {
  const r = rows.get(id);
  if (r) copyText(`"${r.path}"`).then(() => flash("Path copied"));
}

function openProperties(id) {
  invoke("open_properties", { id }).catch(showError);
}

// ---------- empty text and the bottom note ----------

function renderEmpty() {
  const el = $("empty");
  let text = "";
  const folderError = folders.find((f) => f.error);
  if (!folders.length) text = "No clip folder yet. Open Settings to add one.";
  else if (folderError && !rows.size) text = `Error: ${folderError.error}`;
  else if (!view.length) text = query ? "No items match your search." : "This folder is empty.";
  el.textContent = text;
  el.hidden = !text;
}

let noteText = "";
let noteTimer = 0;

function renderNote() {
  const el = $("note");
  const problems = [...startupErrors, ...folders.filter((f) => f.error).map((f) => f.error)];
  const text = noteText || (problems.length ? `Error: ${problems[0]}` : "");
  el.textContent = text;
  el.hidden = !text || page !== "clips";
}

function flash(text, ms = 2500) {
  noteText = text;
  renderNote();
  clearTimeout(noteTimer);
  noteTimer = setTimeout(() => { noteText = ""; renderNote(); }, ms);
}

function showError(e) {
  flash(errorText(e), 8000);
}

// ---------- rail and pages ----------

function showPage(p) {
  page = p;
  $("page-clips").hidden = p !== "clips";
  $("page-settings").hidden = p !== "settings";
  $("nav-clips").classList.toggle("sel", p === "clips");
  $("nav-settings").classList.toggle("sel", p === "settings");
  closeMenu();
  if (p === "clips") { layout(); content.focus({ preventScroll: true }); renderNote(); }
  if (p === "settings") loadSettings();
}

function openSearch() {
  showPage("clips");
  $("searchbar").hidden = false;
  $("nav-search").classList.add("sel");
  searchEl.focus();
  searchEl.select();
  layout();
}

function closeSearch() {
  searchEl.value = "";
  $("searchbar").hidden = true;
  $("nav-search").classList.remove("sel");
  if (query) setQuery("");
  else layout();
  content.focus({ preventScroll: true });
}

$("nav-clips").addEventListener("click", () => showPage("clips"));
$("nav-settings").addEventListener("click", () => showPage("settings"));
$("nav-search").addEventListener("click", () => ($("searchbar").hidden ? openSearch() : closeSearch()));

let searchTimer = 0;
function setQuery(q) {
  query = q.trim();
  content.scrollTop = 0;
  rebuildView();
}
searchEl.addEventListener("input", () => {
  clearTimeout(searchTimer);
  searchTimer = setTimeout(() => setQuery(searchEl.value), 80);
});

// ---------- settings page ----------

const form = $("settings-form");

function formData() {
  const f = form.elements;
  return {
    lan_url: f.lan_url.value.trim(),
    public_url: f.public_url.value.trim(),
    username: f.username.value.trim(),
    password: f.password.value,
    has_password: false,
    folder: f.folder.value.trim(),
    server_path: f.server_path.value.trim(),
    expiry_days: Number(f.expiry_days.value),
    link_format: f.link_format.value,
    thumbnails: f.thumbnails.checked,
    ffmpeg: f.ffmpeg.value.trim(),
    ffprobe: f.ffprobe.value.trim(),
  };
}

async function loadSettings() {
  for (const id of ["test-result", "detect-result", "save-result"]) $(id).textContent = "";
  try {
    const s = await invoke("get_settings");
    const f = form.elements;
    for (const k of ["lan_url", "public_url", "username", "folder", "server_path", "ffmpeg", "ffprobe"]) f[k].value = s[k] || "";
    f.password.value = "";
    f.password.placeholder = s.has_password ? "Saved (type to change)" : "";
    f.expiry_days.value = String(s.expiry_days);
    f.link_format.value = s.link_format;
    f.thumbnails.checked = s.thumbnails;
  } catch (e) {
    $("save-result").textContent = errorText(e);
  }
}

async function runAction(button, resultId, fn) {
  const btn = $(button);
  const out = $(resultId);
  btn.disabled = true;
  out.textContent = "Working…";
  try {
    out.textContent = await fn();
  } catch (e) {
    out.textContent = errorText(e);
  } finally {
    btn.disabled = false;
  }
}

$("btn-test").addEventListener("click", () => runAction("btn-test", "test-result", () => invoke("test_connection", { form: formData() })));

$("btn-detect").addEventListener("click", () =>
  runAction("btn-detect", "detect-result", async () => {
    const path = await invoke("detect_folder", { form: formData() });
    form.elements.server_path.value = path;
    return `Found: ${path}`;
  })
);

form.addEventListener("submit", (e) => {
  e.preventDefault();
  runAction("btn-save", "save-result", async () => {
    await invoke("save_settings", { form: formData() });
    return "Saved. Restarting…";
  });
});

// ---------- keyboard ----------

function onMainKey(e) {
  const k = e.key;
  if (e.ctrlKey && !e.shiftKey && k.toLowerCase() === "f") { e.preventDefault(); openSearch(); return; }
  if (page !== "clips") return;
  const inSearch = document.activeElement === searchEl;
  if (k === "F5") { e.preventDefault(); refresh(); return; }
  if (e.altKey && k === "Enter") { e.preventDefault(); if (selectedId != null) openProperties(selectedId); return; }
  if (e.ctrlKey && e.shiftKey && k.toLowerCase() === "c" && selectedId != null) { e.preventDefault(); copyPath(selectedId); return; }
  if ((k === "ContextMenu" || (e.shiftKey && k === "F10")) && selectedId != null) {
    e.preventDefault();
    const el = rendered.get(selectedId)?.el;
    const r = el ? el.getBoundingClientRect() : content.getBoundingClientRect();
    clipMenu(selectedId, r.left + 40, r.top + 40);
    return;
  }
  if (inSearch) {
    if (k === "Escape") { e.preventDefault(); closeSearch(); }
    else if (k === "ArrowDown" || k === "Enter") { e.preventDefault(); content.focus(); if (selectedId == null) move(0); }
    return;
  }
  if (e.ctrlKey || e.altKey || e.metaKey) return;
  const pageStep = cols * Math.max(1, Math.floor(content.clientHeight / TILE_H));
  const moves = { ArrowRight: 1, ArrowLeft: -1, ArrowDown: cols, ArrowUp: -cols, PageDown: pageStep, PageUp: -pageStep };
  if (k in moves) { e.preventDefault(); move(moves[k]); return; }
  if (k === "Home" || k === "End") { e.preventDefault(); if (view.length) select(view[k === "Home" ? 0 : view.length - 1], true); return; }
  if (k === "Escape" && !$("searchbar").hidden) closeSearch();
}

// ---------- startup ----------

let rebuildPending = false;
function scheduleRebuild() {
  if (rebuildPending) return;
  rebuildPending = true;
  requestAnimationFrame(() => { rebuildPending = false; rebuildView(); });
}

async function mainWindow() {
  $("app").hidden = false;
  document.addEventListener("keydown", onMainKey);
  await listen("clips", (e) => {
    for (const r of e.payload.upsert) rows.set(r.id, r);
    for (const id of e.payload.removed) rows.delete(id);
    scheduleRebuild();
  });
  await listen("folder", (e) => {
    if (folders[e.payload.index]) folders[e.payload.index].error = e.payload.error;
    renderEmpty();
    renderNote();
  });
  const boot = await invoke("bootstrap");
  folders = boot.folders;
  startupErrors = boot.errors;
  thumbnails = boot.thumbnails;
  for (const r of boot.rows) rows.set(r.id, r);
  rebuildView();
  if (!folders.length) showPage("settings");
  else content.focus();
}

// =====================================================================
// Properties window (index.html?props=<id>)
// =====================================================================

let propsTab = "general";
let propsData = null;

function renderProps() {
  const body = $("props-body");
  if (!propsData) { body.innerHTML = ""; return; }
  if (propsData.error) { body.innerHTML = `<p class="p-error">${esc(propsData.error)}</p>`; return; }
  const { row: r, created, accessed } = propsData;
  const folder = r.path.slice(0, Math.max(0, r.path.lastIndexOf("\\")));
  const ext = extOf(r.name);

  if (propsTab === "general") {
    const pic = r.thumb ? `<img src="http://thumb.localhost/${r.id}?v=${r.mtime}" alt="">` : ICONS.video;
    body.innerHTML =
      `<div class="p-head"><div class="pic">${pic}</div><input value="${esc(r.name)}" readonly aria-label="Name"></div>` +
      '<hr class="p-sep">' +
      `<dl class="p-rows"><dt>Type of file:</dt><dd>${esc(typeOf(r.name))}${ext ? ` (.${esc(ext.toLowerCase())})` : ""}</dd></dl>` +
      '<hr class="p-sep">' +
      `<dl class="p-rows"><dt>Location:</dt><dd>${esc(folder)}</dd>` +
      `<dt>Size:</dt><dd>${esc(sizeShort(r.size))} (${r.size.toLocaleString()} bytes)</dd></dl>` +
      '<hr class="p-sep">' +
      `<dl class="p-rows"><dt>Created:</dt><dd>${esc(fmtDateLong(created))}</dd>` +
      `<dt>Modified:</dt><dd>${esc(fmtDateLong(r.mtime))}</dd>` +
      `<dt>Accessed:</dt><dd>${esc(fmtDateLong(accessed))}</dd></dl>`;
    return;
  }

  const audio = r.audio_codecs ? r.audio_codecs.split(",") : [];
  const groups = [
    ["Video", [
      ["Length", fmtDuration(r.duration)],
      ["Frame width", r.width ?? ""],
      ["Frame height", r.height ?? ""],
      ["Frame rate", r.fps ? `${Math.round(r.fps * 100) / 100} frames/second` : ""],
      ["Total bitrate", r.bit_rate ? `${Math.round(r.bit_rate / 1000).toLocaleString()} kbps` : ""],
      ["Codec", codecName(r.video_codec)],
      ["Pixel format", r.pix_fmt || ""],
    ]],
    ["Audio", [
      ["Codec", [...new Set(audio)].map(codecName).join(", ")],
      ["Tracks", audio.length ? String(audio.length) : ""],
    ]],
    ["File", [
      ["Name", r.name],
      ["Item type", typeOf(r.name)],
      ["Folder path", folder],
      ["Game", r.game || ""],
      ["Container", r.container || ""],
      ["Date modified", fmtDateLong(r.mtime)],
      ["Size", sizeShort(r.size)],
    ]],
  ];
  const status = r.state === "error" ? `<tr><td colspan="2">Error: ${esc(r.error || "unreadable")}</td></tr>` : "";
  body.innerHTML =
    '<table class="d-table"><thead><tr><th>Property</th><th>Value</th></tr></thead><tbody>' +
    status +
    groups
      .map(([g, items]) =>
        `<tr class="group"><td colspan="2">${esc(g)}</td></tr>` +
        items.map(([k, v]) => `<tr><td>${esc(k)}</td><td>${esc(v)}</td></tr>`).join("")
      )
      .join("") +
    "</tbody></table>";
}

async function showProperties(id) {
  propsData = null;
  renderProps();
  try {
    propsData = await invoke("clip_properties", { id });
  } catch (e) {
    propsData = { error: errorText(e) };
  }
  renderProps();
}
window.showProperties = showProperties;

function closeWindow() {
  if (tauri) tauri.window.getCurrentWindow().close();
  else window.close();
}

function propertiesWindow(id) {
  document.body.classList.add("props-mode");
  $("props").hidden = false;
  for (const t of document.querySelectorAll(".tab")) {
    t.addEventListener("click", () => {
      propsTab = t.dataset.tab;
      document.querySelectorAll(".tab").forEach((x) => x.classList.toggle("sel", x === t));
      renderProps();
    });
  }
  $("props-ok").addEventListener("click", closeWindow);
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" || e.key === "Enter") { e.preventDefault(); closeWindow(); }
  });
  document.addEventListener("contextmenu", (e) => e.preventDefault());
  showProperties(id);
}

// ---------- entry ----------

const propsId = new URLSearchParams(location.search).get("props");
if (propsId != null) {
  propertiesWindow(Number(propsId));
} else {
  document.addEventListener("contextmenu", (e) => { if (!e.target.closest("input")) e.preventDefault(); });
  mainWindow().catch(showError);
}
