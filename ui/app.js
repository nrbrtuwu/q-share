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
  link: '<svg viewBox="0 0 16 16"><path d="M6.5 9.5l3-3M7 4.5l1.2-1.2a2.8 2.8 0 0 1 4 4L11 8.5M9 11.5l-1.2 1.2a2.8 2.8 0 0 1-4-4L5 7.5"/></svg>',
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
  return [r.name, r.thumb, r.state, r.mtime, sharedPaths.has(r.path)].join("|");
}

function tileHtml(r) {
  const pic = thumbnails && r.thumb
    ? `<img src="http://thumb.localhost/${r.id}?v=${r.mtime}" alt="" draggable="false" loading="lazy">`
    : ICONS.video;
  const badge = sharedPaths.has(r.path) ? `<span class="badge" title="Shared">${ICONS.link}</span>` : "";
  return `<div class="pic">${pic}${badge}</div><div class="name">${esc(r.name)}</div>`;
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

let warmTimer = 0;
function select(id, scroll) {
  selectedId = id;
  for (const [rid, item] of rendered) item.el.classList.toggle("sel", rid === id);
  if (scroll) scrollToSelected();
  // Fetch the start and index of the selected clip so it opens instantly.
  clearTimeout(warmTimer);
  if (id != null && page === "clips") {
    warmTimer = setTimeout(() => { if (selectedId === id) invoke("warm_clip", { id }).catch(() => {}); }, 120);
  }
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

grid.addEventListener("dblclick", (e) => {
  const tile = e.target.closest(".tile");
  if (tile) openPlayer(Number(tile.dataset.id));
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
      { label: "Play", icon: ICONS.video, key: "Enter", bold: true, run: () => openPlayer(id) },
      { label: "Share link", icon: ICONS.link, key: "Ctrl+Shift+C", run: () => shareClip(id) },
      "-",
      { label: "Open file location", icon: ICONS.openFolder, run: () => invoke("reveal", { id }).catch(showError) },
      { label: "Copy as path", icon: ICONS.copy, run: () => copyPath(id) },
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
let serverError = null;

function renderNote() {
  const el = $("note");
  const problems = [...startupErrors, ...(serverError ? [serverError] : []), ...folders.filter((f) => f.error).map((f) => f.error)];
  const text = noteText || (problems.length ? `Error: ${problems[0]}` : "");
  el.textContent = text;
  el.hidden = !text || page === "settings";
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
  if (page === "player" && p !== "player") stopPlayer();
  page = p;
  $("page-clips").hidden = p !== "clips";
  $("page-player").hidden = p !== "player";
  $("page-settings").hidden = p !== "settings";
  $("page-shares").hidden = p !== "shares";
  $("nav-clips").classList.toggle("sel", p === "clips" || p === "player");
  $("nav-shares").classList.toggle("sel", p === "shares");
  $("nav-settings").classList.toggle("sel", p === "settings");
  closeMenu();
  renderNote();
  if (p === "clips") { layout(); content.focus({ preventScroll: true }); }
  if (p === "settings") loadSettings();
  if (p === "shares") loadShares();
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
$("nav-shares").addEventListener("click", () => showPage("shares"));

// ---------- sharing ----------

let shares = [];               // history from Rust, newest first
let sharedPaths = new Set();   // clip paths with a link that still works
let sharing = false;

const nowSec = () => Math.floor(Date.now() / 1000);
const isActive = (s) => s.expire === 0 || s.expire > nowSec();

function fmtExpiry(s) {
  if (s.expire === 0) return "Never expires";
  const left = s.expire - nowSec();
  if (left <= 0) return "Expired";
  // Round, so a fresh 7-day link reads "7 days", not "6 days".
  if (left >= 36 * 3600) {
    const days = Math.round(left / 86400);
    return `Expires in ${days} days`;
  }
  const hours = Math.max(1, Math.round(left / 3600));
  return `Expires in ${hours} hour${hours === 1 ? "" : "s"}`;
}

// ---------- share progress panel ----------

const job = { id: null, started: 0, copyStarted: 0 };

function fmtLeft(sec) {
  if (!isFinite(sec) || sec < 0) return "";
  sec = Math.round(sec);
  if (sec < 60) return `about ${Math.max(1, sec)} s left`;
  return `about ${Math.floor(sec / 60)} min ${sec % 60} s left`;
}

function showJob(r) {
  job.id = r.id;
  job.started = performance.now();
  job.copyStarted = 0;
  $("job").hidden = false;
  $("job-title").textContent = `Sharing ${r.name}`;
  $("job-bar").classList.add("indeterminate");
  $("job-fill").style.width = "";
  $("job-sub").textContent = "Creating the link…";
  $("job-cancel").hidden = true;
}

function updateJob(percent, stage) {
  if (job.id == null) return;
  const r = rows.get(job.id);
  const now = performance.now();
  if (!job.copyStarted) job.copyStarted = now;
  $("job-title").textContent = `${stage === "re-encode" ? "Re-encoding" : "Making fast start copy of"} ${r ? r.name : "clip"}`;
  $("job-bar").classList.remove("indeterminate");
  $("job-fill").style.width = `${percent}%`;
  const elapsed = (now - job.copyStarted) / 1000;
  const left = percent >= 3 ? fmtLeft((elapsed * (100 - percent)) / percent) : "estimating time left";
  $("job-sub").textContent = `${percent}% · ${left} · the link is copied when it is ready`;
  $("job-cancel").hidden = false;
}

function hideJob() {
  job.id = null;
  $("job").hidden = true;
}

$("job-cancel").addEventListener("click", () => {
  $("job-sub").textContent = "Cancelling…";
  invoke("cancel_share").catch(() => {});
});

async function shareClip(id) {
  const r = rows.get(id);
  if (!r) return;
  if (sharing) {
    flash("Wait for the current share to finish, or cancel it.");
    return;
  }
  sharing = true;
  showJob(r);
  try {
    const res = await invoke("share_clip", { id });
    const msg = `${res.reused ? "Link copied (already shared)" : "Link copied"} · ${fmtExpiry(res)}`;
    flash(res.warning ? `${msg}. Note: ${res.warning}` : msg, res.warning ? 8000 : 4000);
  } catch (e) {
    if (String(e) === "cancelled") flash("Share cancelled; nothing was copied.");
    else showError(e);
  } finally {
    sharing = false;
    hideJob();
  }
}

async function loadShares() {
  try {
    shares = await invoke("list_shares");
  } catch (e) {
    showError(e);
    return;
  }
  sharedPaths = new Set(shares.filter(isActive).map((s) => s.clip_path));
  renderTiles(true);
  renderShares();
}

function renderShares() {
  if (page !== "shares") return;
  const list = $("share-list");
  $("shares-empty").hidden = shares.length > 0;
  const byPath = new Map([...rows.values()].map((r) => [r.path, r]));
  list.innerHTML = shares
    .map((s) => {
      const r = byPath.get(s.clip_path);
      const pic = r && r.thumb && thumbnails ? `<img src="http://thumb.localhost/${r.id}?v=${r.mtime}" alt="">` : ICONS.video;
      const active = isActive(s);
      const shared = new Date(s.created * 1000).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
      return (
        `<div class="share-row${active ? "" : " expired"}" data-hash="${esc(s.hash)}">` +
        `<div class="pic">${pic}</div>` +
        `<div class="info"><div class="title">${esc(s.clip_name)}</div>` +
        `<div class="sub">Shared ${esc(shared)} · ${esc(fmtExpiry(s))}${r ? "" : " · clip no longer in folder"}</div></div>` +
        (active ? `<button class="cmd" data-act="copy" type="button">${ICONS.copy}<span>Copy link</span></button>` : "") +
        `<button class="cmd danger" data-act="revoke" type="button">${active ? "Revoke" : "Remove"}</button>` +
        "</div>"
      );
    })
    .join("");
}

$("share-list").addEventListener("click", async (e) => {
  const btn = e.target.closest("button[data-act]");
  if (!btn) return;
  const hash = btn.closest(".share-row").dataset.hash;
  if (btn.dataset.act === "copy") {
    invoke("copy_share", { hash }).then(() => flash("Link copied")).catch(showError);
    return;
  }
  // Revoking stops the link for everyone: ask once, inline.
  if (!btn.classList.contains("confirm")) {
    btn.classList.add("confirm");
    btn.textContent = "Click to confirm";
    setTimeout(() => { if (btn.isConnected) { btn.classList.remove("confirm"); renderShares(); } }, 3000);
    return;
  }
  btn.disabled = true;
  try {
    await invoke("revoke_share", { hash });
    flash("Link revoked");
  } catch (err) {
    showError(err);
    renderShares();
  }
});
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
    audio_tracks: [...document.querySelectorAll("#tracks input:checked")].map((c) => Number(c.value)),
    discord_copy: {
      mode: f.copy_mode.value,
      encoder: f.copy_encoder.value,
      preset: f.copy_preset.value,
      video_bitrate_kbps: Number(f.copy_video_kbps.value) || 8000,
      max_height: Number(f.copy_max_height.value),
      max_fps: Number(f.copy_max_fps.value),
      audio_bitrate_kbps: Number(f.copy_audio_kbps.value),
    },
  };
}

// Show only the settings that apply to the chosen Discord copy mode.
function syncCopyFields() {
  const mode = form.elements.copy_mode.value;
  $("reencode-fields").hidden = mode !== "reencode";
  $("audio-kbps-field").hidden = mode === "off";
}
form.elements.copy_mode.addEventListener("change", syncCopyFields);

$("btn-encoders").addEventListener("click", () =>
  runAction("btn-encoders", "encoders-result", async () => {
    const list = await invoke("test_encoders");
    const ok = list.filter(([, works]) => works).map(([n]) => n);
    return ok.length ? `Works on this PC: ${ok.join(", ")}` : "No H.264 encoder works; check ffmpeg.";
  })
);

// Track 1-8 checkboxes in Settings > Playback.
$("tracks").innerHTML = [1, 2, 3, 4, 5, 6, 7, 8]
  .map((n) => `<label class="check"><input type="checkbox" value="${n}"> Track ${n}</label>`)
  .join("");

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
    for (const c of document.querySelectorAll("#tracks input")) c.checked = (s.audio_tracks || []).includes(Number(c.value));
    const dc = s.discord_copy || {};
    f.copy_mode.value = dc.mode || "off";
    f.copy_encoder.value = dc.encoder || "auto";
    f.copy_preset.value = dc.preset || "balanced";
    f.copy_video_kbps.value = String(dc.video_bitrate_kbps || 8000);
    f.copy_max_height.value = String(dc.max_height || 0);
    f.copy_max_fps.value = String(dc.max_fps || 0);
    f.copy_audio_kbps.value = String(dc.audio_bitrate_kbps || 160);
    $("encoders-result").textContent = "";
    syncCopyFields();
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

// ---------- player ----------

const video = $("video");
const seekEl = $("pl-seek");
const volEl = $("pl-vol");
let playingId = null;
let seeking = false;
let keyframes = null; // seconds, ascending; null when unknown (e.g. MKV)

// Nearest keyframe to t within maxDist seconds, or null. Seeking to a keyframe
// shows a frame without decoding a whole group of pictures first.
function snapToKeyframe(t, maxDist) {
  if (!keyframes || !keyframes.length) return null;
  let lo = 0, hi = keyframes.length - 1;
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1;
    if (keyframes[mid] <= t) lo = mid; else hi = mid - 1;
  }
  let best = keyframes[lo];
  if (lo + 1 < keyframes.length && Math.abs(keyframes[lo + 1] - t) < Math.abs(best - t)) best = keyframes[lo + 1];
  return Math.abs(best - t) <= maxDist ? best + 0.001 : null;
}

function fmtClock(s) {
  if (!isFinite(s) || s < 0) s = 0;
  const t = Math.floor(s);
  const h = Math.floor(t / 3600), m = Math.floor((t % 3600) / 60), sec = t % 60;
  return h ? `${h}:${String(m).padStart(2, "0")}:${String(sec).padStart(2, "0")}` : `${m}:${String(sec).padStart(2, "0")}`;
}

function setFill(el, frac) {
  el.style.setProperty("--p", `${Math.max(0, Math.min(1, frac)) * 100}%`);
}

function openPlayer(id) {
  const r = rows.get(id);
  if (!r) return;
  playingId = id;
  selectedId = id;
  showPage("player");
  $("pl-title").textContent = r.name;
  $("pl-error").hidden = true;
  video.hidden = false;
  seekEl.max = r.duration || 0;
  seekEl.value = 0;
  setFill(seekEl, 0);
  $("pl-time").textContent = `0:00 / ${fmtClock(r.duration)}`;
  keyframes = null;
  invoke("keyframes", { id }).then((k) => { if (playingId === id) keyframes = k; }).catch(() => {});
  // Show the thumbnail at once; it stays until the first frame is decoded.
  video.poster = thumbnails && r.thumb ? `http://thumb.localhost/${r.id}?v=${r.mtime}` : "";
  scheduleAudio(id);
  video.src = `http://clip.localhost/${id}?v=${r.mtime}`;
  video.play().catch(() => {});
  video.focus({ preventScroll: true });
}

function stopPlayer() {
  video.pause();
  video.removeAttribute("src");
  video.load();
  mix.pause();
  mix.removeAttribute("src");
  mix.load();
  setAudioMode("native");
  invoke("cancel_audio").catch(() => {});
  playingId = null;
  if (document.body.classList.contains("fullscreen")) setFullscreen(false);
}

function closePlayer() {
  showPage("clips");
  select(selectedId, true);
}

function playerError(reason) {
  const r = rows.get(playingId);
  if (!r) return;
  const audio = r.audio_codecs ? [...new Set(r.audio_codecs.split(","))].map(codecName).join(", ") : "none";
  const el = $("pl-error");
  el.textContent =
    `Error: Can't play this clip. ${reason} ` +
    `Video codec: ${codecName(r.video_codec) || "unknown"}. Audio: ${audio}. File type: ${extOf(r.name) || "unknown"}.`;
  el.hidden = false;
  video.hidden = true;
}

const MEDIA_ERRORS = {
  1: "Loading was stopped.",
  2: "Reading the file failed.",
  3: "Windows could not decode it.",
  4: "This format or codec is not supported on this PC.",
};

video.addEventListener("error", () => {
  if (!playingId || !video.getAttribute("src")) return;
  const e = video.error;
  playerError(`${MEDIA_ERRORS[e?.code] || ""}${e?.message ? ` (${e.message})` : ""}`);
});

video.addEventListener("loadeddata", () => {
  // Audio plays but no picture: the PC has no decoder for this video codec.
  if (video.videoWidth === 0 && rows.get(playingId)?.video_codec) {
    playerError("No video decoder for this codec is installed (HEVC needs the HEVC Video Extensions from the Microsoft Store).");
  }
});

video.addEventListener("loadedmetadata", () => {
  if (isFinite(video.duration)) seekEl.max = video.duration;
});

function syncTime() {
  const d = isFinite(video.duration) ? video.duration : Number(seekEl.max) || 0;
  if (!seeking) {
    seekEl.value = video.currentTime;
    setFill(seekEl, d ? video.currentTime / d : 0);
  }
  $("pl-time").textContent = `${fmtClock(video.currentTime)} / ${fmtClock(d)}`;
}

let rafTime = 0;
function tick() {
  syncTime();
  if (!video.paused) rafTime = requestAnimationFrame(tick);
}
video.addEventListener("play", () => { $("pl-play").classList.add("playing"); cancelAnimationFrame(rafTime); tick(); });
video.addEventListener("pause", () => { $("pl-play").classList.remove("playing"); syncTime(); });
video.addEventListener("seeked", syncTime);
video.addEventListener("timeupdate", () => { if (video.paused) syncTime(); });

function togglePlay() {
  if (video.paused) video.play().catch(() => {});
  else video.pause();
}

// Repeated key presses add up from the pending target, not the old frame.
let pendingTarget = null;
video.addEventListener("seeked", () => { pendingTarget = null; });

function seekBy(seconds, exact) {
  const d = isFinite(video.duration) ? video.duration : Infinity;
  const from = pendingTarget ?? video.currentTime;
  const target = Math.max(0, Math.min(d, from + seconds));
  // Land on a keyframe within 1 s of the target, so the jump shows at once.
  const t = exact ? target : snapToKeyframe(target, 1) ?? target;
  pendingTarget = t;
  video.currentTime = t;
  syncTime();
}

function stepFrame(dir) {
  video.pause();
  const fps = rows.get(playingId)?.fps || 60;
  seekBy(dir / fps, true);
}

seekEl.addEventListener("pointerdown", () => { seeking = true; });
seekEl.addEventListener("input", () => {
  const d = Number(seekEl.max) || 0;
  const v = Number(seekEl.value);
  setFill(seekEl, d ? v / d : 0);
  // While dragging, show the nearest keyframe; the exact spot comes on release.
  video.currentTime = snapToKeyframe(v, Infinity) ?? v;
  $("pl-time").textContent = `${fmtClock(v)} / ${fmtClock(d)}`;
});
seekEl.addEventListener("change", () => {
  seeking = false;
  video.currentTime = Number(seekEl.value);
});
seekEl.addEventListener("pointerup", () => { seeking = false; });

// ---------- audio: native track 1, or a mix of the tracks chosen in Settings ----------

const mix = $("mix");
let audioMode = "native"; // "native" | "mixed" | "silent"
const vol = { volume: 1, muted: false };

// One volume control for whichever element is audible.
function applyVolume() {
  const mixed = audioMode === "mixed";
  video.muted = mixed || audioMode === "silent" || vol.muted;
  video.volume = vol.volume;
  mix.volume = vol.volume;
  mix.muted = !mixed || vol.muted;
  volEl.value = vol.muted ? 0 : vol.volume;
  setFill(volEl, vol.muted ? 0 : vol.volume);
  $("pl-mute").classList.toggle("muted", vol.muted || vol.volume === 0);
}
function saveVolume() {
  try { localStorage.setItem("q-share.volume", JSON.stringify(vol)); } catch { /* storage unavailable */ }
}
function loadVolume() {
  try {
    const v = JSON.parse(localStorage.getItem("q-share.volume") || "null");
    if (v && typeof v.volume === "number") { vol.volume = v.volume; vol.muted = !!v.muted; }
  } catch { /* storage unavailable */ }
  applyVolume();
}
volEl.addEventListener("input", () => {
  vol.volume = Number(volEl.value);
  vol.muted = vol.volume === 0;
  applyVolume();
  saveVolume();
});
function toggleMute() {
  if (vol.muted && vol.volume === 0) vol.volume = 0.5;
  vol.muted = !vol.muted;
  applyVolume();
  saveVolume();
}

function setAudioMode(mode) {
  audioMode = mode;
  applyVolume();
}

// Keep the mixed track on the video's clock.
function syncMix(force) {
  if (audioMode !== "mixed" || !mix.getAttribute("src")) return;
  if (force || Math.abs(mix.currentTime - video.currentTime) > 0.08) mix.currentTime = video.currentTime;
  if (video.paused || video.readyState < 3) { if (!mix.paused) mix.pause(); }
  else if (mix.paused) mix.play().catch(() => {});
}
video.addEventListener("play", () => syncMix(true));
video.addEventListener("pause", () => syncMix(false));
video.addEventListener("seeking", () => { if (audioMode === "mixed") mix.pause(); });
video.addEventListener("seeked", () => syncMix(true));
video.addEventListener("waiting", () => { if (audioMode === "mixed") mix.pause(); });
video.addEventListener("playing", () => syncMix(true));
setInterval(() => { if (playingId != null) syncMix(false); }, 250);

function describeTracks(info) {
  if (info.track_count <= 1) return "";
  if (info.mode === "silent") return `No selected audio tracks (clip has ${info.track_count})`;
  return `Audio tracks ${info.playing.join(", ")} of ${info.track_count}`;
}

// Mixing reads the whole clip over the network, so start it only once the
// video is playing; it would otherwise slow down the first frame.
function scheduleAudio(id) {
  setAudioMode("native");
  mix.pause();
  mix.removeAttribute("src");
  $("pl-audio").textContent = "";
  let started = false;
  const go = () => {
    if (started || playingId !== id) return;
    started = true;
    clearTimeout(timer);
    loadAudio(id);
  };
  const timer = setTimeout(go, 2500);
  video.addEventListener("playing", go, { once: true });
}

function loadAudio(id) {
  setAudioMode("native");
  mix.pause();
  mix.removeAttribute("src");
  $("pl-audio").textContent = "";
  let pending = true;
  invoke("prepare_audio", { id })
    .finally(() => { pending = false; })
    .then((info) => {
      if (playingId !== id) return;
      if (info.mode === "mixed") {
        $("pl-audio").textContent = describeTracks(info);
        mix.src = info.url;
        mix.addEventListener("canplay", () => {
          if (playingId !== id) return;
          setAudioMode("mixed");
          syncMix(true);
        }, { once: true });
      } else {
        setAudioMode(info.mode);
        $("pl-audio").textContent = describeTracks(info);
      }
    })
    .catch((e) => {
      // Keep playing track 1 and say why the mix is missing.
      if (playingId === id && String(e) !== "cancelled") $("pl-audio").textContent = errorText(e);
    });
  // Mixing reads the whole clip over the network; show that it is happening.
  setTimeout(() => {
    if (pending && playingId === id) {
      $("pl-audio").textContent = "Mixing audio tracks… (playing track 1 meanwhile)";
    }
  }, 400);
}

// Full screen uses the real window, with the rail and title hidden.
async function setFullscreen(on) {
  document.body.classList.toggle("fullscreen", on);
  document.body.classList.remove("idle");
  try { if (tauri) await tauri.window.getCurrentWindow().setFullscreen(on); } catch (e) { showError(e); }
}
function toggleFullscreen() {
  setFullscreen(!document.body.classList.contains("fullscreen"));
}

let idleTimer = 0;
document.addEventListener("mousemove", () => {
  if (!document.body.classList.contains("fullscreen")) return;
  document.body.classList.remove("idle");
  clearTimeout(idleTimer);
  idleTimer = setTimeout(() => { if (!video.paused) document.body.classList.add("idle"); }, 2500);
});

$("pl-play").addEventListener("click", togglePlay);
$("pl-mute").addEventListener("click", toggleMute);
$("pl-full").addEventListener("click", toggleFullscreen);
$("pl-back").addEventListener("click", closePlayer);
$("pl-share").addEventListener("click", () => { if (playingId != null) shareClip(playingId); });
video.addEventListener("click", togglePlay);
video.addEventListener("dblclick", toggleFullscreen);
loadVolume();

function nextClip(delta) {
  const i = view.indexOf(playingId);
  const n = i + delta;
  if (i >= 0 && n >= 0 && n < view.length) openPlayer(view[n]);
}

function onPlayerKey(e) {
  const k = e.key;
  if (document.activeElement && document.activeElement.tagName === "INPUT" && document.activeElement.type === "text") return;
  const keys = {
    " ": togglePlay,
    ArrowLeft: () => seekBy(-5),
    ArrowRight: () => seekBy(5),
    ",": () => stepFrame(-1),
    ".": () => stepFrame(1),
    ArrowUp: () => nextClip(-1),
    ArrowDown: () => nextClip(1),
    f: toggleFullscreen,
    F: toggleFullscreen,
    F11: toggleFullscreen,
    m: toggleMute,
    M: toggleMute,
    Home: () => { video.currentTime = 0; },
    End: () => { video.currentTime = Math.max(0, (video.duration || 0) - 0.1); },
    Escape: () => (document.body.classList.contains("fullscreen") ? setFullscreen(false) : closePlayer()),
  };
  if (e.ctrlKey || e.altKey || e.metaKey) return;
  if (k in keys) {
    e.preventDefault();
    keys[k]();
  }
}

// ---------- keyboard ----------

function onMainKey(e) {
  const k = e.key;
  if (e.ctrlKey && !e.shiftKey && k.toLowerCase() === "f") { e.preventDefault(); openSearch(); return; }
  if (e.ctrlKey && e.shiftKey && k.toLowerCase() === "c") {
    const id = page === "player" ? playingId : page === "clips" ? selectedId : null;
    if (id != null) { e.preventDefault(); shareClip(id); }
    return;
  }
  if (page === "player") { onPlayerKey(e); return; }
  if (page !== "clips") return;
  const inSearch = document.activeElement === searchEl;
  if (k === "F5") { e.preventDefault(); refresh(); return; }
  if (e.altKey && k === "Enter") { e.preventDefault(); if (selectedId != null) openProperties(selectedId); return; }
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
  if (k === "Enter" && selectedId != null) { e.preventDefault(); openPlayer(selectedId); return; }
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
  await listen("shares", () => loadShares());
  await listen("share-progress", (e) => {
    const { id, percent, stage } = e.payload;
    if (id === job.id) updateJob(percent, stage);
  });
  await listen("server", (e) => {
    // Startup check of File Browser (version, login, permissions).
    serverError = e.payload || null;
    renderNote();
  });
  await listen("folder", (e) => {
    if (folders[e.payload.index]) folders[e.payload.index].error = e.payload.error;
    renderEmpty();
    renderNote();
  });
  const boot = await invoke("bootstrap");
  folders = boot.folders;
  startupErrors = boot.errors;
  serverError = serverError || boot.server_error;
  thumbnails = boot.thumbnails;
  for (const r of boot.rows) rows.set(r.id, r);
  rebuildView();
  loadShares();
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
