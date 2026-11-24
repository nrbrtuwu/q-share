// q-share UI. Plain JS, no framework. All logic lives in Rust; this file
// renders the table and forwards user actions.
"use strict";

const tauri = window.__TAURI__;
const invoke = tauri ? tauri.core.invoke : async () => { throw new Error("Not running inside q-share."); };
const listen = tauri ? tauri.event.listen : async () => {};

// ---------- state ----------

const rows = new Map();          // id -> row
let view = [];                   // ids after filter + sort
let folders = [];
let startupErrors = [];
let thumbnails = true;
let rowH = 24;
let query = "";
let sort = { key: "mtime", dir: -1 };
let selectedId = null;

const $ = (id) => document.getElementById(id);
const viewport = $("viewport");
const thead = $("thead");
const spacer = $("spacer");
const emptyEl = $("empty");
const searchEl = $("search");

// ---------- formatting ----------

const pad2 = (n) => String(n).padStart(2, "0");

function fmtDate(ms) {
  const d = new Date(ms);
  return `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())} ${pad2(d.getHours())}:${pad2(d.getMinutes())}`;
}

function fmtDuration(s) {
  if (s == null) return "";
  const t = Math.round(s);
  const h = Math.floor(t / 3600), m = Math.floor((t % 3600) / 60), sec = t % 60;
  return h > 0 ? `${h}:${pad2(m)}:${pad2(sec)}` : `${m}:${pad2(sec)}`;
}

function fmtSize(b) {
  if (b == null) return "";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let i = 0, v = b;
  while (v >= 1024 && i < units.length - 1) { v /= 1024; i++; }
  return `${v >= 100 || i === 0 ? Math.round(v) : v.toFixed(1)} ${units[i]}`;
}

const CODECS = { h264: "H.264", hevc: "HEVC", av1: "AV1", vp9: "VP9", vp8: "VP8", mpeg4: "MPEG-4", prores: "ProRes" };
const fmtCodec = (c) => (c ? CODECS[c] || c.toUpperCase() : "");
const fmtRes = (r) => (r.width && r.height ? `${r.width}×${r.height}` : "");

function esc(s) {
  return String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
}

function statusText(r) {
  switch (r.state) {
    case "settling": return "Waiting for file to finish";
    case "pending": return "Reading metadata";
    case "error": return `Error: ${r.error || "unreadable"}`;
    default: return "";
  }
}

// ---------- columns ----------

const COLUMNS = [
  { key: "thumb", label: "", thumb: true },
  { key: "name", label: "Name", cell: (r) => esc(r.name), sortVal: (r) => r.name.toLowerCase() },
  { key: "game", label: "Game", cell: (r) => esc(r.game || ""), sortVal: (r) => (r.game || "").toLowerCase() },
  { key: "mtime", label: "Date", cls: "num", cell: (r) => fmtDate(r.mtime), sortVal: (r) => r.mtime },
  { key: "duration", label: "Length", cls: "num", cell: (r) => fmtDuration(r.duration), sortVal: (r) => r.duration ?? -1 },
  { key: "size", label: "Size", cls: "num", cell: (r) => fmtSize(r.size), sortVal: (r) => r.size },
  { key: "res", label: "Resolution", cls: "num", cell: (r) => fmtRes(r), sortVal: (r) => (r.width || 0) * (r.height || 0) },
  { key: "codec", label: "Codec", cell: (r) => (r.state === "error" ? '<span class="muted">Error</span>' : esc(fmtCodec(r.video_codec))), sortVal: (r) => r.video_codec || "" },
  { key: "share", label: "Share", cell: () => "", sortVal: () => 0 },
];

const activeColumns = () => COLUMNS.filter((c) => thumbnails || !c.thumb);

