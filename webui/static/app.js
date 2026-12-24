/* Gander — Libadwaita GTK4-style Web UI (modeled on Cascade GTK). */
"use strict";

// ------------------------------------------------------------------ tiny DOM helpers
function h(tag, attrs, ...kids) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v === undefined || v === null || v === false) continue;
    if (k === "class") el.className = v;
    else if (k === "text") el.textContent = v;
    else if (k === "style") el.setAttribute("style", v);
    else if (k.startsWith("on")) el.addEventListener(k.slice(2), v);
    else if (k === "value") el.value = v;
    else if (k === "checked") el.checked = !!v;
    else el.setAttribute(k, v === true ? "" : v);
  }
  for (const kid of kids.flat()) {
    if (kid === null || kid === undefined || kid === false) continue;
    el.append(kid instanceof Node ? kid : document.createTextNode(String(kid)));
  }
  return el;
}
const $ = (s, r = document) => r.querySelector(s);
function setText(el, t) { t = String(t); if (el && el.textContent !== t) el.textContent = t; }

// ------------------------------------------------------------------ symbolic icons (Adwaita 16px)
const P = (d) => `<path fill="currentColor" d="${d}"/>`;
const ST = (d, w = 1.6) => `<path fill="none" stroke="currentColor" stroke-width="${w}" stroke-linecap="round" stroke-linejoin="round" d="${d}"/>`;
const ICONS = {
  cam: P("M2 4.5h9.5c.8 0 1.5.7 1.5 1.5v5c0 .8-.7 1.5-1.5 1.5H2C1.2 12.5.5 11.8.5 11V6c0-.8.7-1.5 1.5-1.5zm11.5 2.3L16 5v7l-2.5-1.8V6.8z"),
  snap: P("M5.5 2h5l1.2 1.8H14c.8 0 1.5.7 1.5 1.5v7c0 .8-.7 1.5-1.5 1.5H2c-.8 0-1.5-.7-1.5-1.5v-7c0-.8.7-1.5 1.5-1.5h2.3L5.5 2zM8 6.2a3.1 3.1 0 1 0 0 6.2 3.1 3.1 0 0 0 0-6.2zm0 1.4a1.7 1.7 0 1 1 0 3.4 1.7 1.7 0 0 1 0-3.4z"),
  record: '<circle cx="8" cy="8" r="5.5" fill="currentColor"/>',
  buffer: ST("M8 2a6 6 0 1 1-4.5 2M2 2.5v3h3M8 5v3.2l2.4 1.4"),
  shield: P("M8 1 2 3.4v4.4c0 3.4 2.5 6.4 6 7.2 3.5-.8 6-3.8 6-7.2V3.4L8 1zm2.8 5.4L7.4 9.8 5.2 7.6l1-1 1.2 1.2 2.4-2.4 1 1z"),
  shieldOff: ST("M8 1.4 2.3 3.7v4c0 3.1 2.3 5.9 5.7 6.8 3.4-.9 5.7-3.7 5.7-6.8v-4L8 1.4zM2.2 2.2l11.6 11.6"),
  filter: P("M1.5 2h13a.5.5 0 0 1 .39.81L10 9v4.5a.5.5 0 0 1-.28.45l-3 1.5A.5.5 0 0 1 6 15V9L1.11 2.81A.5.5 0 0 1 1.5 2z"),
  cog: '<circle cx="8" cy="8" r="2.6" fill="none" stroke="currentColor" stroke-width="1.8"/>' +
    [0, 45, 90, 135, 180, 225, 270, 315].map(a => `<rect x="7" y="0.6" width="2" height="3.4" rx=".6" fill="currentColor" transform="rotate(${a} 8 8)"/>`).join("") +
    '<circle cx="8" cy="8" r="5" fill="none" stroke="currentColor" stroke-width="1.6"/>',
  menu: P("M1 3h14v1.5H1zm0 4.25h14v1.5H1zM1 11.5h14V13H1z"),
  down: P("M3.3 5.3 8 10l4.7-4.7 1.06 1.06L8 12.12 2.24 6.36z"),
  play: P("M4 2.2v11.6a.5.5 0 0 0 .76.43l9.4-5.8a.5.5 0 0 0 0-.86l-9.4-5.8A.5.5 0 0 0 4 2.2z"),
  pause: P("M3.5 2h3v12h-3zm6 0h3v12h-3z"),
  send: P("M1.2 2.1 15 8 1.2 13.9l1.3-4.8L9 8 2.5 6.9 1.2 2.1z"),
  trash: P("M6 1h4l.5 1.5H14V4H2V2.5h3.5zM3 5h10l-.75 9.1c-.05.5-.47.9-.98.9H4.73c-.51 0-.93-.4-.98-.9z"),
  download: P("M7.25 1h1.5v7.4l2.7-2.7 1.06 1.06L8 11.27 3.5 6.76 4.56 5.7l2.7 2.7zM2 12.5h12V14H2z"),
  close: P("M3.7 2.64 8 6.94l4.3-4.3 1.06 1.06L9.06 8l4.3 4.3-1.06 1.06L8 9.06l-4.3 4.3-1.06-1.06L6.94 8l-4.3-4.3z"),
  qr: P("M1 1h6v6H1V1zm1.5 1.5v3h3v-3h-3zM9 1h6v6H9V1zm1.5 1.5v3h3v-3h-3zM1 9h6v6H1V9zm1.5 1.5v3h3v-3h-3zM9 9h2v2H9V9zm4 0h2v2h-2V9zm-2 2h2v2h-2v-2zm2 2h2v2h-2v-2zm-4 0h2v2H9v-2z"),
  mask: ST("M2 3h12v10H2zM5 6h6v4H5z"),
  add: P("M7.25 2h1.5v5.25H14v1.5H8.75V14h-1.5V8.75H2v-1.5h5.25z"),
  edit: P("M11.3 1.3a1 1 0 0 1 1.4 0l2 2a1 1 0 0 1 0 1.4L6 13.4 2 14l.6-4zM3.9 10.5l-.3 1.9 1.9-.3 6.9-6.9-1.6-1.6z"),
  refresh: ST("M13 8a5 5 0 1 1-1.46-3.54M13 2v3.5H9.5"),
  drive: P("M2.5 3h11c.55 0 1 .45 1 1v8c0 .55-.45 1-1 1h-11c-.55 0-1-.45-1-1V4c0-.55.45-1 1-1zM3 9v2.5h10V9zm7.75.6a.65.65 0 1 1 0 1.3.65.65 0 0 1 0-1.3z"),
  chat: P("M2 2.5h12c.8 0 1.5.7 1.5 1.5v7c0 .8-.7 1.5-1.5 1.5H6l-3.5 2.5v-2.5H2c-.8 0-1.5-.7-1.5-1.5V4c0-.8.7-1.5 1.5-1.5z"),
  nodes: P("M6.5 1h3v3h-.75v2.25h4.5V9H14v3h-3V9h.75V7.75h-7V9h.75v3H2.5V9h.75V6.25h4.5V4H6.5z"),
  film: P("M2 2h12c.6 0 1 .4 1 1v10c0 .6-.4 1-1 1H2c-.6 0-1-.4-1-1V3c0-.6.4-1 1-1zm1.5 2v2h2V4h-2zm7 0v2h2V4h-2zm-7 4v2h2V8h-2zm7 0v2h2V8h-2zm-7 3.5v1.5h2v-1.5h-2zm7 0v1.5h2v-1.5h-2z"),
  image: P("M2 2.5h12c.6 0 1 .4 1 1v9c0 .6-.4 1-1 1H2c-.6 0-1-.4-1-1v-9c0-.6.4-1 1-1zm1 9.5h10l-3.2-4-2.3 2.8L6 9l-3 3zm2.3-5.2a1.3 1.3 0 1 0 0-2.6 1.3 1.3 0 0 0 0 2.6z"),
  lock: P("M8 1a4 4 0 0 1 4 4v1.5h.5c.55 0 1 .45 1 1V14c0 .55-.45 1-1 1h-9c-.55 0-1-.45-1-1V7.5c0-.55.45-1 1-1H4V5a4 4 0 0 1 4-4zm0 1.5A2.5 2.5 0 0 0 5.5 5v1.5h5V5A2.5 2.5 0 0 0 8 2.5z"),
  copy: P("M5.5 1h7c.83 0 1.5.67 1.5 1.5v8c0 .83-.67 1.5-1.5 1.5h-7C4.67 12 4 11.33 4 10.5v-8C4 1.67 4.67 1 5.5 1zm0 1.5v8h7v-8zM2 5h1v6.5c0 .83.67 1.5 1.5 1.5H11v1H4.5A2.5 2.5 0 0 1 2 11.5z"),
  web: ST("M8 1.5a6.5 6.5 0 1 0 0 13 6.5 6.5 0 0 0 0-13zM1.5 8h13M8 1.5c1.8 1.8 2.6 4 2.6 6.5S9.8 12.7 8 14.5M8 1.5C6.2 3.3 5.4 5.5 5.4 8s.8 4.7 2.6 6.5", 1.4),
  motion: ST("M2 12c1.5-4 3-8 6-8s4.5 4 6 8M8 6v4"),
  grid: P("M2 2h5v5H2zm7 0h5v5H9zm-7 7h5v5H2zm7 0h5v5H9z"),
  fullscreen: ST("M2 5.5V2h3.5M10.5 2H14v3.5M14 10.5V14h-3.5M5.5 14H2v-3.5"),
  unfullscreen: ST("M5.5 2v3.5H2M14 5.5h-3.5V2M10.5 14v-3.5H14M2 10.5h3.5V14"),
  prev: ST("M10.5 3.5 5.5 8l5 4.5"),
  next: ST("M5.5 3.5 10.5 8l-5 4.5"),
  power: ST("M8 2v5.5M5.1 4.1a5.5 5.5 0 1 0 5.8 0"),
  volume: P("M2 6h2.8L8.5 2.8v10.4L4.8 10H2V6zm8.8-.8a4 4 0 0 1 0 5.6l-1-1a2.6 2.6 0 0 0 0-3.6l1-1zm2-2a6.8 6.8 0 0 1 0 9.6l-1-1a5.4 5.4 0 0 0 0-7.6l1-1z"),
  volumeMute: P("M2 6h2.8L8.5 2.8v10.4L4.8 10H2V6z") + ST("M10.5 5.5l4 5M14.5 5.5l-4 5"),
  alert: P("M8 1.5 1.2 13.5h13.6L8 1.5zm-.75 4.5h1.5v4h-1.5V6zm0 5.2h1.5v1.5h-1.5v-1.5z"),
};
function icon(name, cls) {
  const s = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  s.setAttribute("viewBox", "0 0 16 16");
  s.setAttribute("class", "icon" + (cls ? " " + cls : ""));
  s.setAttribute("aria-hidden", "true");
  s.innerHTML = ICONS[name] || "";
  return s;
}
function iconBtn(name, title, onclick, cls = "") {
  return h("button", { class: "btn flat icon-only " + cls, title, "aria-label": title, onclick }, icon(name));
}

// ------------------------------------------------------------------ formatting
const UNITS = ["B", "kB", "MB", "GB", "TB"];
function fmtSize(n) {
  if (n === null || n === undefined || n < 0) return "-";
  if (n < 1000) return `${Math.round(n)} B`;
  for (let i = 1; i < UNITS.length; i++) {
    n /= 1000;
    if (n < 999.95 || i === UNITS.length - 1) return `${n.toFixed(1)} ${UNITS[i]}`;
  }
}
function fmtDur(s) {
  s = Math.max(0, Math.round(Number(s) || 0));
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60), r = s % 60;
  if (m < 60) return r ? `${m}m ${r}s` : `${m}m`;
  return `${Math.floor(m / 60)}h ${m % 60}m`;
}
function fmtTime(ts) {
  if (!ts) return "-";
  const d = new Date(ts * 1000);
  const p = (x) => String(x).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
}
function fmtBackend(b) {
  if (b === "v4l2") return "V4L2";
  if (b === "rpicam") return "rpicam";
  if (b === "auto") return "Auto";
  return b || "V4L2";
}
function fmtCaptureMode(m) {
  if (m === "continuous") return "Continuous Buffer";
  if (m === "poll") return "Interval Poll";
  return m || "Interval Poll";
}
function fmtState(s) {
  const map = {
    watching: "Watching",
    recording: "Recording",
    disarmed: "Disarmed",
    scheduled_off: "Scheduled Off",
    offline: "Offline",
    disabled: "Disabled",
    error: "Error",
  };
  return map[s] || s || "Watching";
}
function toast(msg, ms = 3200) {
  const box = $("#toasts");
  const el = h("div", { class: "toast", text: msg });
  box.append(el);
  setTimeout(() => el.remove(), ms);
}

// ------------------------------------------------------------------ state & API
function readMigratedStorage(key, legacyKey, fallback = "") {
  const cur = localStorage.getItem(key);
  if (cur !== null) return cur;
  const old = localStorage.getItem(legacyKey);
  if (old !== null) {
    localStorage.setItem(key, old);
    localStorage.removeItem(legacyKey);
    return old;
  }
  return fallback;
}

const S = {
  token: readMigratedStorage("gander.token", "seccam.token", ""),
  authRequired: false,
  theme: readMigratedStorage("gander.theme", "seccam.theme", "auto"),
  view: "cameras",
  filterOpen: true,
  expanded: new Set(),
  expandedInitialized: false,
  liveStream: new Set(),
  tileCols: readMigratedStorage("gander.tileCols", "seccam.tileCols", "auto"),
  tileLive: true,
  fsCameraId: null,
  eventFilter: "",
  mediaCamFilter: "",
  status: null,
  cameras: [],
  config: null,
  media: [],
  events: [],
  qrRules: [],
  timer: null,
  snapTick: 0,
};

function applyTheme(t) {
  S.theme = t;
  localStorage.setItem("gander.theme", t);
  if (t === "auto") document.documentElement.removeAttribute("data-theme");
  else document.documentElement.setAttribute("data-theme", t);
}
applyTheme(S.theme);

function mediaUrl(id, download = false) {
  const qs = [];
  if (S.token) qs.push(`token=${encodeURIComponent(S.token)}`);
  if (download) qs.push("download=1");
  return `/api/media/${id}${qs.length ? "?" + qs.join("&") : ""}`;
}
function snapUrl(cid, stream = false) {
  const base = `/api/cameras/${encodeURIComponent(cid)}/${stream ? "stream" : "snapshot"}`;
  const qs = [];
  if (S.token) qs.push(`token=${encodeURIComponent(S.token)}`);
  if (!stream) qs.push(`t=${S.snapTick}`);
  return `${base}${qs.length ? "?" + qs.join("&") : ""}`;
}
function audioUrl(cid) {
  const base = `/api/cameras/${encodeURIComponent(cid)}/audio`;
  return S.token ? `${base}?token=${encodeURIComponent(S.token)}` : base;
}

// ------------------------------------------------------------------ per-camera live audio
const AudioStreams = new Map();
function getCameraVolume(cid) {
  const saved = readMigratedStorage(`gander.vol.${cid}`, `seccam.vol.${cid}`, null);
  return saved !== null ? Math.max(0, Math.min(1, Number(saved))) : 0.8;
}
function isAudioUnmuted(cid) {
  return AudioStreams.has(cid);
}
function stopCameraAudio(cid) {
  const entry = AudioStreams.get(cid);
  if (!entry) return;
  try {
    entry.audio.pause();
    entry.audio.src = "";
  } catch (_) {}
  AudioStreams.delete(cid);
}
function setCameraVolume(cid, vol) {
  const v = Math.max(0, Math.min(1, Number(vol)));
  localStorage.setItem(`gander.vol.${cid}`, String(v));
  const entry = AudioStreams.get(cid);
  if (entry) entry.audio.volume = v;
}
function toggleCameraAudio(cid) {
  if (AudioStreams.has(cid)) {
    stopCameraAudio(cid);
    renderMain();
    return false;
  }
  const aud = new Audio();
  aud.src = audioUrl(cid);
  aud.volume = getCameraVolume(cid);
  aud.play().catch((err) => {
    toast(`Audio playback failed: ${err.message}`);
    stopCameraAudio(cid);
    renderMain();
  });
  AudioStreams.set(cid, { audio: aud });
  renderMain();
  return true;
}
function makeAudioControls(cam, onToggleExtra = null) {
  if (!cam || !cam.audio_active || cam.enabled === false) return null;
  const unmuted = isAudioUnmuted(cam.camera_id);
  const vol = getCameraVolume(cam.camera_id);
  const btn = h("button", {
    class: "btn " + (unmuted ? "active" : ""),
    title: unmuted ? "Mute live audio" : "Unmute live audio",
    onclick: (ev) => {
      ev.stopPropagation();
      toggleCameraAudio(cam.camera_id);
      if (onToggleExtra) onToggleExtra();
    },
  }, icon(unmuted ? "volume" : "volumeMute"));
  const slider = h("input", {
    type: "range",
    class: "vol-slider",
    min: "0",
    max: "1",
    step: "0.05",
    value: String(vol),
    title: "Audio volume",
    onclick: (ev) => ev.stopPropagation(),
    oninput: (ev) => {
      ev.stopPropagation();
      setCameraVolume(cam.camera_id, ev.target.value);
    },
  });
  return h("div", { class: "audio-ctl" }, btn, slider);
}