function arrowSvg(dir) {
  // Tiny flat triangle outline, straight lines only.
  const d = dir < 0 ? "M1 2 L9 2 L5 7 Z" : "M1 7 L9 7 L5 2 Z";
  return `<svg width="10" height="9" viewBox="0 0 10 9" aria-hidden="true"><path d="${d}"/></svg>`;
}

function renderHead() {
  thead.innerHTML = activeColumns()
    .map((c) => {
      const sortable = !c.thumb;
      const arrow = sort.key === c.key ? arrowSvg(sort.dir) : "";
      return `<div class="${sortable ? "sortable" : ""} ${c.cls || ""}" data-key="${c.key}">${esc(c.label)}${arrow}</div>`;
    })
    .join("");
}

thead.addEventListener("click", (e) => {
  const cell = e.target.closest("[data-key]");
  if (!cell) return;
  const col = COLUMNS.find((c) => c.key === cell.dataset.key);
  if (!col || col.thumb) return;
  sort = sort.key === col.key ? { key: col.key, dir: -sort.dir } : { key: col.key, dir: col.key === "mtime" || col.key === "size" || col.key === "duration" ? -1 : 1 };
  renderHead();
  rebuildView();
});

// ---------- filter + sort ----------

function matches(r, tokens) {
  const hay = `${r.name} ${r.game || ""}`.toLowerCase();
  return tokens.every((t) => hay.includes(t));
}

const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });

function rebuildView() {
  const tokens = query.toLowerCase().split(/\s+/).filter(Boolean);
  const col = COLUMNS.find((c) => c.key === sort.key);
  const list = [];
  for (const r of rows.values()) if (!tokens.length || matches(r, tokens)) list.push(r);
  list.sort((a, b) => {
    const va = col.sortVal(a), vb = col.sortVal(b);
    const c = (typeof va === "string" ? collator.compare(va, vb) : va - vb) * sort.dir;
    return c !== 0 ? c : b.mtime - a.mtime; // ties: newest first
  });
  view = list.map((r) => r.id);
  spacer.style.height = `${view.length * rowH}px`;
  renderRows(true);
  renderEmpty();
  renderStatus();
}

// ---------- virtual rows ----------

const rendered = new Map(); // id -> { el, key }
const OVERSCAN = 6;
let lastVisibleKey = "";
let visibleTimer = 0;

function rowKey(r) {
  return [r.state, r.mtime, r.size, r.duration, r.width, r.video_codec, r.thumb, r.thumb_failed, r.game].join("|");
}

function rowHtml(r) {
  return activeColumns()
    .map((c) => {
      if (c.thumb) {
        return `<div class="thumb">${r.thumb ? `<img src="http://thumb.localhost/${r.id}?v=${r.mtime}" alt="" draggable="false">` : "<span></span>"}</div>`;
      }
      return `<div class="${c.cls || ""}">${c.cell(r)}</div>`;
    })
    .join("");
}

function renderRows(force) {
  // Rows live in the spacer, below the sticky header.
  const top = viewport.scrollTop;
  const height = Math.max(0, viewport.clientHeight - thead.offsetHeight);
  const first = Math.max(0, Math.floor(top / rowH) - OVERSCAN);
  const last = Math.min(view.length, Math.ceil((top + height) / rowH) + OVERSCAN);
  const want = new Set();
  for (let i = first; i < last; i++) want.add(view[i]);

  for (const [id, item] of rendered) {
    if (!want.has(id) || force && !rows.has(id)) {
      item.el.remove();
      rendered.delete(id);
    }
  }
  for (let i = first; i < last; i++) {
    const id = view[i];
    const r = rows.get(id);
    if (!r) continue;
    let item = rendered.get(id);
    const key = rowKey(r);
    if (!item) {
      const el = document.createElement("div");
      el.className = "row";
      el.dataset.id = id;
      el.innerHTML = rowHtml(r);
      spacer.appendChild(el);
      item = { el, key };
      rendered.set(id, item);
    } else if (item.key !== key) {
      item.el.innerHTML = rowHtml(r);
      item.key = key;
    }
    item.el.style.top = `${i * rowH}px`;
    item.el.classList.toggle("sel", id === selectedId);
  }

  // Tell the prober which rows are on screen (without overscan).
  const vFirst = Math.floor(top / rowH);
  const vLast = Math.min(view.length, Math.ceil((top + height) / rowH));
  const visible = view.slice(vFirst, vLast);
  const vk = visible.join(",");
  if (vk !== lastVisibleKey) {
    lastVisibleKey = vk;
    clearTimeout(visibleTimer);
    visibleTimer = setTimeout(() => invoke("set_visible", { ids: visible }).catch(() => {}), 120);
  }
}

let rafPending = false;
viewport.addEventListener("scroll", () => {
  if (rafPending) return;
  rafPending = true;
  requestAnimationFrame(() => { rafPending = false; renderRows(false); });
});
new ResizeObserver(() => renderRows(false)).observe(viewport);

spacer.addEventListener("mousedown", (e) => {
  const el = e.target.closest(".row");
  if (!el) return;
  select(Number(el.dataset.id), false);
  viewport.focus({ preventScroll: true });
});

// ---------- selection + details ----------

function select(id, scroll) {
  selectedId = id;
  for (const [rid, item] of rendered) item.el.classList.toggle("sel", rid === id);
  if (scroll) scrollToSelected();
  renderDetails();
}

function scrollToSelected() {
  const i = view.indexOf(selectedId);
  if (i < 0) return;
  const head = thead.offsetHeight;
  const y = i * rowH;
  const top = viewport.scrollTop;
  const visibleH = viewport.clientHeight - head;
  if (y < top) viewport.scrollTop = y;
  else if (y + rowH > top + visibleH) viewport.scrollTop = y + rowH - visibleH;
}

function moveSelection(delta) {
  if (!view.length) return;
  let i = view.indexOf(selectedId);
  if (i < 0) i = delta > 0 ? -1 : view.length;
  i = Math.max(0, Math.min(view.length - 1, i + delta));
  select(view[i], true);
}

function renderDetails() {
  const el = $("details");
  const r = rows.get(selectedId);
  if (!r) {
    el.innerHTML = '<p class="muted">No clip selected.</p>';
    return;
  }
  const items = [
    ["Game", r.game || ""],
    ["Date", fmtDate(r.mtime)],
    ["Length", fmtDuration(r.duration)],
    ["Size", `${fmtSize(r.size)} (${r.size.toLocaleString()} bytes)`],
    ["Resolution", fmtRes(r)],
    ["Frame rate", r.fps ? `${Math.round(r.fps * 100) / 100} fps` : ""],
    ["Video", [fmtCodec(r.video_codec), r.pix_fmt].filter(Boolean).join(", ")],
    ["Audio", r.audio_codecs ? r.audio_codecs.split(",").map(fmtCodec).join(", ") : ""],
    ["Bitrate", r.bit_rate ? `${(r.bit_rate / 1e6).toFixed(1)} Mbit/s` : ""],
    ["Container", r.container || ""],
    ["Path", r.path],
  ].filter(([, v]) => v !== "");
  const st = statusText(r);
  el.innerHTML =
    `<h2>${esc(r.name)}</h2>` +
    (st ? `<p>${esc(st)}</p>` : "") +
    `<dl>${items.map(([k, v]) => `<dt>${esc(k)}</dt><dd>${esc(v)}</dd>`).join("")}</dl>`;
}

// ---------- empty state + status bar ----------

function renderEmpty() {
  let text = "";
  if (!folders.length) text = "No clip folders. Add one in Settings.";
  else if (!rows.size) text = folders.some((f) => f.error) ? "" : `No clips in ${folders.map((f) => f.path).join(", ")}.`;
  else if (!view.length) text = `No clips match "${query}".`;
  emptyEl.textContent = text;
  emptyEl.hidden = !text;
}