async function api(method, params = {}) {
  const headers = { "Content-Type": "application/json" };
  if (S.token) headers["Authorization"] = `Bearer ${S.token}`;
  const res = await fetch("/api/rpc", {
    method: "POST",
    headers,
    body: JSON.stringify({ method, params }),
  });
  if (res.status === 401) {
    S.token = "";
    localStorage.removeItem("gander.token");
    localStorage.removeItem("seccam.token");
    S.authRequired = true;
    renderLogin();
    throw new Error("Please sign in");
  }
  const data = await res.json();
  if (!data.ok) throw new Error(data.error || "Request failed");
  return data.result;
}

// ------------------------------------------------------------------ popover / dialogs
let activePopover = null;
const dialogStack = [];
function closePopover() {
  if (activePopover) { activePopover.remove(); activePopover = null; }
}
document.addEventListener("click", (e) => {
  if (activePopover && !activePopover.contains(e.target)) closePopover();
});
document.addEventListener("keydown", (e) => {
  if (e.key !== "Escape") return;
  if (activePopover) {
    e.preventDefault();
    closePopover();
    return;
  }
  if ($(".fs-overlay")) return;
  if (dialogStack.length > 0) {
    e.preventDefault();
    dialogStack[dialogStack.length - 1].close();
  }
});
function showMenu(anchor, items) {
  closePopover();
  const rect = anchor.getBoundingClientRect();
  const pop = h("div", { class: "popover" },
    items.map(it => it === "-"
      ? h("div", { class: "menu-sep" })
      : h("button", {
          class: "menu-item",
          onclick: (ev) => { ev.stopPropagation(); closePopover(); it.fn(); },
        }, it.icon ? icon(it.icon) : null, h("span", { text: it.label }))
    )
  );
  document.body.append(pop);
  const pw = pop.offsetWidth;
  pop.style.top = `${Math.min(window.innerHeight - pop.offsetHeight - 8, rect.bottom + 6)}px`;
  pop.style.left = `${Math.max(8, Math.min(window.innerWidth - pw - 8, rect.right - pw))}px`;
  activePopover = pop;
}

function openDialog({ title, width = 660, body, footer = [], onClose = null }) {
  const bd = h("div", { class: "backdrop" });
  const entry = { close: null };
  const close = () => {
    const idx = dialogStack.indexOf(entry);
    if (idx !== -1) dialogStack.splice(idx, 1);
    bd.remove();
    if (onClose) onClose();
  };
  entry.close = close;
  dialogStack.push(entry);
  bd.addEventListener("click", (e) => { if (e.target === bd) close(); });
  const dlg = h("div", { class: "dialog", style: `--w:${width}px` },
    h("div", { class: "dhead" },
      h("div", { class: "dtitle", text: title }),
      h("div", { class: "end" }, iconBtn("close", "Close", close))
    ),
    h("div", { class: "dbody" }, body),
    footer.length ? h("div", { class: "dfoot" }, footer.map(b =>
      h("button", { class: b.cls || "", text: b.label, onclick: () => b.fn(close) })
    )) : null
  );
  bd.append(dlg);
  document.body.append(bd);
  return { backdrop: bd, dialog: dlg, close };
}

function confirmDialog({ title, message, confirmLabel = "Confirm", destructive = true, onConfirm }) {
  openDialog({
    title,
    width: 420,
    body: h("div", { style: "padding:4px 0" }, h("p", { style: "margin:0;line-height:1.45", text: message })),
    footer: [
      { label: "Cancel", fn: (c) => c() },
      { label: confirmLabel, cls: destructive ? "destructive" : "suggested", fn: async (c) => { c(); await onConfirm(); } },
    ],
  });
}

function buildScheduleWidget(schedule) {
  schedule.grid = (schedule.grid || []).slice();
  while (schedule.grid.length < 7) schedule.grid.push("1".repeat(24));

  const days = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
  const cells = [];
  let painting = false;
  let paintVal = "1";

  const stopPaint = () => { painting = false; };
  window.addEventListener("pointerup", stopPaint, { passive: true });

  const setCell = (di, hr, val) => {
    const arr = schedule.grid[di].split("");
    arr[hr] = val;
    schedule.grid[di] = arr.join("");
    const cell = cells[di * 24 + hr];
    if (cell) cell.classList.toggle("on", val === "1");
  };

  const applyPreset = (fn) => {
    for (let di = 0; di < 7; di++) {
      for (let hr = 0; hr < 24; hr++) {
        setCell(di, hr, fn(di, hr) ? "1" : "0");
      }
    }
  };

  const presets = h("div", { class: "sched-presets" },
    h("button", { class: "btn", type: "button", text: "All Armed", onclick: () => applyPreset(() => true) }),
    h("button", { class: "btn", type: "button", text: "All Disarmed", onclick: () => applyPreset(() => false) }),
    h("button", { class: "btn", type: "button", text: "Weekdays 9–17", onclick: () => applyPreset((di, hr) => di < 5 && hr >= 9 && hr < 17) }),
    h("button", { class: "btn", type: "button", text: "Nights 22–06", onclick: () => applyPreset((_, hr) => hr >= 22 || hr < 6) })
  );

  const gridEl = h("div", { class: "sched-grid" }, h("div"));
  for (let hr = 0; hr < 24; hr++) gridEl.append(h("div", { class: "sched-hdr", text: hr % 3 === 0 ? String(hr) : "" }));
  days.forEach((d, di) => {
    gridEl.append(h("div", { class: "sched-day", text: d }));
    const rowChars = schedule.grid[di].split("");
    for (let hr = 0; hr < 24; hr++) {
      const cell = h("div", {
        class: "sched-cell" + (rowChars[hr] === "1" ? " on" : ""),
        title: `${d} ${String(hr).padStart(2, "0")}:00`,
      });
      cell.addEventListener("pointerdown", (e) => {
        e.preventDefault();
        painting = true;
        paintVal = cell.classList.contains("on") ? "0" : "1";
        setCell(di, hr, paintVal);
      });
      cell.addEventListener("pointerenter", () => {
        if (painting) setCell(di, hr, paintVal);
      });
      cells.push(cell);
      gridEl.append(cell);
    }
  });

  return h("div", { style: "width:100%" }, presets, gridEl);
}

function prefRow(title, sub, control) {
  return h("div", { class: "row" },
    h("div", { class: "rtext" },
      h("div", { class: "rtitle", text: title }),
      sub ? h("div", { class: "rsub", text: sub }) : null
    ),
    h("div", { class: "suffix" }, control)
  );
}
function makeSwitch(checked, onchange) {
  const inp = h("input", { type: "checkbox", checked, onchange: () => onchange(inp.checked) });
  return h("label", { class: "switch" }, inp, h("span"));
}
function makeSpin(value, min, max, step, onchange) {
  const inp = h("input", { type: "number", value, min, max, step, onchange: () => onchange(Number(inp.value)) });
  return h("div", { class: "spin" },
    inp,
    h("button", { class: "btn", text: "−", onclick: () => { inp.value = Math.max(min, +(Number(inp.value) - step).toFixed(4)); onchange(Number(inp.value)); } }),
    h("button", { class: "btn", text: "+", onclick: () => { inp.value = Math.min(max, +(Number(inp.value) + step).toFixed(4)); onchange(Number(inp.value)); } })
  );
}
function makeSelect(options, value, onchange) {
  const sel = h("select", { class: "select", onchange: () => onchange(sel.value) },
    options.map(([v, label]) => {
      const opt = h("option", { value: v, text: label });
      if (String(v) === String(value)) opt.selected = true;
      return opt;
    })
  );
  return sel;
}

// ------------------------------------------------------------------ login screen
function renderLogin(errMsg = "") {
  if (S.timer) { clearInterval(S.timer); S.timer = null; }
  const pwInp = h("input", { class: "entry", type: "password", placeholder: "Web UI password" });
  const errEl = h("div", { class: "caption", style: "color:var(--error)", text: errMsg });
  const submit = async () => {
    try {
      const res = await fetch("/api/login", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ password: pwInp.value }),
      });
      const data = await res.json();
      if (!data.ok) { setText(errEl, data.error || "Sign in failed"); return; }
      S.token = data.result.token;
      localStorage.setItem("gander.token", S.token);
      localStorage.removeItem("seccam.token");
      await boot();
    } catch (e) { setText(errEl, e.message); }
  };
  pwInp.addEventListener("keydown", (e) => { if (e.key === "Enter") submit(); });

  const app = $("#app");
  app.innerHTML = "";
  app.append(h("div", { class: "status-page" },
    h("div", { class: "login-card" },
      h("img", { src: "/static/icon.svg", class: "login-emblem", alt: "Gander" }),
      h("h1", { text: "Gander" }),
      h("p", { text: "Sign in to view cameras, manage recordings, and configure your security bridge." }),
      h("div", { class: "login-box" },
        pwInp,
        errEl,
        h("button", { class: "btn suggested pill", text: "Sign In", onclick: submit })
      )
    )
  ));
  setTimeout(() => pwInp.focus(), 0);
}

// ------------------------------------------------------------------ data refresh
async function refreshData() {
  try {
    const [st, cams, cfg] = await Promise.all([
      api("status.get"),
      api("cameras.list"),
      api("config.get"),
    ]);
    S.status = st;
    S.cameras = cams.cameras || [];
    S.config = cfg;
    for (const cid of [...AudioStreams.keys()]) {
      const c = S.cameras.find(x => x.camera_id === cid);
      if (!c || c.enabled === false || !c.audio_active) stopCameraAudio(cid);
    }
    S.qrRules = (cfg.qr && cfg.qr.rules) || [];
    if (!S.expandedInitialized && S.cameras.length > 0) {
      S.expanded.add(S.cameras[0].camera_id);
      S.expandedInitialized = true;
    }

    if (S.view === "recordings" || S.view === "stills") {
      const kind = S.view === "recordings" ? "video" : "still";
      const m = await api("media.list", { kind, camera_id: S.mediaCamFilter || undefined, limit: 120 });
      S.media = m.items || [];
    } else if (S.view === "activity" || S.view === "qr") {
      const cat = S.view === "qr" ? "qr" : (S.eventFilter || undefined);
      const ev = await api("events.list", { category: cat, limit: 150 });
      S.events = ev.events || [];
    }
    S.snapTick++;
    renderAppChrome();
    renderMain();
  } catch (e) {
    console.warn("Refresh failed:", e);
  }
}

// ------------------------------------------------------------------ main shell
let headerTitleEl, headerSubEl, armBtnEl, filterBtnEl, rollDownEl, mainEl, statusBarEl;

function buildShell() {
  const app = $("#app");
  app.innerHTML = "";

  const quickBtn = h("button", {
    class: "btn",
    title: "Capture snapshot now",
    onclick: async () => {
      try {
        const res = await api("cameras.snapshot", { save_still: true });
        toast(`Snapshot saved: ${res.filename || "OK"}`);
        refreshData();
      } catch (e) { toast(`Snapshot failed: ${e.message}`); }
    },
  }, icon("snap"), h("span", { class: "hide-narrow", text: "Snap" }));

  const quickMore = h("button", {
    class: "btn",
    title: "More actions",
    onclick: (ev) => {
      ev.stopPropagation();
      showMenu(quickMore, [
        { icon: "snap", label: "Take Snapshot Now", fn: () => api("cameras.snapshot", { save_still: true }).then(() => { toast("Snapshot saved"); refreshData(); }).catch(e => toast(e.message)) },
        { icon: "record", label: "Record 10s Clip", fn: () => api("cameras.record", { duration_s: 10 }).then(() => { toast("Clip recorded"); refreshData(); }).catch(e => toast(e.message)) },
        { icon: "buffer", label: `Save Last ${Math.round((S.config?.recording?.pre_buffer_seconds) || 30)}s Buffer`, fn: () => api("cameras.save_buffer").then(() => { toast("Ring buffer saved"); refreshData(); }).catch(e => toast(e.message)) },
        "-",
        { icon: "nodes", label: "Pair Satellite Camera…", fn: () => openClusterSetupDialog() },
        { icon: "chat", label: "Send Test Ward Message", fn: () => api("ward.test_message").then(() => toast("Test Ward message sent")).catch(e => toast(e.message)) },
      ]);
    },
  }, icon("down"));

  filterBtnEl = iconBtn("filter", "Toggle view bar", () => {
    S.filterOpen = !S.filterOpen;
    rollDownEl.classList.toggle("open", S.filterOpen);
    filterBtnEl.setAttribute("aria-pressed", String(S.filterOpen));
  }, "toggle");
  filterBtnEl.setAttribute("aria-pressed", String(S.filterOpen));

  const headerBrandEl = h("img", { src: "/static/icon.svg", class: "brand-icon", alt: "Gander" });
  headerTitleEl = h("div", { class: "t", text: "Gander" });
  headerSubEl = h("div", { class: "s", text: "Connecting…" });

  armBtnEl = h("button", {
    class: "btn",
    onclick: async () => {
      const next = !(S.config?.node?.armed);
      await api("cameras.arm", { armed: next });
      toast(next ? "Camera armed" : "Camera disarmed");
      refreshData();
    },
  });

  const menuBtn = iconBtn("menu", "Menu", (ev) => {
    ev.stopPropagation();
    showMenu(menuBtn, [
      { icon: "grid", label: "Tile View (Live Wall)", fn: () => switchView("tiles") },
      { icon: "nodes", label: "Pair Satellite Camera…", fn: () => openClusterSetupDialog() },
      { icon: "cog", label: "Host & Global Preferences", fn: () => openPreferences("general") },
      { icon: "mask", label: "Edit Motion Masks", fn: () => openMaskEditor(S.config?.node?.effective_camera_id || "local") },
      { icon: "qr", label: "QR Triggers", fn: () => switchView("qr") },
      "-",
      { icon: "web", label: "Theme: Auto", fn: () => applyTheme("auto") },
      { icon: "web", label: "Theme: Light", fn: () => applyTheme("light") },
      { icon: "web", label: "Theme: Dark", fn: () => applyTheme("dark") },
      "-",
      { icon: "refresh", label: "Reconnect Ward", fn: () => api("ward.reconnect").then(() => { toast("Ward reconnected"); refreshData(); }).catch(e => toast(e.message)) },
      { icon: "trash", label: "Prune Old Media", fn: () => confirmDialog({
        title: "Prune Old Media",
        message: "Remove recordings and stills that exceed retention limits or storage quotas?",
        confirmLabel: "Prune",
        onConfirm: () => api("media.prune").then(r => { toast(`Pruned ${r.removed} item(s)`); refreshData(); }).catch(e => toast(e.message)),
      }) },
      ...(S.token ? ["-", { icon: "lock", label: "Sign Out", fn: () => { S.token = ""; localStorage.removeItem("gander.token"); localStorage.removeItem("seccam.token"); renderLogin(); } }] : []),
    ]);
  });

  const header = h("header", { class: "headerbar" },
    h("div", { class: "start" }, h("div", { class: "split" }, quickBtn, quickMore), filterBtnEl),
    h("div", { class: "title" }, h("div", { class: "title-row" }, headerBrandEl, headerTitleEl), headerSubEl),
    h("div", { class: "end" }, armBtnEl, iconBtn("cog", "Preferences", () => openPreferences("general")), menuBtn)
  );

  rollDownEl = h("div", { class: "rolldown" + (S.filterOpen ? " open" : "") },
    h("div", {}, h("div", { class: "filter-bar" }, buildViewChips()))
  );
  mainEl = h("main");
  statusBarEl = h("footer", { class: "statusbar" });

  app.append(header, rollDownEl, mainEl, statusBarEl);
}