function renderStatus() {
  let settling = 0, pending = 0, errors = 0, thumbsLeft = 0;
  for (const r of rows.values()) {
    if (r.state === "settling") settling++;
    else if (r.state === "pending") pending++;
    else if (r.state === "error") errors++;
    else if (thumbnails && !r.thumb && !r.thumb_failed) thumbsLeft++;
  }
  const parts = [`${rows.size.toLocaleString()} clips`];
  if (view.length !== rows.size) parts.push(`${view.length.toLocaleString()} shown`);
  if (settling) parts.push(`${settling} still recording`);
  if (pending) parts.push(`${pending.toLocaleString()} to read`);
  if (thumbsLeft) parts.push(`${thumbsLeft.toLocaleString()} thumbnails to make`);
  if (errors) parts.push(`${errors} unreadable`);
  $("status-left").textContent = parts.join(" · ");

  const problems = [...startupErrors, ...folders.filter((f) => f.error).map((f) => f.error)];
  $("status-right").textContent = problems.length
    ? `Error: ${problems[0]}`
    : folders.map((f) => `${f.path}${f.network ? " (network, checked every 10 s)" : ""}`).join(", ");
}

// ---------- keyboard ----------

document.addEventListener("keydown", (e) => {
  const inSearch = document.activeElement === searchEl;
  if (e.ctrlKey && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "f") {
    e.preventDefault();
    searchEl.focus();
    searchEl.select();
    return;
  }
  if (e.ctrlKey || e.altKey || e.metaKey) return;
  const page = Math.max(1, Math.floor((viewport.clientHeight - thead.offsetHeight) / rowH) - 1);
  const moves = { ArrowDown: 1, ArrowUp: -1, PageDown: page, PageUp: -page };
  if (e.key in moves) {
    e.preventDefault();
    moveSelection(moves[e.key]);
    return;
  }
  if (!inSearch && (e.key === "Home" || e.key === "End")) {
    e.preventDefault();
    if (view.length) select(view[e.key === "Home" ? 0 : view.length - 1], true);
    return;
  }
  if (inSearch && e.key === "Escape") {
    searchEl.value = "";
    query = "";
    rebuildView();
    viewport.focus();
  }
});

let searchTimer = 0;
searchEl.addEventListener("input", () => {
  clearTimeout(searchTimer);
  searchTimer = setTimeout(() => {
    query = searchEl.value.trim();
    viewport.scrollTop = 0;
    rebuildView();
  }, 80);
});

$("rescan").addEventListener("click", () => invoke("rescan").catch(showError));

function showError(e) {
  $("status-right").textContent = `Error: ${e && e.message ? e.message : e}`;
}

// ---------- events from Rust ----------

let rebuildPending = false;
function scheduleRebuild() {
  if (rebuildPending) return;
  rebuildPending = true;
  requestAnimationFrame(() => { rebuildPending = false; rebuildView(); if (selectedId != null) renderDetails(); });
}

async function main() {
  await listen("clips", (e) => {
    for (const r of e.payload.upsert) rows.set(r.id, r);
    for (const id of e.payload.removed) {
      rows.delete(id);
      if (id === selectedId) selectedId = null;
    }
    scheduleRebuild();
  });
  await listen("folder", (e) => {
    if (folders[e.payload.index]) folders[e.payload.index].error = e.payload.error;
    renderStatus();
    renderEmpty();
  });

  const boot = await invoke("bootstrap");
  folders = boot.folders;
  startupErrors = boot.errors;
  thumbnails = boot.thumbnails;
  rowH = thumbnails ? 55 : 24;
  document.documentElement.style.setProperty("--row-h", `${rowH}px`);
  document.body.classList.toggle("no-thumbs", !thumbnails);
  for (const r of boot.rows) rows.set(r.id, r);
  renderHead();
  rebuildView();
  viewport.focus();
}

main().catch(showError);