function buildViewChips() {
  const st = S.status;
  const tileCount = (S.config?.webui?.tile_cameras || []).length;
  const chips = [
    ["cameras", "Cameras", st ? st.cameras_count : S.cameras.length],
    ["tiles", "Tile View", tileCount],
    ["recordings", "Recordings", st ? st.storage.videos : 0],
    ["stills", "Stills", st ? st.storage.stills : 0],
    ["qr", "QR Triggers", S.qrRules.length],
    ["activity", "Activity", st ? st.storage.events : 0],
  ];
  return h("div", { class: "chips", id: "view-chips" },
    chips.map(([id, label, count]) =>
      h("button", {
        class: "chip" + (S.view === id ? " active" : ""),
        onclick: () => switchView(id),
      }, label, h("span", { class: "count", text: count }))
    )
  );
}

function switchView(view) {
  S.view = view;
  refreshData();
}

function renderAppChrome() {
  if (!S.status) return;
  const st = S.status;
  const armed = !!st.camera.armed;
  setText(headerTitleEl, st.camera.name || "Gander");
  setText(headerSubEl, `${st.mode === "dumb" ? "Satellite" : "Host"} · ${fmtBackend(st.camera.backend)} · ${fmtCaptureMode(st.camera.capture_mode)} · ${fmtState(st.camera.state)}`);

  armBtnEl.className = "btn " + (armed ? "success" : "");
  armBtnEl.innerHTML = "";
  armBtnEl.append(icon(armed ? "shield" : "shieldOff"), h("span", { class: "hide-narrow", text: armed ? "Armed" : "Disarmed" }));

  const oldChips = $("#view-chips");
  if (oldChips) oldChips.replaceWith(buildViewChips());

  statusBarEl.innerHTML = "";
  const wardCls = !st.ward.enabled ? "" : (st.ward.online ? "ok" : "err");
  const wardTxt = !st.ward.enabled ? "Ward off" : (st.ward.online ? `Ward: ${st.ward.sender_jid}` : "Ward offline");
  statusBarEl.append(
    h("span", { class: "item " + (armed ? "ok" : "warn") }, icon(armed ? "shield" : "shieldOff"), armed ? "Armed" : "Disarmed"),
    h("span", { class: "item " + wardCls }, icon("chat"), wardTxt),
    h("span", { class: "spacer" }),
    st.camera.capture_mode === "continuous"
      ? h("span", { class: "item" }, icon("buffer"), `${Math.round(st.camera.buffer_seconds_ready)}s / ${Math.round(st.camera.pre_buffer_seconds)}s`)
      : null,
    h("span", { class: "item hide-narrow" }, icon("cam"), `${st.cameras_count} cam`),
    h("span", { class: "item" }, icon("drive"), `${fmtSize(st.storage.disk_free_bytes)} free`)
  );
}

// ------------------------------------------------------------------ views
function renderMain() {
  if (!mainEl) return;
  const wrap = h("div", { class: "clamp" });
  if (S.view === "cameras") renderCamerasView(wrap);
  else if (S.view === "tiles") renderTileView(wrap);
  else if (S.view === "recordings") renderMediaView(wrap, "video");
  else if (S.view === "stills") renderMediaView(wrap, "still");
  else if (S.view === "qr") renderQRView(wrap);
  else if (S.view === "activity") renderActivityView(wrap);
  mainEl.innerHTML = "";
  mainEl.append(wrap);
}

async function toggleTile(camId) {
  try {
    const res = await api("cameras.toggle_tile", { camera_id: camId });
    const inTile = (res.tile_cameras || []).includes(camId);
    toast(inTile ? "Added to Tile View" : "Removed from Tile View");
    refreshData();
  } catch (e) { toast(e.message); }
}

function renderCamerasView(wrap) {
  const tileCount = (S.config?.webui?.tile_cameras || []).length;
  wrap.append(h("div", { class: "section-bar" },
    h("span", { class: "section-title", text: "Camera Setup & Management" }),
    h("span", { class: "spacer" }),
    h("button", { class: "btn", onclick: () => switchView("tiles") }, icon("grid"), `Tile View (${tileCount})`),
    h("button", { class: "btn suggested", onclick: () => openClusterSetupDialog() }, icon("nodes"), "Pair Satellite Camera")
  ));

  if (!S.cameras.length) {
    wrap.append(h("div", { class: "status-page" }, icon("cam"), h("h1", { text: "No cameras found" })));
    return;
  }

  for (const cam of S.cameras) {
    const expanded = S.expanded.has(cam.camera_id);
    const isEnabled = cam.enabled !== false;
    const isLive = isEnabled && S.liveStream.has(cam.camera_id);
    const inTile = !!cam.in_tile_view;
    const stClass = `state-${!isEnabled ? "disabled" : (cam.online === false ? "offline" : (cam.state || "watching"))}`;
    const m = cam.last_metrics || {};
    const areaPct = Math.min(100, ((m.changed_ratio || 0) / Math.max(0.001, (S.config?.motion?.motion_area_threshold || 0.01) * 2)) * 100);

    const powerSw = makeSwitch(isEnabled, async (val) => {
      try {
        await api("cameras.enable", { camera_id: cam.camera_id, enabled: val });
        toast(val ? `${cam.name} enabled` : `${cam.name} disabled`);
        refreshData();
      } catch (e) { toast(e.message); }
    });
    powerSw.title = isEnabled ? "Disable camera feed" : "Enable camera feed";
    powerSw.addEventListener("click", (ev) => ev.stopPropagation());

    const card = h("div", { class: `card ${stClass}` + (expanded ? " expanded" : "") },
      h("div", { class: "top" },
        h("button", {
          class: "header",
          onclick: () => {
            S.expandedInitialized = true;
            if (S.expanded.has(cam.camera_id)) S.expanded.delete(cam.camera_id);
            else S.expanded.add(cam.camera_id);
            renderMain();
          },
        },
          h("div", { class: "state-icon" }, icon(cam.state === "recording" ? "record" : (isEnabled ? "cam" : "power"))),
          h("div", { class: "mid" },
            h("div", { class: "trow" },
              h("span", { class: "name", text: cam.name }),
              h("span", { class: "badge", text: cam.is_local ? (cam.mode === "dumb" ? "Satellite (This)" : "Host") : "Satellite" }),
              h("span", { class: "badge dim-badge", text: fmtBackend(cam.backend || "v4l2") }),
              !isEnabled
                ? h("span", { class: "badge dim-badge", text: "Disabled" })
                : (cam.online === false
                  ? h("span", { class: "badge err", text: "Offline" })
                  : (cam.state === "recording"
                    ? h("span", { class: "badge err" }, h("span", { class: "rec-dot" }), " Recording")
                    : (!cam.armed || cam.state === "disarmed"
                      ? h("span", { class: "badge warn", text: "Disarmed" })
                      : (cam.state === "scheduled_off"
                        ? h("span", { class: "badge dim-badge", text: "Scheduled Off" })
                        : (cam.state === "error"
                          ? h("span", { class: "badge err", text: "Error" })
                          : h("span", { class: "badge ok", text: "Watching" }))))))
            ),
            h("div", { class: "progress" }, h("div", { style: `width:${isEnabled ? areaPct.toFixed(1) : "0"}%` })),
            h("div", { class: "caption dim numeric", text: isEnabled ? `${cam.resolution || "-"} · ${fmtCaptureMode(cam.capture_mode)} · changed ${((m.changed_ratio || 0) * 100).toFixed(2)}% · diff ${(m.mean_diff || 0).toFixed(2)}${cam.masks_count ? " · " + cam.masks_count + " mask(s)" : ""}` : "Camera feed & rolling buffer stopped" })
          ),
          icon("down", "arrow")
        ),
        h("div", { class: "card-quick" },
          powerSw,
          h("button", {
            class: "btn flat " + (inTile ? "tile-on" : ""),
            title: inTile ? "Remove from Tile View" : "Add to Tile View",
            onclick: (ev) => { ev.stopPropagation(); toggleTile(cam.camera_id); },
          }, icon("grid"), h("span", { class: "hide-narrow", text: inTile ? "In Tiles" : "Add Tile" })),
          iconBtn("fullscreen", "Fullscreen", (ev) => { ev.stopPropagation(); openFullscreenCamera(cam.camera_id); }),
          iconBtn("cog", "Configure camera", (ev) => { ev.stopPropagation(); openCameraConfigDialog(cam.camera_id); })
        )
      ),
      h("div", { class: "reveal" },
        h("div", { class: "details" },
          cam.last_error
            ? h("div", { class: "inline-banner err" }, icon("alert"), h("div", {}, h("strong", { text: "Camera Error: " }), cam.last_error))
            : null,
          h("div", { class: "preview-wrap" },
            isEnabled ? [
              h("img", {
                src: snapUrl(cam.camera_id, isLive),
                alt: cam.name,
                ondblclick: () => openFullscreenCamera(cam.camera_id),
                onerror: (e) => { e.target.style.display = "none"; },
                onload: (e) => { e.target.style.display = "block"; },
              }),
              h("div", { class: "preview-overlay" },
                h("span", { class: "preview-pill" },
                  cam.state === "recording" ? h("span", { class: "rec-dot" }) : null,
                  `${cam.name} · ${isLive ? "LIVE MJPEG" : "SNAPSHOT"}`
                ),
                h("span", { class: "preview-pill", text: cam.armed ? "ARMED" : "DISARMED" })
              ),
              cam.audio_active ? h("div", { class: "preview-audio-dock" }, makeAudioControls(cam)) : null
            ] : h("div", { class: "disabled-banner" },
              icon("power"),
              h("div", { text: "Camera feed disabled" }),
              h("button", { class: "btn suggested", text: "Enable Camera", onclick: () => api("cameras.enable", { camera_id: cam.camera_id, enabled: true }).then(() => { toast("Camera enabled"); refreshData(); }) })
            )
          ),
          h("div", { class: "details-actions" },
            h("button", {
              class: "btn " + (isEnabled ? "" : "suggested"),
              onclick: () => api("cameras.enable", { camera_id: cam.camera_id, enabled: !isEnabled }).then(() => { toast(isEnabled ? "Camera disabled" : "Camera enabled"); refreshData(); }).catch(e => toast(e.message)),
            }, icon("power"), isEnabled ? "Disable Feed" : "Enable Feed"),
            h("button", {
              class: "btn " + (isLive ? "suggested" : ""),
              disabled: !isEnabled,
              onclick: () => {
                if (S.liveStream.has(cam.camera_id)) S.liveStream.delete(cam.camera_id);
                else S.liveStream.add(cam.camera_id);
                renderMain();
              },
            }, icon("play"), isLive ? "Live On" : "Live Stream"),
            h("button", { class: "btn", disabled: !isEnabled, onclick: () => openFullscreenCamera(cam.camera_id) }, icon("fullscreen"), "Fullscreen"),
            h("button", { class: "btn " + (inTile ? "suggested" : ""), onclick: () => toggleTile(cam.camera_id) }, icon("grid"), inTile ? "In Tile View" : "Add to Tile View"),
            h("button", {
              class: "btn",
              onclick: () => api("cameras.arm", { camera_id: cam.camera_id, armed: !cam.armed }).then(() => { toast(cam.armed ? "Disarmed" : "Armed"); refreshData(); }).catch(e => toast(e.message)),
            }, icon(cam.armed ? "shieldOff" : "shield"), cam.armed ? "Disarm" : "Arm"),
            h("button", { class: "btn", disabled: !isEnabled, onclick: () => api("cameras.snapshot", { camera_id: cam.camera_id, save_still: true }).then(() => { toast(cam.is_local ? "Snapshot saved" : "Snapshot queued on satellite"); refreshData(); }).catch(e => toast(e.message)) }, icon("snap"), "Snapshot"),
            h("button", { class: "btn", disabled: !isEnabled, onclick: () => api("cameras.record", { camera_id: cam.camera_id, duration_s: 10 }).then(() => { toast(cam.is_local ? "Recorded 10s clip" : "Record queued on satellite"); refreshData(); }).catch(e => toast(e.message)) }, icon("record"), "Record 10s"),
            cam.capture_mode === "continuous"
              ? h("button", { class: "btn suggested", disabled: !isEnabled, onclick: () => api("cameras.save_buffer", { camera_id: cam.camera_id }).then(() => { toast("Buffer save triggered"); refreshData(); }).catch(e => toast(e.message)) }, icon("buffer"), `Save Last ${Math.round(cam.pre_buffer_seconds || 30)}s`)
              : null,
            h("button", { class: "btn", onclick: () => openMaskEditor(cam.camera_id) }, icon("mask"), "Ignore Areas"),
            h("button", { class: "btn suggested", onclick: () => openCameraConfigDialog(cam.camera_id) }, icon("cog"), "Camera Settings"),
            !cam.is_local
              ? h("button", {
                  class: "btn destructive-text",
                  onclick: () => confirmDialog({
                    title: "Remove Satellite Camera",
                    message: `Remove satellite "${cam.name}" from this Host? Stored clips and stills will be kept.`,
                    confirmLabel: "Remove",
                    onConfirm: () => api("cameras.remove_node", { camera_id: cam.camera_id }).then(() => { toast("Satellite removed"); refreshData(); }).catch(e => toast(e.message)),
                  }),
                }, icon("trash"), "Remove")
              : null
          ),
          h("div", { class: "tiles" },
            h("div", { class: "tile" }, h("div", { class: "cap", text: "Resolution" }), h("div", { class: "val", text: cam.resolution || "-" })),
            h("div", { class: "tile" }, h("div", { class: "cap", text: "Capture Mode" }), h("div", { class: "val", text: fmtCaptureMode(cam.capture_mode) })),
            h("div", { class: "tile" }, h("div", { class: "cap", text: "Motion Area" }), h("div", { class: "val", text: `${((m.changed_ratio || 0) * 100).toFixed(2)}%` })),
            h("div", { class: "tile" }, h("div", { class: "cap", text: "Ignore Masks" }), h("div", { class: "val", text: String(cam.masks_count || 0) })),
            h("div", { class: "tile" }, h("div", { class: "cap", text: "Audio" }), h("div", { class: "val", text: cam.audio_active ? "On" : (cam.audio_enabled ? "No mic" : "Off") })),
            cam.cpu_temp_c !== null && cam.cpu_temp_c !== undefined
              ? h("div", { class: "tile" }, h("div", { class: "cap", text: "CPU Temp" }), h("div", { class: "val", text: `${cam.cpu_temp_c}°C` }))
              : h("div", { class: "tile" }, h("div", { class: "cap", text: "Mean Diff" }), h("div", { class: "val", text: (m.mean_diff || 0).toFixed(2) })),
            h("div", { class: "tile" }, h("div", { class: "cap", text: "Last Seen" }), h("div", { class: "val", text: fmtTime(cam.last_seen).split(" ")[1] || "-" }))
          )
        )
      )
    );
    wrap.append(card);
  }
}

// ------------------------------------------------------------------ Tile View (Multi-Cam Live Wall)
function renderTileView(wrap) {
  const tileIds = S.config?.webui?.tile_cameras || [];
  const camsById = new Map(S.cameras.map(c => [c.camera_id, c]));
  const tiledCams = tileIds.map(id => camsById.get(id)).filter(Boolean);

  const wallEl = h("div", { class: `tile-wall cols-${S.tileCols}` });

  const layoutBtns = [["auto", "Auto"], ["1", "1×1"], ["2", "2×2"], ["3", "3×3"]].map(([c, lbl]) =>
    h("button", {
      class: "btn " + (S.tileCols === c ? "suggested" : ""),
      text: lbl,
      onclick: () => { S.tileCols = c; localStorage.setItem("gander.tileCols", c); renderMain(); },
    })
  );

  wrap.append(h("div", { class: "section-bar" },
    h("span", { class: "section-title", text: `Live Tile Wall (${tiledCams.length})` }),
    h("div", { class: "linked" }, layoutBtns),
    h("button", {
      class: "btn " + (S.tileLive ? "suggested" : ""),
      onclick: () => { S.tileLive = !S.tileLive; renderMain(); },
    }, icon(S.tileLive ? "pause" : "play"), S.tileLive ? "Live" : "Paused"),
    h("button", {
      class: "btn",
      onclick: () => {
        if (wallEl.requestFullscreen) wallEl.requestFullscreen().catch(() => {});
      },
    }, icon("fullscreen"), "Fullscreen Wall"),
    h("span", { class: "spacer" }),
    h("button", { class: "btn", onclick: () => switchView("cameras") }, icon("cog"), "Manage Cameras")
  ));

  if (!tiledCams.length) {
    wrap.append(h("div", { class: "status-page" },
      icon("grid"),
      h("h1", { text: "Tile View is empty" }),
      h("p", { text: "Toggle \"Add Tile\" on any camera in the Cameras view to watch multiple cameras live here." }),
      h("div", { class: "section-bar" },
        h("button", {
          class: "btn suggested pill",
          text: "Add All Cameras",
          onclick: async () => {
            await api("cameras.set_tiles", { camera_ids: S.cameras.map(c => c.camera_id) });
            toast("Added all cameras to Tile View");
            refreshData();
          },
        }),
        h("button", { class: "btn pill", text: "Go to Cameras", onclick: () => switchView("cameras") })
      )
    ));
    return;
  }

  for (const cam of tiledCams) {
    const m = cam.last_metrics || {};
    const isEnabled = cam.enabled !== false;
    const tile = h("div", { class: "cam-tile" },
      isEnabled
        ? h("img", {
            src: snapUrl(cam.camera_id, S.tileLive),
            alt: cam.name,
            ondblclick: () => openFullscreenCamera(cam.camera_id),
          })
        : h("div", { class: "disabled-banner" },
            icon("power"),
            h("div", { text: `${cam.name} Disabled` }),
            h("button", { class: "btn suggested", text: "Enable", onclick: () => api("cameras.enable", { camera_id: cam.camera_id, enabled: true }).then(refreshData) })
          ),
      h("div", { class: "tile-top" },
        h("span", { class: "preview-pill" },
          cam.state === "recording" ? h("span", { class: "rec-dot" }) : null,
          `${cam.name} · ${!isEnabled ? "DISABLED" : (cam.online ? (S.tileLive ? "LIVE" : "PAUSED") : "OFFLINE")}`
        ),
        h("span", { class: "preview-pill numeric", text: isEnabled ? `${((m.changed_ratio || 0) * 100).toFixed(1)}%` : "OFF" })
      ),
      h("div", { class: "tile-bot" },
        h("div", { class: "tile-hud-actions" },
          iconBtn("power", isEnabled ? "Disable camera" : "Enable camera", () => api("cameras.enable", { camera_id: cam.camera_id, enabled: !isEnabled }).then(refreshData)),
          iconBtn(cam.armed ? "shield" : "shieldOff", cam.armed ? "Disarm" : "Arm", () => api("cameras.arm", { camera_id: cam.camera_id, armed: !cam.armed }).then(refreshData)),
          iconBtn("snap", "Snapshot", () => api("cameras.snapshot", { camera_id: cam.camera_id, save_still: true }).then(() => toast("Snapshot queued/saved"))),
          iconBtn("cog", "Settings", () => openCameraConfigDialog(cam.camera_id))
        ),
        makeAudioControls(cam),
        h("div", { class: "tile-hud-actions" },
          iconBtn("fullscreen", "Fullscreen", () => openFullscreenCamera(cam.camera_id)),
          iconBtn("close", "Remove from Tile View", () => toggleTile(cam.camera_id))
        )
      )
    );
    wallEl.append(tile);
  }
  wrap.append(wallEl);
}

// ------------------------------------------------------------------ Fullscreen Camera Viewer
function openFullscreenCamera(cameraId) {
  let currId = cameraId;
  let liveMode = true;
  let idleTimer = null;

  const overlay = h("div", { class: "fs-overlay", tabindex: "0" });
  const imgEl = h("img", { alt: "Fullscreen camera feed" });
  const titleEl = h("div", { class: "fs-title" });
  const subEl = h("div", { class: "fs-sub" });
  const liveBtn = h("button", { class: "btn suggested" });
  const armBtn = h("button", { class: "btn" });
  const audioSlot = h("span");

  const findCam = () => S.cameras.find(c => c.camera_id === currId) || S.cameras[0];

  const syncView = () => {
    const cam = findCam();
    if (!cam) return;
    currId = cam.camera_id;
    imgEl.src = snapUrl(currId, liveMode);
    setText(titleEl, cam.name);
    setText(subEl, `${fmtBackend(cam.backend)} · ${cam.resolution} · ${cam.enabled === false ? "Disabled" : (!cam.armed ? "Disarmed" : fmtState(cam.state))}`);
    liveBtn.className = "btn " + (liveMode ? "suggested" : "");
    liveBtn.innerHTML = "";
    liveBtn.append(icon(liveMode ? "pause" : "play"), liveMode ? "Live MJPEG" : "Snapshot");
    armBtn.className = "btn " + (cam.armed ? "success" : "");
    armBtn.innerHTML = "";
    armBtn.append(icon(cam.armed ? "shield" : "shieldOff"), cam.armed ? "Armed" : "Disarmed");
    audioSlot.innerHTML = "";
    const ctl = makeAudioControls(cam, syncView);
    if (ctl) audioSlot.append(ctl);
  };

  const resetIdle = () => {
    overlay.classList.remove("idle");
    clearTimeout(idleTimer);
    idleTimer = setTimeout(() => overlay.classList.add("idle"), 3200);
  };

  const stepCam = (delta) => {
    if (S.cameras.length < 2) return;
    const idx = S.cameras.findIndex(c => c.camera_id === currId);
    const next = (idx + delta + S.cameras.length) % S.cameras.length;
    currId = S.cameras[next].camera_id;
    syncView();
  };

  const closeFs = () => {
    clearTimeout(idleTimer);
    document.removeEventListener("keydown", onKey);
    document.removeEventListener("fullscreenchange", onFsChange);
    if (document.fullscreenElement === overlay && document.exitFullscreen) {
      document.exitFullscreen().catch(() => {});
    }
    overlay.remove();
  };

  const onFsChange = () => {
    // Keep overlay usable even if user exits browser fullscreen via browser UI
  };

  const onKey = (e) => {
    resetIdle();
    if (e.key === "Escape") closeFs();
    else if (e.key === "ArrowLeft") stepCam(-1);
    else if (e.key === "ArrowRight") stepCam(1);
    else if (e.key.toLowerCase() === "s") api("cameras.snapshot", { camera_id: currId, save_still: true }).then(() => toast("Snapshot saved"));
    else if (e.key.toLowerCase() === "m") { const cam = findCam(); if (cam?.audio_active) { toggleCameraAudio(currId); syncView(); } }
  };

  liveBtn.onclick = () => { liveMode = !liveMode; syncView(); };
  armBtn.onclick = async () => {
    const cam = findCam();
    await api("cameras.arm", { camera_id: currId, armed: !cam.armed });
    await refreshData();
    syncView();
  };

  const topBar = h("div", { class: "fs-bar top" },
    S.cameras.length > 1 ? h("button", { class: "btn", onclick: () => stepCam(-1) }, icon("prev")) : null,
    h("div", {}, titleEl, subEl),
    S.cameras.length > 1 ? h("button", { class: "btn", onclick: () => stepCam(1) }, icon("next")) : null,
    h("span", { class: "spacer" }),
    liveBtn,
    h("button", { class: "btn", onclick: closeFs }, icon("unfullscreen"), "Exit")
  );

  const botBar = h("div", { class: "fs-bar bottom" },
    armBtn,
    audioSlot,
    h("button", { class: "btn", onclick: () => api("cameras.snapshot", { camera_id: currId, save_still: true }).then(() => toast("Snapshot saved")) }, icon("snap"), "Snapshot (S)"),
    h("button", { class: "btn", onclick: () => api("cameras.record", { camera_id: currId, duration_s: 10 }).then(() => toast("10s recording started")) }, icon("record"), "Record 10s"),
    h("button", { class: "btn", onclick: () => api("cameras.save_buffer", { camera_id: currId }).then(() => toast("Ring buffer saved")).catch(e => toast(e.message)) }, icon("buffer"), "Save Buffer"),
    h("button", { class: "btn", onclick: () => { closeFs(); openMaskEditor(currId); } }, icon("mask"), "Ignore Areas"),
    h("button", { class: "btn", onclick: () => { closeFs(); openCameraConfigDialog(currId); } }, icon("cog"), "Settings")
  );

  overlay.append(imgEl, topBar, botBar);
  overlay.addEventListener("mousemove", resetIdle);
  overlay.addEventListener("pointerdown", resetIdle);
  document.addEventListener("keydown", onKey);
  document.addEventListener("fullscreenchange", onFsChange);
  document.body.append(overlay);
  syncView();
  resetIdle();
  overlay.focus();
  if (overlay.requestFullscreen) overlay.requestFullscreen().catch(() => {});
}

// ------------------------------------------------------------------ Unified Per-Camera Config Dialog (Host & Dumb!)
async function openCameraConfigDialog(cameraId) {
  let payload;
  try {
    payload = await api("cameras.get_config", { camera_id: cameraId });
  } catch (e) {
    toast(`Failed to load camera config: ${e.message}`);
    return;
  }

  const draft = JSON.parse(JSON.stringify(payload.config || {}));
  draft.node = draft.node || {};
  draft.camera = draft.camera || {};
  draft.motion = draft.motion || {};
  draft.recording = draft.recording || {};
  draft.storage = draft.storage || {};
  draft.qr = draft.qr || { enabled: false, scan_interval: 2.0, rules: [] };
  draft.schedule = draft.schedule || { enabled: false, grid: Array(7).fill("1".repeat(24)) };

  const caps = payload.capabilities || {};
  const isLocal = !!payload.is_local;
  let tab = "camera";
  let query = "";

  const tabs = [
    ["general", "General", "nodes"],
    ["camera", "Camera & Image", "cam"],
    ["motion", "Motion & Masks", "motion"],
    ["recording", "Recording", "buffer"],
    ["qr", "QR Rules", "qr"],
  ];

  const tabsEl = h("div", { class: "prefs-tabs" });
  const bodyEl = h("div");
  const searchInp = h("input", { class: "entry", placeholder: "Search camera settings…", oninput: () => { query = searchInp.value.trim().toLowerCase(); drawTab(); } });

  const pr = (t, s, c) => {
    const row = prefRow(t, s, c);
    row.dataset.q = `${t} ${s || ""}`.toLowerCase();
    return row;
  };
  const renderGroup = (title, desc, rows, opts = {}) => {
    const filtered = !query ? rows : rows.filter(r => r.dataset.q.includes(query));
    if (!filtered.length) return null;
    return h("div", { class: "group" + (opts.dimmed ? " group-dimmed" : "") },
      h("div", { class: "group-title", text: title }),
      desc ? h("div", { class: "group-desc", text: desc }) : null,
      opts.banner ? h("div", { class: "inline-banner info", style: "margin-bottom:10px" }, icon("alert"), h("div", { text: opts.banner })) : null,
      h("div", { class: "boxed-list" }, filtered)
    );
  };

  const devChoices = (caps.v4l2_devices || []);
  const devControl = devChoices.length
    ? makeSelect([...new Set([draft.camera.device || "/dev/video0", ...devChoices])].map(d => [d, d]), draft.camera.device || "/dev/video0", v => draft.camera.device = v)
    : h("input", { class: "entry mono", value: draft.camera.device || "/dev/video0", oninput: e => draft.camera.device = e.target.value });

  const sections = () => {
    const isPoll = (draft.recording.capture_mode || "poll") === "poll";
    return {
      general: [
        renderGroup(isLocal ? "Host Camera Identity" : "Satellite Camera Identity",
          isLocal ? "Applies immediately to this Host camera." : "Changes are pushed to the Satellite on its next heartbeat.", [
            pr("Camera Name", "Display name in UI & Ward captions", h("input", { class: "entry", value: draft.node.camera_name || payload.name, oninput: e => draft.node.camera_name = e.target.value })),
            pr("Armed", "Enable motion-triggered recording", makeSwitch(draft.node.armed !== false, v => draft.node.armed = v)),
            !isLocal ? pr("Sync Interval (s)", "Seconds between Satellite heartbeats to Host", makeSpin(draft.node.sync_interval ?? 15, 2, 300, 1, v => draft.node.sync_interval = v)) : null,
          ].filter(Boolean)),
        renderGroup("Weekly Arming Schedule", "Click or drag across hours to paint armed (blue) and disarmed periods.", [
          pr("Enable Schedule", "Restrict motion triggers to active hours", makeSwitch(!!draft.schedule.enabled, v => draft.schedule.enabled = v)),
          h("div", { class: "row", "data-q": "schedule grid hours presets" }, buildScheduleWidget(draft.schedule)),
        ]),
      ],
      camera: [
        renderGroup("Capture Device", `Reported backend: ${fmtBackend(caps.backend || draft.camera.backend || "auto")}${caps.rpicam_available ? " (rpicam detected)" : ""}`, [
          pr("Enable Camera", "Turn camera feed & rolling buffer on or off", makeSwitch(draft.camera.enabled !== false, v => draft.camera.enabled = v)),
          pr("Backend", "Auto, USB V4L2, or Raspberry Pi CSI (rpicam)", makeSelect([["auto", "Auto"], ["v4l2", "V4L2 (USB Webcam)"], ["rpicam", "rpicam (Raspberry Pi CSI)"]], draft.camera.backend || "auto", v => draft.camera.backend = v)),
          pr("V4L2 Device", "Discovered video devices on this node", devControl),
          pr("Input Format", "V4L2 pixel format", makeSelect([["mjpeg", "MJPEG"], ["yuyv422", "YUYV 4:2:2"]], draft.camera.input_format || "mjpeg", v => draft.camera.input_format = v)),
          pr("Width (px)", "Capture width in pixels", makeSpin(draft.camera.width ?? 1280, 320, 3840, 160, v => draft.camera.width = v)),
          pr("Height (px)", "Capture height in pixels", makeSpin(draft.camera.height ?? 720, 240, 2160, 120, v => draft.camera.height = v)),
          pr("Framerate (fps)", "Frames per second", makeSpin(draft.camera.framerate ?? 30, 5, 60, 5, v => draft.camera.framerate = v)),
          pr("Warmup Frames", "AE settle frames per snapshot", makeSpin(draft.camera.warmup_frames ?? 10, 0, 60, 1, v => draft.camera.warmup_frames = v)),
        ]),
        renderGroup("Orientation & Image Tuning", "Rotation, flips, and color controls work on both V4L2 and rpicam.", [
          pr("Rotation", "Sensor rotation", makeSelect([[0, "0°"], [90, "90°"], [180, "180°"], [270, "270°"]], draft.camera.rpicam_rotation ?? 0, v => draft.camera.rpicam_rotation = Number(v))),
          pr("Horizontal Flip", "Mirror image horizontally", makeSwitch(!!draft.camera.rpicam_hflip, v => draft.camera.rpicam_hflip = v)),
          pr("Vertical Flip", "Flip image vertically", makeSwitch(!!draft.camera.rpicam_vflip, v => draft.camera.rpicam_vflip = v)),
          pr("Brightness", "-1.0 to 1.0 (default 0.0)", makeSpin(draft.camera.brightness ?? 0.0, -1.0, 1.0, 0.05, v => draft.camera.brightness = v)),
          pr("Contrast", "0.0 to 2.0 (default 1.0)", makeSpin(draft.camera.contrast ?? 1.0, 0.0, 2.0, 0.1, v => draft.camera.contrast = v)),
          pr("Saturation", "0.0 to 2.0 (default 1.0)", makeSpin(draft.camera.saturation ?? 1.0, 0.0, 2.0, 0.1, v => draft.camera.saturation = v)),
          pr("Sharpness", "0.0 to 2.0 (default 1.0)", makeSpin(draft.camera.sharpness ?? 1.0, 0.0, 2.0, 0.1, v => draft.camera.sharpness = v)),
        ]),
        renderGroup("Raspberry Pi CSI (rpicam) Controls", caps.rpicam_available ? "Native ISP controls supported by this node." : "Applied when backend is rpicam (Pi CSI camera).", [
          pr("White Balance (AWB)", "Auto white balance preset", makeSelect([["auto", "Auto"], ["incandescent", "Incandescent"], ["tungsten", "Tungsten"], ["fluorescent", "Fluorescent"], ["indoor", "Indoor"], ["daylight", "Daylight"], ["cloudy", "Cloudy"]], draft.camera.rpicam_awb || "auto", v => draft.camera.rpicam_awb = v)),
          pr("Autofocus Mode", "Camera Module 3 autofocus", makeSelect([["continuous", "Continuous"], ["auto", "Auto"], ["manual", "Manual"], ["none", "None"]], draft.camera.rpicam_autofocus_mode || "continuous", v => draft.camera.rpicam_autofocus_mode = v)),
          pr("HDR", "High dynamic range", makeSwitch(!!draft.camera.rpicam_hdr, v => draft.camera.rpicam_hdr = v)),
          pr("Exposure (EV)", "-2.0 to 2.0 stops", makeSpin(draft.camera.ev ?? 0.0, -2.0, 2.0, 0.25, v => draft.camera.ev = v)),
          pr("Denoise", "ISP denoise mode", makeSelect([["auto", "Auto"], ["off", "Off"], ["cdn_fast", "Fast"], ["cdn_hq", "High Quality"]], draft.camera.denoise || "auto", v => draft.camera.denoise = v)),
          pr("Camera Index", "0 = CAM0, 1 = CAM1", makeSpin(draft.camera.rpicam_camera_index ?? 0, 0, 3, 1, v => draft.camera.rpicam_camera_index = v)),
        ]),
        renderGroup("Audio & Microphone", `${(caps.audio_sources || []).length} capture source(s) detected on this node.`, [
          pr("Enable Audio", "Record AAC audio in clips and enable live audio controls", makeSwitch(draft.camera.audio_enabled !== false, v => draft.camera.audio_enabled = v)),
          pr("Audio Backend", "Capture subsystem", makeSelect([["auto", "Auto"], ["pulse", "PulseAudio / PipeWire"], ["alsa", "ALSA"]], draft.camera.audio_backend || "auto", v => draft.camera.audio_backend = v)),
          pr("Audio Source", "Select auto-detect or a specific microphone", makeSelect(
            [["auto", "Auto-detect"], ...(caps.audio_sources || []).map(s => [s.id, s.label])],
            draft.camera.audio_device || "auto",
            v => draft.camera.audio_device = v
          )),
          pr("Audio Bitrate (kbps)", "AAC/MP3 encoding bitrate", makeSelect([["64k", "64 kbps"], ["96k", "96 kbps"], ["128k", "128 kbps"], ["192k", "192 kbps"]], draft.camera.audio_bitrate || "96k", v => draft.camera.audio_bitrate = v)),
          pr("Sample Rate (Hz)", "Capture sample rate", makeSelect([[16000, "16000 Hz"], [22050, "22050 Hz"], [44100, "44100 Hz"], [48000, "48000 Hz"]], draft.camera.audio_sample_rate || 44100, v => draft.camera.audio_sample_rate = Number(v))),
          pr("Microphone Gain", "Software volume multiplier (0.1–4.0)", makeSpin(draft.camera.audio_gain ?? 1.0, 0.1, 4.0, 0.1, v => draft.camera.audio_gain = v)),
        ]),
      ],
      motion: [
        renderGroup("Sensitivity & Exclusion Masks", "Ignore areas prevent false triggers from trees, clocks, or traffic.", [
          pr("Poll Interval (s)", "Seconds between standby snapshots", makeSpin(draft.motion.poll_interval ?? 15, 1, 300, 1, v => draft.motion.poll_interval = v)),
          pr("Pixel Threshold", "Per-pixel diff (0–255)", makeSpin(draft.motion.pixel_threshold ?? 12, 1, 100, 1, v => draft.motion.pixel_threshold = v)),
          pr("Area Threshold", "Fraction of pixels changed (0.01 = 1%)", makeSpin(draft.motion.motion_area_threshold ?? 0.01, 0.001, 1, 0.002, v => draft.motion.motion_area_threshold = v)),
          pr("Brightness Jump", "Sudden lighting/occlusion jump", makeSpin(draft.motion.brightness_jump_threshold ?? 45, 5, 255, 5, v => draft.motion.brightness_jump_threshold = v)),
          pr("Gaussian Blur", "Noise smoothing radius", makeSpin(draft.motion.blur_radius ?? 2.0, 0, 8, 0.5, v => draft.motion.blur_radius = v)),
          pr("Exclusion Masks", `${(draft.motion.masks || []).length} region(s) configured`, h("button", { class: "btn suggested", text: "Edit Masks…", onclick: () => { dlg.close(); openMaskEditor(cameraId); } })),
        ]),
        renderGroup("Advanced Analysis", "Downscaled frame dimensions and in-recording motion check thresholds.", [
          pr("Analysis Width (px)", "Downscaled width for diff comparison", makeSpin(draft.motion.analysis_width ?? 320, 64, 1280, 32, v => draft.motion.analysis_width = v)),
          pr("Analysis Height (px)", "Downscaled height for diff comparison", makeSpin(draft.motion.analysis_height ?? 180, 48, 720, 18, v => draft.motion.analysis_height = v)),
          pr("In-Recording Check FPS (fps)", "Frame rate for motion checks while recording", makeSpin(draft.recording.record_check_fps ?? 1.0, 0.2, 10, 0.2, v => draft.recording.record_check_fps = v)),
          pr("In-Recording Pixel Threshold", "Per-pixel diff threshold during recording", makeSpin(draft.recording.record_pixel_threshold ?? 10.0, 1, 100, 1, v => draft.recording.record_pixel_threshold = v)),
          pr("In-Recording Area Threshold", "Fraction of pixels changed to extend clip", makeSpin(draft.recording.record_motion_area_threshold ?? 0.008, 0.001, 1, 0.002, v => draft.recording.record_motion_area_threshold = v)),
        ]),
      ],
      recording: [
        renderGroup("Capture Mode", "Interval Poll turns the camera LED off between checks; Continuous Buffer keeps a rolling pre-roll.", [
          pr("Capture Mode", "Interval Poll or Continuous Buffer", makeSelect([["poll", "Interval Poll"], ["continuous", "Continuous Buffer"]], draft.recording.capture_mode || "poll", v => { draft.recording.capture_mode = v; drawTab(); })),
        ]),
        renderGroup("Continuous Ring Buffer", "Pre-roll and micro-segment settings for Continuous Buffer mode.", [
          pr("Pre-Buffer (s)", "Seconds kept before trigger", makeSpin(draft.recording.pre_buffer_seconds ?? 30, 5, 300, 5, v => draft.recording.pre_buffer_seconds = v)),
          pr("Segment Size (s)", "Ring micro-segment duration", makeSpin(draft.recording.segment_seconds ?? 5, 1, 30, 1, v => draft.recording.segment_seconds = v)),
          pr("Sliding Window Chunk (s)", "Max chunk length during long motion", makeSpin(draft.recording.sliding_window_chunk_seconds ?? 60, 10, 600, 10, v => draft.recording.sliding_window_chunk_seconds = v)),
          pr("Continuous Analysis (fps)", "Frame rate for live motion detection", makeSpin(draft.recording.continuous_check_fps ?? 1.0, 0.2, 5, 0.2, v => draft.recording.continuous_check_fps = v)),
        ], {
          dimmed: isPoll,
          banner: isPoll ? "Capture Mode is set to Interval Poll. Switch to Continuous Buffer above for these settings to take effect." : null,
        }),
        renderGroup("Clip Timing & H.264 Encoding", "", [
          pr("Min Record (s)", "Minimum clip duration", makeSpin(draft.recording.min_record_seconds ?? 5, 1, 60, 1, v => draft.recording.min_record_seconds = v)),
          pr("Stillness Timeout (s)", "Stop after N quiet seconds", makeSpin(draft.recording.no_motion_timeout ?? 15, 1, 120, 1, v => draft.recording.no_motion_timeout = v)),
          pr("Max Record (s)", "Hard cap per clip", makeSpin(draft.recording.max_record_seconds ?? 120, 5, 600, 5, v => draft.recording.max_record_seconds = v)),
          pr("H.264 CRF", "Quality (lower = sharper)", makeSpin(draft.recording.video_crf ?? 26, 16, 40, 1, v => draft.recording.video_crf = v)),
          pr("Encoder Preset", "CPU speed vs compression tradeoff", makeSelect([["ultrafast", "ultrafast"], ["superfast", "superfast"], ["veryfast", "veryfast"], ["faster", "faster"], ["fast", "fast"], ["medium", "medium"]], draft.recording.video_preset || "veryfast", v => draft.recording.video_preset = v)),
          pr("Max Bitrate", "e.g. 1500k", h("input", { class: "entry mono", value: draft.recording.video_maxrate || "1500k", oninput: e => draft.recording.video_maxrate = e.target.value })),
          pr("Save Still on Motion", "Capture JPEG alongside each video", makeSwitch(draft.storage.save_still_on_motion !== false, v => draft.storage.save_still_on_motion = v)),
        ]),
      ],
      qr: [
        renderGroup("QR Triggers for This Camera", `Decoder: ${caps.qr_backend || "unknown"}`, [
          pr("Enable QR Scanning", "Scan frames for matching QR codes", makeSwitch(!!draft.qr.enabled, v => draft.qr.enabled = v)),
          pr("Scan Interval (s)", "Interval in Continuous Buffer mode", makeSpin(draft.qr.scan_interval ?? 2.0, 0.5, 60, 0.5, v => draft.qr.scan_interval = v)),
          pr("Rules Count", `${(draft.qr.rules || []).length} rule(s)`, h("button", { class: "btn suggested", text: "Add Rule…", onclick: () => {
            openQRRuleDialog(null, (saved) => {
              draft.qr.rules = draft.qr.rules || [];
              if (!saved.id) saved.id = `qr-${Date.now().toString(36)}`;
              draft.qr.rules.push(saved);
              drawTab();
            });
          } })),
          ...(draft.qr.rules || []).map((rule, idx) =>
            pr(rule.name || `Rule ${idx + 1}`, `${rule.key ? rule.key + "=" : "(exact) "}${rule.value || "*"} → ${rule.action_type}`,
              h("div", { style: "display:flex;gap:6px;align-items:center" },
                iconBtn("edit", "Edit rule", () => openQRRuleDialog(rule, (updated) => {
                  draft.qr.rules[idx] = updated;
                  drawTab();
                })),
                makeSwitch(!!rule.enabled, v => rule.enabled = v),
                iconBtn("trash", "Remove rule", () => { draft.qr.rules.splice(idx, 1); drawTab(); }, "destructive-text")
              )
            )
          ),
        ]),
      ],
    };
  };

  const drawTab = () => {
    tabsEl.innerHTML = "";
    tabs.forEach(([id, label, ic]) => {
      tabsEl.append(h("button", { class: tab === id && !query ? "active" : "", onclick: () => { tab = id; query = ""; searchInp.value = ""; drawTab(); } }, icon(ic), h("span", { text: label })));
    });
    bodyEl.innerHTML = "";
    const all = sections();
    const list = query ? Object.values(all).flat() : (all[tab] || []);
    list.filter(Boolean).forEach(g => bodyEl.append(g));
  };
  drawTab();

  const dlg = openDialog({
    title: `Camera Settings: ${payload.name}`,
    width: 720,
    body: h("div", {}, h("div", { class: "prefs-search", style: "padding:0 0 12px" }, searchInp), bodyEl),
    footer: [
      { label: "Cancel", fn: (c) => c() },
      { label: isLocal ? "Save & Apply" : "Push to Satellite", cls: "suggested", fn: async (c) => {
        try {
          await api("cameras.save_config", { camera_id: cameraId, config: draft });
          toast(isLocal ? "Camera settings applied" : "Settings queued for satellite");
          c();
          refreshData();
        } catch (e) { toast(`Save failed: ${e.message}`); }
      } },
    ],
  });
  dlg.dialog.insertBefore(tabsEl, dlg.dialog.querySelector(".dbody"));
}

// ------------------------------------------------------------------ Setup Satellite / Dumb Mode Dialog
async function openClusterSetupDialog() {
  let info;
  try {
    info = await api("cluster.setup_info");
  } catch (e) {
    toast(e.message);
    return;
  }
  const curMode = S.config?.node?.mode || "host";
  const hostInp = h("input", { class: "entry mono", value: S.config?.node?.host_url || "", placeholder: "http://192.168.1.50:8420" });
  const tokInp = h("input", { class: "entry mono", value: S.config?.node?.cluster_token || "", placeholder: "Paste Host cluster token" });
  const idInp = h("input", { class: "entry mono", value: S.config?.node?.camera_id || "", placeholder: S.config?.node?.effective_camera_id || "pi-cam-01" });
  const nameInp = h("input", { class: "entry", value: S.config?.node?.camera_name || "", placeholder: "Porch Pi" });

  const body = h("div", {},
    h("div", { class: "group" },
      h("div", { class: "group-title", text: "1. Connect a Satellite Camera to This Host" }),
      h("div", { class: "group-desc", text: "On the Satellite camera (configured with mode = \"dumb\"), put this into config.toml and start gander. It will appear here automatically for live view and remote settings." }),
      h("div", { class: "boxed-list", style: "margin-bottom:10px" },
        prefRow("Host URL(s)", "Reachable on your LAN", h("span", { class: "value mono", text: (info.urls || []).join(", ") || "-" })),
        prefRow("Cluster Token", "Shared authentication token", h("div", { style: "display:flex;gap:6px;align-items:center" },
          h("span", { class: "value mono", text: info.cluster_token || "(none)" }),
          iconBtn("copy", "Copy token", () => { navigator.clipboard?.writeText(info.cluster_token || ""); toast("Token copied"); })
        ))
      ),
      h("pre", { class: "code-box", text: info.sample_config_toml })
    ),
    h("div", { class: "group" },
      h("div", { class: "group-title", text: "2. Or Switch This Device to Satellite Mode" }),
      h("div", { class: "group-desc", text: `Current node role: ${curMode === "dumb" ? "Satellite (dumb mode)" : "Host"}. Point this device at another Host camera to offload storage and Ward delivery.` }),
      h("div", { class: "boxed-list" },
        prefRow("Host URL", "Address of the Host Gander", hostInp),
        prefRow("Cluster Token", "Token from Host Preferences", tokInp),
        prefRow("Camera ID", "Unique ID on Host", idInp),
        prefRow("Camera Name", "Friendly label", nameInp)
      )
    )
  );

  openDialog({
    title: "Pair Satellite Camera",
    width: 680,
    body,
    footer: [
      { label: "Close", fn: c => c() },
      curMode === "dumb"
        ? { label: "Switch Back to Host", fn: async (c) => { await api("config.update", { node: { mode: "host" } }); toast("Switched to Host mode"); c(); refreshData(); } }
        : null,
      { label: "Switch This Node to Satellite", cls: "suggested", fn: async (c) => {
        if (!hostInp.value.trim()) { toast("Enter Host URL first"); return; }
        await api("config.update", {
          node: {
            mode: "dumb",
            host_url: hostInp.value.trim(),
            cluster_token: tokInp.value.trim(),
            camera_id: idInp.value.trim(),
            camera_name: nameInp.value.trim(),
          },
        });
        toast("Switched to Satellite mode");
        c();
        refreshData();
      } },
    ].filter(Boolean),
  });
}

// ------------------------------------------------------------------ Media, QR, Activity, Mask Editor
function renderMediaView(wrap, kind) {
  const camOpts = [["", "All cameras"], ...S.cameras.map(c => [c.camera_id, c.name])];
  const totalBytes = S.media.reduce((acc, it) => acc + (Number(it.size_bytes) || 0), 0);
  const unitWord = kind === "video" ? (S.media.length === 1 ? "clip" : "clips") : (S.media.length === 1 ? "still" : "stills");
  wrap.append(h("div", { class: "section-bar" },
    h("span", { class: "section-title", text: kind === "video" ? "Recorded Clips" : "Saved Stills" }),
    h("span", { class: "summary-pill", text: `${S.media.length} ${unitWord} · ${fmtSize(totalBytes)}` }),
    makeSelect(camOpts, S.mediaCamFilter, (v) => { S.mediaCamFilter = v; refreshData(); }),
    h("span", { class: "spacer" }),
    h("button", {
      class: "btn",
      onclick: () => confirmDialog({
        title: "Prune Old Media",
        message: "Remove recordings and stills that exceed retention limits or storage quotas?",
        confirmLabel: "Prune",
        onConfirm: () => api("media.prune").then(r => { toast(`Pruned ${r.removed} item(s)`); refreshData(); }).catch(e => toast(e.message)),
      }),
    }, icon("trash"), "Prune")
  ));

  if (!S.media.length) {
    wrap.append(h("div", { class: "status-page" }, icon(kind === "video" ? "film" : "image"), h("h1", { text: `No ${kind === "video" ? "recordings" : "stills"} yet` }), h("p", { text: "Motion-triggered and manual captures will appear here." })));
    return;
  }
  const grid = h("div", { class: "media-grid" });
  for (const item of S.media) {
    const thumb = h("div", { class: "media-thumb", onclick: () => openMediaPlayer(item) },
      kind === "still"
        ? h("img", { src: mediaUrl(item.id), loading: "lazy", alt: item.filename })
        : [h("div", { class: "play-badge" }, icon("play")), h("span", { class: "dur-tag", text: fmtDur(item.duration_s) })]
    );
    grid.append(h("div", { class: "media-card" },
      thumb,
      h("div", { class: "media-body" },
        h("div", { class: "media-title", text: item.filename }),
        h("div", { class: "media-meta" },
          h("span", { class: "badge", text: item.camera_name || item.camera_id }),
          h("span", { class: "badge dim-badge", text: item.trigger_reason }),
          item.sent_via_ward ? h("span", { class: "badge ok", text: "Sent" }) : null
        ),
        h("div", { class: "caption dim numeric", text: `${fmtTime(item.created_at)} · ${fmtSize(item.size_bytes)}` }),
        h("div", { class: "media-actions" },
          h("button", { class: "btn flat", onclick: () => openMediaPlayer(item) }, icon("play"), kind === "video" ? "Play" : "View"),
          iconBtn("send", "Send via Ward", () => api("media.send_ward", { id: item.id }).then(() => { toast("Sent via Ward"); refreshData(); }).catch(e => toast(e.message))),
          h("a", { class: "btn flat icon-only", href: mediaUrl(item.id, true), title: "Download" }, icon("download")),
          iconBtn("trash", "Delete", () => confirmDialog({
            title: "Delete Media",
            message: `Permanently delete "${item.filename}"?`,
            confirmLabel: "Delete",
            onConfirm: () => api("media.delete", { id: item.id }).then(() => { toast("Deleted"); refreshData(); }).catch(e => toast(e.message)),
          }), "destructive-text")
        )
      )
    ));
  }
  wrap.append(grid);
}

function openMediaPlayer(item) {
  const isVid = item.kind === "video";
  const body = h("div", {},
    isVid
      ? h("video", { class: "modal-player", controls: true, autoplay: true, src: mediaUrl(item.id) })
      : h("img", { class: "modal-still", src: mediaUrl(item.id), alt: item.filename }),
    h("div", { class: "caption dim", style: "margin-top:10px", text: `${item.caption || item.filename} · ${fmtTime(item.created_at)} · ${fmtSize(item.size_bytes)}` })
  );
  openDialog({
    title: item.filename,
    width: 820,
    body,
    footer: [
      { label: "Send via Ward", cls: "suggested", fn: (close) => { api("media.send_ward", { id: item.id }).then(() => { toast("Sent via Ward"); refreshData(); close(); }).catch(e => toast(e.message)); } },
      { label: "Delete", cls: "destructive", fn: (close) => confirmDialog({
        title: "Delete Media",
        message: `Permanently delete "${item.filename}"?`,
        confirmLabel: "Delete",
        onConfirm: () => api("media.delete", { id: item.id }).then(() => { toast("Deleted"); refreshData(); close(); }).catch(e => toast(e.message)),
      }) },
      { label: "Close", fn: (close) => close() },
    ],
  });
}

function renderQRView(wrap) {
  const qrOn = !!(S.config?.qr?.enabled);
  wrap.append(h("div", { class: "section-bar" },
    h("span", { class: "section-title", text: "QR Code Triggers" }),
    h("span", { class: "badge " + (S.status?.qr_backend !== "none" ? "ok" : "warn"), text: `decoder: ${S.status?.qr_backend || "none"}` }),
    h("span", { class: "spacer" }),
    h("button", { class: "btn suggested", onclick: () => openQRRuleDialog(null) }, icon("add"), "Add Rule")
  ));

  wrap.append(h("div", { class: "group" },
    h("div", { class: "boxed-list" },
      prefRow("Enable QR Code Scanning", "Scan frames for matching key/value QR codes and execute actions",
        makeSwitch(qrOn, async (val) => { await api("config.update", { qr: { enabled: val } }); refreshData(); }))
    )
  ));

  const list = h("div", { class: "boxed-list" });
  if (!S.qrRules.length) {
    list.append(h("div", { class: "row" }, h("div", { class: "rtext" }, h("div", { class: "rtitle dim", text: "No QR rules configured yet." }), h("div", { class: "rsub", text: "Example: key='action', value='disarm', or key='cmd', value='gate' running a custom shell script." }))));
  } else {
    for (const rule of S.qrRules) {
      list.append(h("div", { class: "row" },
        h("div", { class: "rtext" },
          h("div", { class: "rtitle" }, rule.name, " ", h("span", { class: "badge", text: rule.action_type })),
          h("div", { class: "rsub mono", text: `${rule.key ? rule.key + "=" : "(exact) "}${rule.value || "*"} · cooldown ${rule.cooldown_seconds}s${rule.command ? " · $ " + rule.command : ""}` })
        ),
        h("div", { class: "suffix" },
          h("button", { class: "btn", text: "Test", onclick: () => api("qr.test_rule", { id: rule.id }).then(r => toast(`Rule '${rule.name}': ${r.ok ? "OK" : "FAILED"} ${r.stderr || r.stdout}`)).catch(e => toast(e.message)) }),
          iconBtn("edit", "Edit rule", () => openQRRuleDialog(rule)),
          iconBtn("trash", "Delete rule", () => confirmDialog({
            title: "Delete QR Rule",
            message: `Delete QR rule "${rule.name || rule.id}"?`,
            confirmLabel: "Delete",
            onConfirm: () => api("qr.delete_rule", { id: rule.id }).then(() => { toast("Rule deleted"); refreshData(); }).catch(e => toast(e.message)),
          }), "destructive-text"),
          makeSwitch(rule.enabled, async (val) => {
            await api("qr.save_rule", { ...rule, enabled: val });
            refreshData();
          })
        )
      ));
    }
  }
  wrap.append(h("div", { class: "group" }, list));

  if (S.events.length) {
    wrap.append(h("div", { class: "group-title", text: "Recent QR Executions" }));
    const evList = h("div", { class: "boxed-list" });
    for (const ev of S.events.slice(0, 20)) {
      evList.append(h("div", { class: "row" },
        h("div", { class: "rtext" },
          h("div", { class: "rtitle", text: ev.message }),
          h("div", { class: "rsub", text: `${fmtTime(ev.timestamp)} · ${ev.camera_name || ev.camera_id}` })
        ),
        h("span", { class: "badge " + (ev.level === "info" ? "ok" : "err"), text: ev.level })
      ));
    }
    wrap.append(evList);
  }
}

function openQRRuleDialog(existing, onSave = null) {
  const r = existing ? { ...existing } : {
    id: "", name: "", enabled: true, key: "action", value: "",
    action_type: "command", command: "", cooldown_seconds: 30, timeout_seconds: 30, notify_xmpp: true,
  };
  const nameInp = h("input", { class: "entry", value: r.name, placeholder: "e.g. Disarm Badge" });
  const keyInp = h("input", { class: "entry mono", value: r.key, placeholder: "blank = exact match" });
  const valInp = h("input", { class: "entry mono", value: r.value, placeholder: "e.g. disarm or secret123" });
  const cmdArea = h("textarea", { class: "text", placeholder: "e.g. /usr/local/bin/open-gate.sh \"$GANDER_QR_VALUE\"" }, r.command || "");
  const cmdGroup = h("div", { class: "group" },
    h("div", { class: "group-title", text: "Custom Command" }),
    cmdArea,
    h("div", { class: "caption dim mono", style: "margin-top:6px", text: "Exported env vars: GANDER_QR_RAW, GANDER_QR_KEY, GANDER_QR_VALUE, GANDER_CAMERA_ID, GANDER_RULE_NAME, GANDER_TIMESTAMP" })
  );
  const toggleCmd = () => cmdGroup.classList.toggle("hidden", r.action_type !== "command");
  const actionSel = makeSelect([
    ["command", "Custom Shell Command"],
    ["arm", "Arm Camera"],
    ["disarm", "Disarm Camera"],
    ["toggle_arm", "Toggle Arm/Disarm"],
    ["record_clip", "Record Clip"],
    ["save_buffer", "Save Ring Buffer"],
    ["send_snapshot", "Send Snapshot via Ward"],
    ["notify_xmpp", "Send Ward Alert"],
  ], r.action_type, (v) => { r.action_type = v; toggleCmd(); });
  toggleCmd();

  const body = h("div", {},
    h("div", { class: "group" }, h("div", { class: "boxed-list" },
      prefRow("Rule Name", "Display label in logs and UI", nameInp),
      prefRow("Key", "JSON / k=v / k:v key (leave blank for exact QR text match)", keyInp),
      prefRow("Expected Value", "Value to match (leave blank to match any value for key)", valInp),
      prefRow("Action", "Built-in camera action or custom command", actionSel),
      prefRow("Cooldown (s)", "Minimum seconds between repeated triggers", makeSpin(r.cooldown_seconds ?? 30, 0, 3600, 5, v => r.cooldown_seconds = v)),
      prefRow("Timeout (s)", "Command execution timeout in seconds", makeSpin(r.timeout_seconds ?? 30, 1, 300, 1, v => r.timeout_seconds = v)),
      prefRow("Notify via Ward", "Send an alert message when this rule fires", makeSwitch(r.notify_xmpp, v => r.notify_xmpp = v))
    )),
    cmdGroup
  );
  openDialog({
    title: existing ? "Edit QR Rule" : "Add QR Rule",
    width: 600,
    body,
    footer: [
      { label: "Cancel", fn: (c) => c() },
      { label: "Save Rule", cls: "suggested", fn: async (c) => {
        r.name = nameInp.value.trim() || "QR Rule";
        r.key = keyInp.value.trim();
        r.value = valInp.value.trim();
        r.command = cmdArea.value;
        if (onSave) {
          onSave(r);
          c();
          return;
        }
        await api("qr.save_rule", r);
        toast("QR rule saved");
        c();
        refreshData();
      } },
    ],
  });
}

function renderActivityView(wrap) {
  const hist = S.status?.motion_history || [];
  const graphCanvas = h("canvas", { class: "graph" });
  wrap.append(h("div", { class: "graph-box" },
    h("div", { class: "section-bar" },
      h("span", { class: "section-title", text: "Motion Activity" }),
      h("span", { class: "caption dim", text: `${hist.length} recent samples` })
    ),
    graphCanvas
  ));
  requestAnimationFrame(() => drawMotionGraph(graphCanvas, hist));

  const cats = [["", "All"], ["motion", "Motion"], ["recording", "Recordings"], ["ward", "Ward"], ["qr", "QR"], ["node", "Nodes"], ["system", "System"]];
  wrap.append(h("div", { class: "section-bar" },
    h("div", { class: "chips" }, cats.map(([c, lbl]) =>
      h("button", { class: "chip" + (S.eventFilter === c ? " active" : ""), text: lbl, onclick: () => { S.eventFilter = c; refreshData(); } })
    ))
  ));

  const list = h("div", { class: "boxed-list" });
  if (!S.events.length) {
    list.append(h("div", { class: "row" }, h("div", { class: "rtext" }, h("div", { class: "rtitle dim", text: "No events recorded yet." }))));
  } else {
    for (const ev of S.events) {
      const cls = ev.level === "error" ? "err" : (ev.level === "warning" ? "warn" : "dim-badge");
      list.append(h("div", { class: "row" },
        h("div", { class: "rtext" },
          h("div", { class: "rtitle", text: ev.message }),
          h("div", { class: "rsub numeric", text: `${fmtTime(ev.timestamp)} · ${ev.camera_name || ev.camera_id} · ${ev.category}` })
        ),
        h("span", { class: `badge ${cls}`, text: ev.level })
      ));
    }
  }
  wrap.append(list);
}

function drawMotionGraph(canvas, hist) {
  const rect = canvas.getBoundingClientRect();
  const w = Math.max(300, rect.width || 960);
  const ht = Math.max(120, rect.height || 140);
  const dpr = window.devicePixelRatio || 1;
  canvas.width = Math.round(w * dpr);
  canvas.height = Math.round(ht * dpr);

  const ctx = canvas.getContext("2d");
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, w, ht);

  const padL = 44, padR = 10, padT = 12, padB = 10;
  const plotW = w - padL - padR;
  const plotH = ht - padT - padB;
  const thresh = S.config?.motion?.motion_area_threshold || 0.01;
  const maxVal = Math.max(0.03, thresh * 1.4, ...hist.map(p => p.changed_ratio || 0));

  const cs = getComputedStyle(document.documentElement);
  const dimCol = cs.getPropertyValue("--dim").trim() || "rgba(128,128,128,0.6)";
  const gridCol = cs.getPropertyValue("--fg-a10").trim() || "rgba(128,128,128,0.12)";
  const accentCol = cs.getPropertyValue("--accent-bg").trim() || "#3584e4";

  // Horizontal gridlines & Y-axis % ticks
  ctx.font = "600 10.5px sans-serif";
  ctx.textAlign = "right";
  ctx.textBaseline = "middle";
  for (let i = 0; i <= 3; i++) {
    const frac = i / 3;
    const val = maxVal * (1 - frac);
    const y = padT + frac * plotH;
    ctx.strokeStyle = gridCol;
    ctx.lineWidth = 1;
    ctx.beginPath();
    ctx.moveTo(padL, y);
    ctx.lineTo(w - padR, y);
    ctx.stroke();
    ctx.fillStyle = dimCol;
    ctx.fillText(`${(val * 100).toFixed(1)}%`, padL - 6, y);
  }

  // Threshold line
  const yThresh = padT + (1 - Math.min(1, thresh / maxVal)) * plotH;
  ctx.strokeStyle = "rgba(224,27,36,0.65)";
  ctx.lineWidth = 1.25;
  ctx.setLineDash([6, 4]);
  ctx.beginPath();
  ctx.moveTo(padL, yThresh);
  ctx.lineTo(w - padR, yThresh);
  ctx.stroke();
  ctx.setLineDash([]);

  ctx.fillStyle = "rgba(224,27,36,0.85)";
  ctx.textAlign = "right";
  ctx.textBaseline = yThresh > padT + 14 ? "bottom" : "top";
  ctx.fillText(`Threshold ${(thresh * 100).toFixed(1)}%`, w - padR - 4, yThresh + (yThresh > padT + 14 ? -3 : 3));

  if (!hist.length) {
    ctx.fillStyle = dimCol;
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    ctx.font = "600 12px sans-serif";
    ctx.fillText("Waiting for motion samples…", padL + plotW / 2, padT + plotH / 2);
    return;
  }

  ctx.strokeStyle = accentCol;
  ctx.fillStyle = "rgba(53,132,228,0.18)";
  ctx.lineWidth = 2;
  ctx.beginPath();
  hist.forEach((p, idx) => {
    const x = hist.length === 1 ? padL + plotW : padL + (idx / (hist.length - 1)) * plotW;
    const y = padT + (1 - Math.min(1, (p.changed_ratio || 0) / maxVal)) * plotH;
    if (idx === 0) ctx.moveTo(x, y);
    else ctx.lineTo(x, y);
  });
  ctx.stroke();
  ctx.lineTo(padL + plotW, padT + plotH);
  ctx.lineTo(padL, padT + plotH);
  ctx.closePath();
  ctx.fill();
}

// ------------------------------------------------------------------ interactive motion mask editor (Host & Dumb!)
async function openMaskEditor(cameraId) {
  let camCfg;
  try {
    camCfg = await api("cameras.get_config", { camera_id: cameraId });
  } catch (e) {
    toast(e.message);
    return;
  }
  const masks = ((camCfg.config?.motion?.masks) || []).map(m => ({ ...m }));
  const canvas = h("canvas", { width: 640, height: 360 });
  const listEl = h("div", { class: "boxed-list", style: "margin-top:12px" });
  const img = new Image();
  let dragStart = null, dragCurr = null;

  const redraw = () => {
    const ctx = canvas.getContext("2d");
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    if (img.complete && img.naturalWidth > 0) {
      ctx.drawImage(img, 0, 0, canvas.width, canvas.height);
    } else {
      ctx.fillStyle = "#181818";
      ctx.fillRect(0, 0, canvas.width, canvas.height);
      ctx.strokeStyle = "rgba(255,255,255,0.15)";
      ctx.setLineDash([6, 6]);
      ctx.strokeRect(12, 12, canvas.width - 24, canvas.height - 24);
      ctx.setLineDash([]);
      ctx.fillStyle = "rgba(255,255,255,0.55)";
      ctx.font = "600 14px sans-serif";
      ctx.textAlign = "center";
      ctx.textBaseline = "middle";
      ctx.fillText("Snapshot unavailable — drag anywhere to define exclusion zones", canvas.width / 2, canvas.height / 2);
      ctx.textAlign = "start";
      ctx.textBaseline = "alphabetic";
    }

    ctx.fillStyle = "rgba(224,27,36,0.32)";
    ctx.strokeStyle = "#ff7b63";
    ctx.lineWidth = 2;
    masks.forEach((m, i) => {
      const x = m.x1 * canvas.width, y = m.y1 * canvas.height;
      const w = (m.x2 - m.x1) * canvas.width, ht = (m.y2 - m.y1) * canvas.height;
      ctx.fillRect(x, y, w, ht);
      ctx.strokeRect(x, y, w, ht);
      ctx.fillStyle = "#fff";
      ctx.font = "bold 12px sans-serif";
      ctx.fillText(m.label || `Mask ${i + 1}`, x + 6, y + 16);
      ctx.fillStyle = "rgba(224,27,36,0.32)";
    });
    if (dragStart && dragCurr) {
      const x = Math.min(dragStart.x, dragCurr.x) * canvas.width;
      const y = Math.min(dragStart.y, dragCurr.y) * canvas.height;
      const w = Math.abs(dragCurr.x - dragStart.x) * canvas.width;
      const ht = Math.abs(dragCurr.y - dragStart.y) * canvas.height;
      ctx.fillStyle = "rgba(53,132,228,0.35)";
      ctx.strokeStyle = "#78aeed";
      ctx.fillRect(x, y, w, ht);
      ctx.strokeRect(x, y, w, ht);
    }
  };
  const renderMaskList = () => {
    listEl.innerHTML = "";
    if (!masks.length) {
      listEl.append(h("div", { class: "row" }, h("div", { class: "rtext" }, h("div", { class: "rtitle dim", text: "No exclusion masks. Drag on the image above to ignore an area." }))));
      return;
    }
    masks.forEach((m, idx) => {
      const lblInp = h("input", {
        class: "entry mask-label-input",
        value: m.label || `Zone ${idx + 1}`,
        placeholder: `Zone ${idx + 1}`,
        oninput: (e) => { m.label = e.target.value; redraw(); },
      });
      listEl.append(h("div", { class: "row" },
        h("div", { class: "rtext" },
          lblInp,
          h("div", { class: "rsub mono", text: `(${(m.x1 * 100).toFixed(0)}%, ${(m.y1 * 100).toFixed(0)}%) → (${(m.x2 * 100).toFixed(0)}%, ${(m.y2 * 100).toFixed(0)}%)` })
        ),
        iconBtn("trash", "Remove", () => { masks.splice(idx, 1); redraw(); renderMaskList(); }, "destructive-text")
      ));
    });
  };
  const toNorm = (e) => {
    const rect = canvas.getBoundingClientRect();
    return {
      x: Math.max(0, Math.min(1, (e.clientX - rect.left) / rect.width)),
      y: Math.max(0, Math.min(1, (e.clientY - rect.top) / rect.height)),
    };
  };
  canvas.addEventListener("pointerdown", (e) => { dragStart = toNorm(e); dragCurr = dragStart; canvas.setPointerCapture(e.pointerId); });
  canvas.addEventListener("pointermove", (e) => { if (!dragStart) return; dragCurr = toNorm(e); redraw(); });
  canvas.addEventListener("pointerup", () => {
    if (!dragStart || !dragCurr) return;
    const x1 = Math.min(dragStart.x, dragCurr.x), x2 = Math.max(dragStart.x, dragCurr.x);
    const y1 = Math.min(dragStart.y, dragCurr.y), y2 = Math.max(dragStart.y, dragCurr.y);
    dragStart = dragCurr = null;
    if ((x2 - x1) > 0.02 && (y2 - y1) > 0.02) {
      masks.push({ x1, y1, x2, y2, label: `Zone ${masks.length + 1}` });
      renderMaskList();
    }
    redraw();
  });
  img.onload = redraw;
  img.onerror = redraw;
  img.src = snapUrl(cameraId, false);
  redraw();
  renderMaskList();

  openDialog({
    title: `Ignore Areas: ${camCfg.name}`,
    width: 720,
    body: h("div", {},
      h("div", { class: "caption dim", style: "margin-bottom:8px", text: "Click and drag to shade areas to ignore during motion detection (e.g. trees, windows, street traffic)." }),
      h("div", { class: "mask-stage" }, canvas),
      listEl
    ),
    footer: [
      { label: "Clear All", cls: "destructive", fn: () => {
        if (!masks.length) return;
        confirmDialog({
          title: "Clear All Exclusion Masks",
          message: `Remove all ${masks.length} exclusion zone(s) for "${camCfg.name}"?`,
          confirmLabel: "Clear All",
          onConfirm: () => { masks.length = 0; redraw(); renderMaskList(); },
        });
      } },
      { label: "Cancel", fn: (c) => c() },
      { label: camCfg.is_local ? "Save Masks" : "Push Masks to Satellite", cls: "suggested", fn: async (c) => {
        await api("cameras.save_config", { camera_id: cameraId, config: { motion: { masks } } });
        toast("Motion masks saved");
        c();
        refreshData();
      } },
    ],
  });
}

// ------------------------------------------------------------------ 8-tab Global Preferences dialog
function openPreferences(initialTab = "general") {
  const draft = JSON.parse(JSON.stringify(S.config || {}));
  draft.node = draft.node || {};
  draft.camera = draft.camera || {};
  draft.motion = draft.motion || {};
  draft.recording = draft.recording || {};
  draft.storage = draft.storage || {};
  draft.ward = draft.ward || {};
  draft.qr = draft.qr || {};
  draft.schedule = draft.schedule || { enabled: false, grid: Array(7).fill("1".repeat(24)) };
  draft.webui = draft.webui || {};

  let tab = initialTab;
  let query = "";

  const tabs = [
    ["general", "General", "nodes"],
    ["camera", "Camera", "cam"],
    ["motion", "Motion", "motion"],
    ["recording", "Recording", "buffer"],
    ["storage", "Storage", "drive"],
    ["ward", "Ward", "chat"],
    ["qr", "QR Rules", "qr"],
    ["webui", "Web UI", "web"],
  ];

  const tabsEl = h("div", { class: "prefs-tabs" });
  const bodyEl = h("div");
  const searchInp = h("input", { class: "entry", placeholder: "Search settings…", oninput: () => { query = searchInp.value.trim().toLowerCase(); drawTab(); } });

  const renderGroup = (title, desc, rows, opts = {}) => {
    const filtered = !query ? rows : rows.filter(r => r.dataset.q.includes(query));
    if (!filtered.length) return null;
    return h("div", { class: "group" + (opts.dimmed ? " group-dimmed" : "") },
      h("div", { class: "group-title", text: title }),
      desc ? h("div", { class: "group-desc", text: desc }) : null,
      opts.banner ? h("div", { class: "inline-banner info", style: "margin-bottom:10px" }, icon("alert"), h("div", { text: opts.banner })) : null,
      h("div", { class: "boxed-list" }, filtered)
    );
  };
  const pr = (t, s, c) => {
    const row = prefRow(t, s, c);
    row.dataset.q = `${t} ${s || ""}`.toLowerCase();
    return row;
  };

  const sections = () => {
    const isPoll = (draft.recording.capture_mode || "poll") === "poll";
    const qrBackend = S.status?.qr_backend || "none";
    const themeSeg = h("div", { class: "linked" },
      [["auto", "Auto"], ["light", "Light"], ["dark", "Dark"]].map(([val, lbl]) =>
        h("button", {
          type: "button",
          class: "btn " + (S.theme === val ? "suggested" : ""),
          text: lbl,
          onclick: () => { applyTheme(val); drawTab(); },
        })
      )
    );

    return {
      general: [
        renderGroup("Node Identity & Role", "Choose Host (serves Web UI & Ward delivery) or Satellite (streams & uploads to a Host).", [
          pr("Node Role", "Host serves Web UI & Ward; Satellite (dumb mode) connects to a Host", makeSelect([["host", "Host"], ["dumb", "Satellite (dumb mode)"]], draft.node.mode || "host", v => draft.node.mode = v)),
          pr("Camera ID", "Unique slug for cluster storage & captions", h("input", { class: "entry mono", value: draft.node.camera_id || "", placeholder: draft.node.effective_camera_id || "local", oninput: e => draft.node.camera_id = e.target.value })),
          pr("Camera Name", "Friendly display name", h("input", { class: "entry", value: draft.node.camera_name || "", placeholder: draft.node.effective_camera_name || "Gander", oninput: e => draft.node.camera_name = e.target.value })),
          pr("Armed", "Enable motion-triggered recording", makeSwitch(draft.node.armed !== false, v => draft.node.armed = v)),
        ]),
        renderGroup("Cluster Pairing", "Configure Host URL and shared token for Satellite nodes.", [
          pr("Host URL", "Target Host address when operating as a Satellite (e.g. http://192.168.1.50:8420)", h("input", { class: "entry mono", value: draft.node.host_url || "", placeholder: "http://host-ip:8420", oninput: e => draft.node.host_url = e.target.value })),
          pr("Cluster Token", "Shared secret for Satellite authentication", h("div", { style: "display:flex;gap:6px;align-items:center" },
            h("input", { class: "entry mono", value: draft.node.cluster_token || "", oninput: e => draft.node.cluster_token = e.target.value }),
            iconBtn("copy", "Copy token", () => { navigator.clipboard?.writeText(draft.node.cluster_token || ""); toast("Token copied"); }),
            iconBtn("refresh", "Regenerate token", async () => { const r = await api("config.regenerate_cluster_token"); draft.node.cluster_token = r.cluster_token; toast("Token regenerated"); drawTab(); })
          )),
          pr("Sync Interval (s)", "Seconds between Satellite heartbeats", makeSpin(draft.node.sync_interval ?? 15, 2, 300, 1, v => draft.node.sync_interval = v)),
        ]),
        renderGroup("Weekly Arming Schedule", "Click or drag across hours to paint armed (blue) and disarmed periods.", [
          pr("Enable Weekly Schedule", "Only trigger motion during enabled hours", makeSwitch(!!draft.schedule.enabled, v => draft.schedule.enabled = v)),
          h("div", { class: "row", "data-q": "schedule grid hours days presets" }, buildScheduleWidget(draft.schedule)),
        ]),
      ],
      camera: [
        renderGroup("Capture Device", "Supports USB webcams (V4L2) and Raspberry Pi CSI cameras (rpicam).", [
          pr("Enable Camera", "Turn camera feed & rolling buffer on or off", makeSwitch(draft.camera.enabled !== false, v => draft.camera.enabled = v)),
          pr("Backend", "Auto chooses rpicam if available and no V4L2 device exists", makeSelect([["auto", "Auto"], ["v4l2", "V4L2 (USB Webcam)"], ["rpicam", "rpicam (Raspberry Pi CSI)"]], draft.camera.backend || "auto", v => draft.camera.backend = v)),
          pr("V4L2 Device", "e.g. /dev/video0", h("input", { class: "entry mono", value: draft.camera.device || "/dev/video0", oninput: e => draft.camera.device = e.target.value })),
          pr("Input Format", "V4L2 pixel format", makeSelect([["mjpeg", "MJPEG"], ["yuyv422", "YUYV 4:2:2"]], draft.camera.input_format || "mjpeg", v => draft.camera.input_format = v)),
          pr("Width (px)", "Capture width in pixels", makeSpin(draft.camera.width ?? 1280, 320, 3840, 160, v => draft.camera.width = v)),
          pr("Height (px)", "Capture height in pixels", makeSpin(draft.camera.height ?? 720, 240, 2160, 120, v => draft.camera.height = v)),
          pr("Framerate (fps)", "Frames per second", makeSpin(draft.camera.framerate ?? 30, 5, 60, 5, v => draft.camera.framerate = v)),
          pr("Warmup Frames", "AE settle frames for Interval Poll snapshots", makeSpin(draft.camera.warmup_frames ?? 10, 0, 60, 1, v => draft.camera.warmup_frames = v)),
        ]),
        renderGroup("Orientation & Image Tuning", "Rotation, flips, and color controls work on both V4L2 and rpicam.", [
          pr("Rotation", "Sensor rotation in degrees", makeSelect([[0, "0°"], [90, "90°"], [180, "180°"], [270, "270°"]], draft.camera.rpicam_rotation ?? 0, v => draft.camera.rpicam_rotation = Number(v))),
          pr("Horizontal Flip", "Mirror horizontally", makeSwitch(!!draft.camera.rpicam_hflip, v => draft.camera.rpicam_hflip = v)),
          pr("Vertical Flip", "Mirror vertically", makeSwitch(!!draft.camera.rpicam_vflip, v => draft.camera.rpicam_vflip = v)),
          pr("Brightness", "-1.0 to 1.0", makeSpin(draft.camera.brightness ?? 0, -1, 1, 0.05, v => draft.camera.brightness = v)),
          pr("Contrast", "0.0 to 2.0", makeSpin(draft.camera.contrast ?? 1, 0, 2, 0.1, v => draft.camera.contrast = v)),
          pr("Saturation", "0.0 to 2.0", makeSpin(draft.camera.saturation ?? 1, 0, 2, 0.1, v => draft.camera.saturation = v)),
          pr("Sharpness", "0.0 to 2.0", makeSpin(draft.camera.sharpness ?? 1, 0, 2, 0.1, v => draft.camera.sharpness = v)),
        ]),
        renderGroup("Raspberry Pi CSI (rpicam) Controls", "Native ISP controls applied when backend is rpicam.", [
          pr("AWB Mode", "Auto white balance profile", makeSelect([["auto", "Auto"], ["incandescent", "Incandescent"], ["tungsten", "Tungsten"], ["fluorescent", "Fluorescent"], ["indoor", "Indoor"], ["daylight", "Daylight"], ["cloudy", "Cloudy"]], draft.camera.rpicam_awb || "auto", v => draft.camera.rpicam_awb = v)),
          pr("Autofocus Mode", "Camera Module 3 autofocus", makeSelect([["continuous", "Continuous"], ["auto", "Auto"], ["manual", "Manual"], ["none", "None"]], draft.camera.rpicam_autofocus_mode || "continuous", v => draft.camera.rpicam_autofocus_mode = v)),
          pr("HDR", "High dynamic range mode (IMX708)", makeSwitch(!!draft.camera.rpicam_hdr, v => draft.camera.rpicam_hdr = v)),
          pr("Exposure (EV)", "-2.0 to 2.0 stops", makeSpin(draft.camera.ev ?? 0, -2, 2, 0.25, v => draft.camera.ev = v)),
          pr("Denoise", "ISP denoise mode", makeSelect([["auto", "Auto"], ["off", "Off"], ["cdn_fast", "Fast"], ["cdn_hq", "High Quality"]], draft.camera.denoise || "auto", v => draft.camera.denoise = v)),
          pr("Camera Index", "0 = CAM0, 1 = CAM1", makeSpin(draft.camera.rpicam_camera_index ?? 0, 0, 3, 1, v => draft.camera.rpicam_camera_index = v)),
        ]),
        renderGroup("Audio & Microphone", "Record audio in video clips and enable live listening.", [
          pr("Enable Audio", "Capture audio when a microphone is available", makeSwitch(draft.camera.audio_enabled !== false, v => draft.camera.audio_enabled = v)),
          pr("Audio Backend", "Capture subsystem", makeSelect([["auto", "Auto"], ["pulse", "PulseAudio / PipeWire"], ["alsa", "ALSA"]], draft.camera.audio_backend || "auto", v => draft.camera.audio_backend = v)),
          pr("Audio Source", "Select auto-detect or a specific microphone", makeSelect(
            [["auto", "Auto-detect"], ...((S.status?.camera?.capabilities?.audio_sources) || []).map(s => [s.id, s.label])],
            draft.camera.audio_device || "auto",
            v => draft.camera.audio_device = v
          )),
          pr("Audio Bitrate (kbps)", "AAC/MP3 bitrate", makeSelect([["64k", "64 kbps"], ["96k", "96 kbps"], ["128k", "128 kbps"], ["192k", "192 kbps"]], draft.camera.audio_bitrate || "96k", v => draft.camera.audio_bitrate = v)),
          pr("Sample Rate (Hz)", "Capture sample rate", makeSelect([[16000, "16000 Hz"], [22050, "22050 Hz"], [44100, "44100 Hz"], [48000, "48000 Hz"]], draft.camera.audio_sample_rate || 44100, v => draft.camera.audio_sample_rate = Number(v))),
          pr("Microphone Gain", "Software volume multiplier (0.1–4.0)", makeSpin(draft.camera.audio_gain ?? 1.0, 0.1, 4.0, 0.1, v => draft.camera.audio_gain = v)),
        ]),
      ],
      motion: [
        renderGroup("Sensitivity", "Lower thresholds detect subtler movement in dark rooms.", [
          pr("Poll Interval (s)", "Seconds between standby comparison snapshots", makeSpin(draft.motion.poll_interval ?? 15, 1, 300, 1, v => draft.motion.poll_interval = v)),
          pr("Pixel Threshold", "Per-pixel difference threshold (0–255)", makeSpin(draft.motion.pixel_threshold ?? 12, 1, 100, 1, v => draft.motion.pixel_threshold = v)),
          pr("Area Threshold", "Fraction of pixels changed to trigger (0.01 = 1%)", makeSpin(draft.motion.motion_area_threshold ?? 0.01, 0.001, 1, 0.002, v => draft.motion.motion_area_threshold = v)),
          pr("Brightness Jump", "Sudden lighting/occlusion delta trigger", makeSpin(draft.motion.brightness_jump_threshold ?? 45, 5, 255, 5, v => draft.motion.brightness_jump_threshold = v)),
          pr("Gaussian Blur", "Noise smoothing radius", makeSpin(draft.motion.blur_radius ?? 2.0, 0, 8, 0.5, v => draft.motion.blur_radius = v)),
          pr("Exclusion Masks", `${(draft.motion.masks || []).length} region(s) masked`, h("button", { class: "btn", text: "Edit Masks…", onclick: () => { dlg.close(); openMaskEditor(draft.node.effective_camera_id || "local"); } })),
        ]),
        renderGroup("Advanced Analysis", "Downscaled frame dimensions and in-recording motion check thresholds.", [
          pr("Analysis Width (px)", "Downscaled frame width for motion diff", makeSpin(draft.motion.analysis_width ?? 320, 64, 1280, 32, v => draft.motion.analysis_width = v)),
          pr("Analysis Height (px)", "Downscaled frame height for motion diff", makeSpin(draft.motion.analysis_height ?? 180, 48, 720, 18, v => draft.motion.analysis_height = v)),
          pr("In-Recording Check (fps)", "Motion check rate while actively recording", makeSpin(draft.recording.record_check_fps ?? 1.0, 0.2, 10, 0.2, v => draft.recording.record_check_fps = v)),
          pr("In-Recording Pixel Threshold", "Per-pixel diff threshold during recording", makeSpin(draft.recording.record_pixel_threshold ?? 10.0, 1, 100, 1, v => draft.recording.record_pixel_threshold = v)),
          pr("In-Recording Area Threshold", "Fraction of pixels changed to extend recording", makeSpin(draft.recording.record_motion_area_threshold ?? 0.008, 0.001, 1, 0.002, v => draft.recording.record_motion_area_threshold = v)),
        ]),
      ],
      recording: [
        renderGroup("Capture Mode", "Interval Poll turns webcam LED off between checks; Continuous Buffer keeps a rolling pre-roll.", [
          pr("Capture Mode", "Interval Poll or Continuous Buffer", makeSelect([["poll", "Interval Poll"], ["continuous", "Continuous Buffer"]], draft.recording.capture_mode || "poll", v => { draft.recording.capture_mode = v; drawTab(); })),
        ]),
        renderGroup("Continuous Ring Buffer", "Rolling MPEG-TS pre-roll & Save Last N Seconds settings.", [
          pr("Pre-Buffer (s)", "Seconds retained before motion / Save Last N Seconds", makeSpin(draft.recording.pre_buffer_seconds ?? 30, 5, 300, 5, v => draft.recording.pre_buffer_seconds = v)),
          pr("Segment Size (s)", "Ring buffer micro-segment duration", makeSpin(draft.recording.segment_seconds ?? 5, 1, 30, 1, v => draft.recording.segment_seconds = v)),
          pr("Sliding Window Chunk (s)", "Max continuous clip chunk before rotating", makeSpin(draft.recording.sliding_window_chunk_seconds ?? 60, 10, 600, 10, v => draft.recording.sliding_window_chunk_seconds = v)),
          pr("Continuous Analysis (fps)", "Frame rate for live motion detection", makeSpin(draft.recording.continuous_check_fps ?? 1.0, 0.2, 5, 0.2, v => draft.recording.continuous_check_fps = v)),
        ], {
          dimmed: isPoll,
          banner: isPoll ? "Capture Mode is set to Interval Poll. Switch to Continuous Buffer above for ring buffer settings to apply." : null,
        }),
        renderGroup("Clip Timing & H.264 Encoding", "", [
          pr("Min Record (s)", "Minimum clip duration", makeSpin(draft.recording.min_record_seconds ?? 5, 1, 60, 1, v => draft.recording.min_record_seconds = v)),
          pr("Stillness Timeout (s)", "Stop recording after N quiet seconds", makeSpin(draft.recording.no_motion_timeout ?? 15, 1, 120, 1, v => draft.recording.no_motion_timeout = v)),
          pr("Max Record (s)", "Hard cap per recording", makeSpin(draft.recording.max_record_seconds ?? 120, 5, 600, 5, v => draft.recording.max_record_seconds = v)),
          pr("H.264 CRF", "Quality (lower = sharper, larger file)", makeSpin(draft.recording.video_crf ?? 26, 16, 40, 1, v => draft.recording.video_crf = v)),
          pr("Encoder Preset", "CPU speed vs compression tradeoff", makeSelect([["ultrafast", "ultrafast"], ["superfast", "superfast"], ["veryfast", "veryfast"], ["faster", "faster"], ["fast", "fast"], ["medium", "medium"]], draft.recording.video_preset || "veryfast", v => draft.recording.video_preset = v)),
          pr("Max Bitrate", "e.g. 1500k", h("input", { class: "entry mono", value: draft.recording.video_maxrate || "1500k", oninput: e => draft.recording.video_maxrate = e.target.value })),
        ]),
      ],
      storage: [
        renderGroup("Directories", "Configure separate storage paths for videos, stills, and database state.", [
          pr("Videos Directory", "Where MP4 clips are saved", h("input", { class: "entry mono", value: draft.storage.recordings_dir || "recordings", oninput: e => draft.storage.recordings_dir = e.target.value })),
          pr("Stills Directory", "Where snapshots are saved", h("input", { class: "entry mono", value: draft.storage.stills_dir || "stills", oninput: e => draft.storage.stills_dir = e.target.value })),
          pr("Data Directory", "SQLite DB & continuous ring buffer", h("input", { class: "entry mono", value: draft.storage.data_dir || "data", oninput: e => draft.storage.data_dir = e.target.value })),
        ]),
        renderGroup("Retention & Quotas", "Automatic cleanup limits and post-upload pruning.", [
          pr("Save Still on Motion", "Capture a JPEG alongside each motion clip", makeSwitch(draft.storage.save_still_on_motion !== false, v => draft.storage.save_still_on_motion = v)),
          pr("Max Videos", "0 = unlimited", makeSpin(draft.storage.max_local_recordings ?? 50, 0, 10000, 10, v => draft.storage.max_local_recordings = v)),
          pr("Max Storage (MB)", "0 = unlimited", makeSpin(draft.storage.max_storage_mb ?? 2048, 0, 1000000, 256, v => draft.storage.max_storage_mb = v)),
          pr("Retention (days)", "0 = keep forever", makeSpin(draft.storage.retention_days ?? 14, 0, 3650, 1, v => draft.storage.retention_days = v)),
          pr("Delete After Send", "Remove local MP4 once uploaded via Ward", makeSwitch(!!draft.storage.delete_after_send, v => draft.storage.delete_after_send = v)),
        ]),
      ],
      ward: [
        renderGroup("Account & Connection", "Control which XMPP/Matrix account sends clips and how Gander manages the Ward daemon.", [
          pr("Enable Ward Delivery", "Run headless Ward daemon on Host", makeSwitch(!!draft.ward.enabled, v => draft.ward.enabled = v)),
          pr("Sender JID", "Account Ward logs in as (e.g. camera@example.org)", h("input", { class: "entry mono", value: draft.ward.sender_jid || "", placeholder: "camera@example.org", oninput: e => draft.ward.sender_jid = e.target.value })),
          pr("Account Password", "Saves to secret file (0600) and refreshes login", h("button", { class: "btn", text: "Set Password…", onclick: () => {
            const pw = h("input", { class: "entry", type: "password", placeholder: "New XMPP / Matrix password" });
            openDialog({ title: "Set Ward Account Password", width: 420, body: h("div", {}, pw), footer: [
              { label: "Cancel", fn: c => c() },
              { label: "Save & Reconnect", cls: "suggested", fn: async c => {
                try { await api("config.set_ward_password", { password: pw.value, sender_jid: draft.ward.sender_jid }); toast("Ward password updated"); c(); refreshData(); }
                catch (e) { toast(e.message); }
              } },
            ] });
          } })),
          pr("Secret File", "Path to plaintext password file (mode 0600, default ward.secret)", h("input", { class: "entry mono", value: draft.ward.secret_file || "ward.secret", placeholder: "ward.secret", oninput: e => draft.ward.secret_file = e.target.value })),
          pr("Recipients", "Comma-separated XMPP JIDs or Matrix IDs", h("input", { class: "entry mono", value: draft.ward.recipient_jid || "", placeholder: "alerts@example.org", oninput: e => draft.ward.recipient_jid = e.target.value })),
          pr("Ward Profile", "Isolated Ward profile name", h("input", { class: "entry mono", value: draft.ward.ward_profile || "gander", oninput: e => draft.ward.ward_profile = e.target.value })),
          pr("Manage Ward Daemon", "Start and supervise Ward automatically", makeSwitch(draft.ward.manage_ward_daemon !== false, v => draft.ward.manage_ward_daemon = v)),
          pr("Ward Binary Path", "Optional explicit path (blank = auto-detect)", h("input", { class: "entry mono", value: draft.ward.ward_bin || "", placeholder: "auto-detect", oninput: e => draft.ward.ward_bin = e.target.value })),
          pr("Ward Socket Path", "Optional explicit Unix socket (blank = default)", h("input", { class: "entry mono", value: draft.ward.ward_socket || "", placeholder: "auto", oninput: e => draft.ward.ward_socket = e.target.value })),
          pr("Startup Timeout (s)", "Seconds to wait for Ward daemon startup", makeSpin(draft.ward.ward_startup_timeout ?? 45, 5, 180, 5, v => draft.ward.ward_startup_timeout = v)),
          pr("Upload Timeout (s)", "Seconds before media upload times out", makeSpin(draft.ward.ward_upload_timeout ?? 300, 15, 900, 15, v => draft.ward.ward_upload_timeout = v)),
          pr("Send Retries", "Retry attempts on transient upload failure", makeSpin(draft.ward.send_retries ?? 3, 0, 10, 1, v => draft.ward.send_retries = v)),
          pr("Connection Actions", "Verify delivery or restart the Ward link", h("div", { style: "display:flex;gap:6px;flex-wrap:wrap" },
            h("button", { class: "btn", text: "Test Connection", onclick: () => api("ward.test_message").then(() => toast("Test message sent")).catch(e => toast(e.message)) }),
            h("button", { class: "btn", text: "Reconnect", onclick: () => api("ward.reconnect").then(() => { toast("Ward reconnected"); refreshData(); }).catch(e => toast(e.message)) })
          )),
        ]),
        renderGroup("Alerts & Delivery", "Configure automatic notifications, clips, stills, and caption templates.", [
          pr("Notify on Initial Motion", "Send an immediate text alert as soon as movement starts", makeSwitch(!!draft.ward.notify_on_motion_start, v => draft.ward.notify_on_motion_start = v)),
          pr("Initial Motion Template", "Placeholders: {camera}, {timestamp}, {reason}, {changed}", h("input", { class: "entry mono", value: draft.ward.motion_notify_template || "", oninput: e => draft.ward.motion_notify_template = e.target.value })),
          pr("Send Video on Motion", "Automatically upload clips to recipients", makeSwitch(draft.ward.send_video_on_motion !== false, v => draft.ward.send_video_on_motion = v)),
          pr("Send Still on Trigger", "Also send JPEG thumbnail when triggered", makeSwitch(!!draft.ward.send_snapshot_on_trigger, v => draft.ward.send_snapshot_on_trigger = v)),
          pr("Send QR Alerts", "Notify recipients when QR rules fire", makeSwitch(draft.ward.send_qr_alerts !== false, v => draft.ward.send_qr_alerts = v)),
          pr("Caption Template", "Placeholders: {camera}, {timestamp}, {duration}", h("input", { class: "entry mono", value: draft.ward.caption_template || "", oninput: e => draft.ward.caption_template = e.target.value })),
        ]),
      ],
      qr: [
        renderGroup("QR Code Trigger Scanner", "Manage custom key/value rules in the QR Triggers view.", [
          pr("Enable QR Scanning", "Scan frames for matching QR codes", makeSwitch(!!draft.qr.enabled, v => draft.qr.enabled = v)),
          pr("Scan Interval (s)", "Interval in Continuous Buffer mode", makeSpin(draft.qr.scan_interval ?? 2.0, 0.5, 60, 0.5, v => draft.qr.scan_interval = v)),
          pr("Decoder Status", "Detected QR backend on this node", h("span", { class: "badge " + (qrBackend !== "none" ? "ok" : "warn"), text: qrBackend })),
          pr("Configured Rules", `${(draft.qr.rules || []).length} rule(s)`, h("button", { class: "btn", text: "Open QR View", onclick: () => { dlg.close(); switchView("qr"); } })),
        ]),
      ],
      webui: [
        renderGroup("Appearance", "Choose how Gander adapts to your system color scheme.", [
          pr("Theme", "Auto follows your OS preference", themeSeg),
        ]),
        renderGroup("Network & Security", "Changes to bind host, port, or HTTPS take effect on service restart.", [
          pr("Bind Host", "Listening interface (0.0.0.0 = all interfaces)", h("input", { class: "entry mono", value: draft.webui.host || "0.0.0.0", oninput: e => draft.webui.host = e.target.value })),
          pr("Port", "Listening port for Web UI & cluster API", makeSpin(draft.webui.port ?? 8420, 1024, 65535, 1, v => draft.webui.port = v)),
          pr("Localhost No-Auth", "Skip sign-in from 127.0.0.1 / ::1", makeSwitch(draft.webui.local_no_auth !== false, v => draft.webui.local_no_auth = v)),
          pr("Web UI Password", draft.webui.password_set ? "Password is set" : "No password set", h("button", { class: "btn", text: "Set Password…", onclick: () => {
            const pw = h("input", { class: "entry", type: "password", placeholder: "New Web UI password (blank clears)" });
            openDialog({ title: "Set Web UI Password", width: 420, body: h("div", {}, pw), footer: [
              { label: "Cancel", fn: c => c() },
              { label: "Save Password", cls: "suggested", fn: async c => {
                await api("config.set_webui_password", { password: pw.value });
                draft.webui.password_set = !!pw.value;
                toast(pw.value ? "Web UI password set" : "Web UI password cleared");
                c(); drawTab();
              } },
            ] });
          } })),
          pr("Enable HTTPS", "Requires PEM cert and key files", makeSwitch(!!draft.webui.https, v => draft.webui.https = v)),
          pr("TLS Cert Path", "Path to certificate PEM", h("input", { class: "entry mono", value: draft.webui.cert_file || "", oninput: e => draft.webui.cert_file = e.target.value })),
          pr("TLS Key Path", "Path to private key PEM", h("input", { class: "entry mono", value: draft.webui.key_file || "", oninput: e => draft.webui.key_file = e.target.value })),
        ]),
      ],
    };
  };

  const drawTab = () => {
    tabsEl.innerHTML = "";
    tabs.forEach(([id, label, ic]) => {
      tabsEl.append(h("button", { class: tab === id && !query ? "active" : "", onclick: () => { tab = id; query = ""; searchInp.value = ""; drawTab(); } }, icon(ic), h("span", { text: label })));
    });
    bodyEl.innerHTML = "";
    const all = sections();
    const list = query ? Object.values(all).flat() : (all[tab] || []);
    list.filter(Boolean).forEach(g => bodyEl.append(g));
  };
  drawTab();

  const dlg = openDialog({
    title: "Preferences",
    width: 720,
    body: h("div", {}, h("div", { class: "prefs-search", style: "padding:0 0 12px" }, searchInp), bodyEl),
    footer: [
      { label: "Cancel", fn: (c) => c() },
      { label: "Save & Apply", cls: "suggested", fn: async (c) => {
        try {
          await api("config.update", draft);
          toast("Settings saved & applied");
          c();
          refreshData();
        } catch (e) { toast(`Save failed: ${e.message}`); }
      } },
    ],
  });
  dlg.dialog.insertBefore(tabsEl, dlg.dialog.querySelector(".dbody"));
}

// ------------------------------------------------------------------ boot
async function boot() {
  try {
    const ping = await fetch("/api/ping").then(r => r.json());
    const info = ping.result || {};
    S.authRequired = !!info.auth_required;
    if (S.authRequired && !S.token) {
      renderLogin();
      return;
    }
    buildShell();
    await refreshData();
    if (S.timer) clearInterval(S.timer);
    S.timer = setInterval(refreshData, 4000);
  } catch (e) {
    $("#app").innerHTML = "";
    $("#app").append(h("div", { class: "status-page" },
      icon("cam"),
      h("h1", { text: "Cannot connect" }),
      h("p", { text: e.message }),
      h("button", { class: "btn suggested pill", text: "Retry", onclick: boot })
    ));
  }
}
boot();
