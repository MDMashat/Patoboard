// The board: the editor in an iframe (embed mode), loaded and saved through Rust,
// plus the AI cursor layer drawn on top of it.
import { invoke } from './api.js';
import { t, language } from './i18n.js';

const frame = document.getElementById('board-frame');

let ui = null;              // The editor's EditorUi once a board is loaded
let ready = false;          // The editor sent 'init' and can take a 'load'
let wanted = null;          // { project, board, xml } waiting for the editor to be ready
let current = null;         // { project, board } shown now
let dark = false;
let hooks = { status() {}, editorReady() {}, key() {}, saved() {}, openFile() {}, loaded() {}, view() {}, openBoard() {}, pasteLink() {}, escape() {}, selection() {}, pointer() {}, contextmenu() {}, boardMenu() {} };

let pending = null;         // { project, board, xml } not yet saved
let saveTimer = null;

export function init(h) { hooks = { ...hooks, ...h }; }
export function editor() { return ui; }
export function isShowing(project, board) {
  return current && current.project === project && current.board === board;
}

function post(msg) { frame.contentWindow.postMessage(JSON.stringify(msg), '*'); }

/** Shows a board. Unsaved changes of the previous board are saved first. */
export async function show(project, board) {
  captureScreen();
  // Leaving a board that changed on disk keeps your version (the other one is in its history).
  held = false;
  await flush();
  const xml = await invoke('load_board', { board });
  wanted = { project, board, xml };
  if (ready) sendWanted();
}

/** Nothing shown (no project, or a missing folder). */
export async function clear() {
  captureScreen();
  // Leaving a board that changed on disk keeps your version (the other one is in its history).
  held = false;
  await flush();
  current = null;
  wanted = null;
}

// The editor reports changes a moment after they happen. Before another board is shown, the
// board on screen is read directly (so the last change is not lost), and reports that
// arrive while the next board loads are ignored (so they never land in the wrong board).
let loading = false;
let lastXml = null;   // the board as last loaded or saved, as the editor writes it

function screenXml() {
  return ui.getFileData(true, null, null, null, true, null, null, null, null, true);
}

function captureScreen() {
  if (!ui || !current || loading) return;
  const xml = screenXml();
  if (xml !== lastXml) pending = { ...current, xml };
}

function sendWanted() {
  if (!wanted) return;
  loading = true;
  current = { project: wanted.project, board: wanted.board };
  lastAiEdit = null; // a new board starts with a fresh undo history
  post({ action: 'load', xml: wanted.xml, autosave: 1, dark: dark ? 1 : 0 });
  wanted = null;
}

/** Settings → Board & app: the dot grid shown or hidden, and shapes snapping to it or not. */
let prefs = { grid: true, snap: true };
export function setPrefs(next) {
  prefs = { ...prefs, ...next };
  applyPrefs();
}
function applyPrefs() {
  frame.contentDocument?.documentElement.classList.toggle('pb-nogrid', !prefs.grid);
  if (ui) ui.editor.graph.setGridEnabled(!!prefs.snap);
}

export function setDark(on) {
  dark = on;
  if (frame.contentWindow?.mxConstants) accentColors(frame.contentWindow);
  frame.contentDocument?.documentElement.classList.toggle('pb-dark', on);
  if (ui && typeof ui.setDarkMode === 'function') ui.setDarkMode(on);
}

// While the board changed on disk and you have not chosen (Reload / Keep mine), your edits
// wait in memory instead of overwriting the other version.
let held = false;
/** Holds autosaves (true), or lets them go again: `discard` drops what waited (Reload). */
export function holdSaves(on, { discard = false } = {}) {
  held = on;
  if (!on && discard) { clearTimeout(saveTimer); pending = null; }
}

export async function flush() {
  clearTimeout(saveTimer);
  if (!pending || held) return;
  const p = pending;
  pending = null;
  try {
    await invoke('save_board', { project: p.project, board: p.board, xml: p.xml });
    if (current && p.project === current.project && p.board === current.board) lastXml = p.xml;
    hooks.status('Saved');
    hooks.saved(p.board);
  } catch (err) {
    hooks.status('Not saved: ' + err);
    // Not lost: unless a newer change took its place, it is tried again shortly (a folder that
    // was offline, a disk that was full). A project that was closed is not written to.
    if (!pending && !/no longer open/.test(String(err))) {
      pending = p;
      saveTimer = setTimeout(flush, 3000);
    }
  }
}

function scheduleSave(xml) {
  if (!current) return;
  // A change belongs to the board that is showing when the editor reports it.
  if (pending && (pending.project !== current.project || pending.board !== current.board)) flush();
  pending = { ...current, xml };
  hooks.status('Editing…');
  clearTimeout(saveTimer);
  if (!held) saveTimer = setTimeout(flush, 400);
}

window.addEventListener('message', (evt) => {
  if (evt.source !== frame.contentWindow || typeof evt.data !== 'string') return;
  let msg;
  try { msg = JSON.parse(evt.data); } catch { return; }
  switch (msg.event) {
    case 'configure':
      // Uncompressed XML keeps boards readable and git-friendly.
      post({ action: 'configure', config: { compressXml: false } });
      break;
    case 'init':
      ready = true;
      sendWanted();
      break;
    case 'load':
      loading = false;
      attach();
      if (ui) lastXml = screenXml();
      centerInView();
      refreshLinks();
      if (current) hooks.loaded(current.board);
      for (const r of loadWaiters.splice(0)) r();
      break;
    case 'export':
      exportWaiters.shift()?.(msg.data || null);
      break;
    case 'autosave':
    case 'save':
      if (msg.xml && !loading) scheduleSave(msg.xml);
      break;
  }
});

// The editor's supported way to reach its editor is the plugin hook. Our page and the
// iframe share one origin, so we call it directly.
function attach() {
  if (ui) return; // already attached; a new board was loaded into the same editor
  const win = frame.contentWindow;
  if (!win.Draw || typeof win.Draw.loadPlugin !== 'function') return;
  win.Draw.loadPlugin((editorUi) => {
    ui = editorUi;
    if (typeof ui.setDarkMode === 'function') ui.setDarkMode(dark);
    calmChrome(win);
    // The editor's own messages and dialogs name Patoboard, not the editor's project.
    const res = win.mxResources?.resources;
    if (res) for (const k in res) if (typeof res[k] === 'string' && /draw\.io|diagrams\.net/i.test(res[k])) res[k] = res[k].replace(/draw\.io|diagrams\.net/gi, 'Patoboard');
    // Our shortcuts (⌘1, ⌘2) also work while the board has the keyboard.
    win.addEventListener('keydown', (e) => {
      hooks.key(e);
      if (e.key === 'Escape' && !ui.editor.graph.isEditing()) hooks.escape();
    }, true);
    // A press on the board (e.g. closes the floating projects panel in small windows).
    win.document.addEventListener('pointerdown', () => hooks.pointer(), true);
    // Right-click: the editor's own menu on the board; Patoboard's Cut/Copy/Paste while typing in a
    // shape; never the web view's menu.
    win.addEventListener('contextmenu', (e) => {
      e.preventDefault();
      const n = e.target instanceof win.Element ? e.target : e.target.parentElement;
      const field = n?.closest('[contenteditable="true"], textarea, input');
      const box = frame.getBoundingClientRect();
      if (field) return hooks.contextmenu(win.document, field, box.left + e.clientX, box.top + e.clientY);
      const graph = ui.editor.graph;
      if (!graph.container.contains(n)) return;
      // What is under the pointer joins the selection (or replaces it), as in other Mac apps.
      const pt = win.mxUtils.convertPoint(graph.container, e.clientX, e.clientY);
      const cell = graph.getCellAt(pt.x, pt.y);
      if (cell && !graph.isCellSelected(cell)) graph.setSelectionCell(cell);
      if (!cell) graph.clearSelection();
      const s = graph.view.scale, tr = graph.view.translate;
      lastMenuPoint = new win.mxPoint(pt.x / s - tr.x, pt.y / s - tr.y);
      hooks.boardMenu(menuInfo(), box.left + e.clientX, box.top + e.clientY);
    });
    // The editor's own right-click menu is replaced by Patoboard's (above).
    graph0().popupMenuHandler.isPopupTrigger = () => false;
    // Pasting a web link (not while typing in a shape) makes a link card.
    win.document.addEventListener('paste', (e) => {
      if (ui.editor.graph.isEditing()) return;
      const text = (e.clipboardData?.getData('text/plain') || '').trim();
      if (!/^https?:\/\/\S+$/.test(text)) return;
      e.preventDefault();
      e.stopImmediatePropagation();
      hooks.pasteLink(text);
    }, true);
    // Link badges follow the board's changes.
    let linkTimer = null;
    ui.editor.graph.getModel().addListener(win.mxEvent.CHANGE, () => { clearTimeout(linkTimer); linkTimer = setTimeout(refreshLinks, 150); });
    // A click on a file icon opens its preview.
    ui.editor.graph.addListener(win.mxEvent.CLICK, (sender, evt) => {
      const cell = evt.getProperty('cell');
      const rel = fileOf(cell);
      if (rel) hooks.openFile(rel);
    });
    hooks.editorReady();
  });
}

window.addEventListener('beforeunload', () => { flush(); });

// The editor is loaded only now that we listen: it asks for its settings ('configure') as soon
// as it starts, and waits forever if nobody answers.
// The editor gets the app's language (its menus and panels in Arabic, right to left).
frame.src = frame.dataset.src + (language() !== 'en' ? `&lang=${language()}` : '');

/** Shows the board again from disk, dropping unsaved edits (after a change made outside). */
export async function reloadFromDisk() {
  if (!current) return;
  clearTimeout(saveTimer);
  pending = null;
  held = false;
  const xml = await invoke('load_board', { board: current.board });
  wanted = { ...current, xml };
  sendWanted();
}

/** Shows given XML as the current board (after a restore). */
export function showXml(xml) {
  if (!current) return;
  clearTimeout(saveTimer);
  pending = null;
  wanted = { ...current, xml };
  sendWanted();
}

/** Saves what is on screen now, over whatever is on disk ("Keep mine"). */
export async function saveScreen() {
  if (!ui || !current) return;
  // forceXml, whole board (not just the selection), uncompressed.
  pending = { ...current, xml: ui.getFileData(true, null, null, null, true, null, null, null, null, true) };
  await flush();
}

// ---------------------------------------------------------------------------
// Files on the board
// ---------------------------------------------------------------------------

/** The project-relative path a shape points to, if it is a file icon. */
function fileOf(cell) {
  const v = cell && cell.value;
  return v && typeof v === 'object' && v.getAttribute ? v.getAttribute('patoboard-file') || null : null;
}

const ICON_COLORS = {
  pdf: '#E5484D', image: '#1F8A70', markdown: '#3F3E3B', text: '#6B6A66', code: '#C25E1B',
  audio: '#8E4EC6', video: '#0091FF', other: '#8A8984',
};

/** A file-type icon (a page with a coloured band and the extension) as a style data URI. */
function iconStyle(kind, ext) {
  const color = ICON_COLORS[kind] || ICON_COLORS.other;
  const label = (ext || kind).slice(0, 4).toUpperCase().replace(/[^A-Z0-9]/g, '');
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="48" height="60" viewBox="0 0 48 60">`
    + `<path d="M4 2h28l12 12v42a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2z" fill="#fff" stroke="#C9C8C2" stroke-width="2"/>`
    + `<path d="M32 2v10a2 2 0 0 0 2 2h10" fill="none" stroke="#C9C8C2" stroke-width="2"/>`
    + `<rect x="2" y="34" width="44" height="18" fill="${color}"/>`
    + `<text x="24" y="47.5" font-family="Helvetica,Arial,sans-serif" font-size="11" font-weight="700" fill="#fff" text-anchor="middle">${label}</text></svg>`;
  // The editor styles use "data:image/svg+xml," + base64 (a ";" would end the style value).
  const data = btoa(unescape(encodeURIComponent(svg)));
  return 'shape=image;image=data:image/svg+xml,' + data + ';imageAspect=0;verticalLabelPosition=bottom;'
    + 'verticalAlign=top;labelPosition=center;align=center;html=1;fontSize=12;whiteSpace=wrap;';
}

/**
 * Puts file icons on the board, at a point of the window (a drop) or in the middle of the
 * visible area. `files` are FileInfo objects from Rust.
 */
export function insertFiles(files, point) {
  if (!ui || !files.length) return [];
  const win = frame.contentWindow;
  const graph = ui.editor.graph;
  const W = 48, H = 60, GAP = 40;
  let origin;
  const box = frame.getBoundingClientRect();
  if (point && point.x >= box.left && point.x <= box.right && point.y >= box.top && point.y <= box.bottom) {
    const g = graph.container.getBoundingClientRect();
    const s = graph.view.scale, t = graph.view.translate;
    origin = {
      x: (point.x - box.left - g.left + graph.container.scrollLeft) / s - t.x - W / 2,
      y: (point.y - box.top - g.top + graph.container.scrollTop) / s - t.y - H / 2,
    };
  } else {
    // In free space you can see: a row near the middle of the visible board.
    const v = visibleArea();
    const rowW = files.length * (W + GAP) - GAP;
    origin = freeSpot(Math.round(v.x + v.width / 2 - rowW / 2), Math.round(v.y + v.height / 2 - H / 2), rowW, H + 30);
  }
  const doc = win.mxUtils.createXmlDocument();
  const cells = [];
  graph.getModel().beginUpdate();
  try {
    files.forEach((f, i) => {
      const obj = doc.createElement('UserObject');
      // The label is shown as HTML, so the file name is escaped.
      obj.setAttribute('label', win.mxUtils.htmlEntities(f.name));
      obj.setAttribute('patoboard-file', f.rel);
      obj.setAttribute('tooltip', f.rel);
      cells.push(graph.insertVertex(graph.getDefaultParent(), null, obj,
        Math.round(origin.x + i * (W + GAP)), Math.round(origin.y), W, H, iconStyle(f.kind, f.ext)));
    });
  } finally {
    graph.getModel().endUpdate();
  }
  graph.setSelectionCells(cells);
  graph.scrollCellToVisible(cells[cells.length - 1]);
  return cells;
}

/** Selects the file icons of a file on the board and scrolls to them. */
export function selectFile(rel) {
  if (!ui) return false;
  const graph = ui.editor.graph, model = graph.getModel();
  const cells = Object.values(model.cells).filter((c) => fileOf(c) === rel);
  if (!cells.length) return false;
  graph.setSelectionCells(cells);
  graph.scrollCellToVisible(cells[0], true);
  return true;
}

/** Selects the shapes with these labels, scrolls to them and flashes them (the AI's colour). */
export function showByLabels(labels) {
  if (!ui) return false;
  const win = frame.contentWindow, graph = ui.editor.graph, model = graph.getModel();
  const want = new Set(labels.map((l) => l.trim().toLowerCase()));
  const plain = (c) => {
    const v = graph.convertValueToString(c) || '';
    return new DOMParser().parseFromString(v, 'text/html').body.textContent.trim().toLowerCase();
  };
  const cells = Object.values(model.cells).filter((c) => model.isVertex(c) && want.has(plain(c)));
  if (!cells.length) return false;
  graph.setSelectionCells(cells);
  graph.scrollCellToVisible(cells[0], true);
  const glows = cells.map((c) => {
    const h = new win.mxCellHighlight(graph, dark ? '#EDEBE7' : '#1F1E1C', 4);
    h.highlight(graph.view.getState(c));
    return h;
  });
  setTimeout(() => glows.forEach((h) => h.destroy()), 1200);
  return true;
}

/** Paths of all files on the board. */
export function filesOnBoard() {
  if (!ui) return [];
  const model = ui.editor.graph.getModel();
  const out = new Set();
  for (const id in model.cells) {
    const rel = fileOf(model.cells[id]);
    if (rel) out.add(rel);
  }
  return [...out];
}

const MISSING_ICON = 'data:image/svg+xml,' + encodeURIComponent(
  '<svg xmlns="http://www.w3.org/2000/svg" width="18" height="18" viewBox="0 0 18 18"><circle cx="9" cy="9" r="8" fill="#E5484D" stroke="#fff" stroke-width="1.5"/><path d="M9 4.5v5.5M9 12.6v.4" stroke="#fff" stroke-width="2" stroke-linecap="round"/></svg>');

/** Marks file icons whose file is gone. Overlays are not part of the saved board. */
export function markMissing(missing) {
  if (!ui) return;
  const win = frame.contentWindow;
  const graph = ui.editor.graph;
  const model = graph.getModel();
  for (const id in model.cells) {
    const cell = model.cells[id];
    const rel = fileOf(cell);
    if (!rel) continue;
    const had = (graph.getCellOverlays(cell) || []).some((o) => o.patoboardMissing);
    const gone = missing.has(rel);
    if (gone && !had) {
      const o = new win.mxCellOverlay(new win.mxImage(MISSING_ICON, 18, 18),
        'File not found: ' + rel, win.mxConstants.ALIGN_RIGHT, win.mxConstants.ALIGN_TOP);
      o.patoboardMissing = true;
      graph.addCellOverlay(cell, o);
    } else if (!gone && had) {
      for (const o of graph.getCellOverlays(cell)) if (o.patoboardMissing) graph.removeCellOverlay(cell, o);
    }
  }
}

// ---------------------------------------------------------------------------
// AI cursor (phase 0 demo; phase 4 drives it from real AI tool calls)
// ---------------------------------------------------------------------------

const cursorEl = document.getElementById('ai-cursor');
const labelEl = document.getElementById('ai-label');
const trailLine = document.getElementById('trail-line');
const overlay = document.getElementById('overlay');

let stopRequested = false;
let lastAiEdit = null;

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const ease = (t) => (t < 0.5 ? 2 * t * t : 1 - Math.pow(-2 * t + 2, 2) / 2);
class Stopped extends Error {}
function checkStop() { if (stopRequested) throw new Stopped(); }

/** Diagram coordinates → a point in the overlay (which covers the iframe exactly). */
function toScreen(x, y) {
  const graph = ui.editor.graph;
  const s = graph.view.scale, t = graph.view.translate;
  const box = graph.container.getBoundingClientRect();
  return {
    x: box.left + (x + t.x) * s - graph.container.scrollLeft,
    y: box.top + (y + t.y) * s - graph.container.scrollTop,
  };
}

/** The part of the diagram you can see between the panels, in diagram coordinates. */
function visibleArea() {
  const graph = ui.editor.graph;
  const s = graph.view.scale, t = graph.view.translate, c = graph.container;
  const w = Math.max(100, c.clientWidth - insets.left - insets.right);
  const h = Math.max(100, c.clientHeight - insets.top - insets.bottom);
  return { x: (c.scrollLeft + insets.left) / s - t.x, y: (c.scrollTop + insets.top) / s - t.y, width: w / s, height: h / s };
}

let cursorPos = { x: 0, y: 0 };
function placeCursor(p) {
  cursorPos = p;
  cursorEl.style.transform = `translate(${p.x - 4}px, ${p.y - 2}px)`;
}
/** The name on the AI cursor: the model's, e.g. "Qwen3 8B". */
let aiName = 'AI';
export function setAiName(name) { aiName = name || 'AI'; }
function say(text) { labelEl.textContent = aiName + ' · ' + t(text); }

async function glide(target, ms, onFrame) {
  const from = { ...cursorPos };
  const start = performance.now();
  for (;;) {
    checkStop();
    const k = Math.min(1, (performance.now() - start) / ms);
    const to = target();
    const e = ease(k);
    placeCursor({ x: from.x + (to.x - from.x) * e, y: from.y + (to.y - from.y) * e });
    if (onFrame) onFrame(e);
    if (k >= 1) return;
    await new Promise(requestAnimationFrame);
  }
}

async function click() {
  cursorEl.classList.add('pressed');
  await sleep(120);
  cursorEl.classList.remove('pressed');
}

function spotBelow(anchor, width) {
  const model = ui.editor.graph.getModel();
  const g = anchor.geometry;
  let bottom = g.y + g.height;
  for (const id in model.cells) {
    const c = model.cells[id];
    if (!model.isVertex(c) || !c.geometry) continue;
    const cg = c.geometry;
    if (cg.x < g.x + g.width && cg.x + cg.width > g.x && cg.y >= g.y) bottom = Math.max(bottom, cg.y + cg.height);
  }
  return { x: g.x + (g.width - width) / 2, y: bottom + 80 };
}

function pickAnchor() {
  const graph = ui.editor.graph;
  const named = graph.getModel().getCell('s3');
  if (named && named.geometry) return named;
  const vertices = graph.getChildVertices(graph.getDefaultParent());
  return vertices.length ? vertices[vertices.length - 1] : null;
}

/** Merges the edits made since `startIndex` into one undo step (one ⌘Z). */
function mergeUndoSince(startIndex) {
  const um = ui.editor.undoManager;
  const edits = um.history.slice(startIndex, um.indexOfNextAdd);
  if (edits.length === 0) return null;
  // createUndoableEdit, so undo/redo fire change events: repaint + autosave.
  const merged = ui.editor.graph.getModel().createUndoableEdit();
  for (const edit of edits) merged.changes.push(...edit.changes);
  um.history.splice(startIndex, edits.length, merged);
  um.indexOfNextAdd = startIndex + 1;
  return merged;
}

export function stopAi() { stopRequested = true; }

export function undoAi() {
  if (!lastAiEdit || !ui) return false;
  const um = ui.editor.undoManager;
  const idx = um.history.indexOf(lastAiEdit);
  if (idx < 0 || idx >= um.indexOfNextAdd) { lastAiEdit = null; return false; }
  if (idx === um.indexOfNextAdd - 1) {
    um.undo();
  } else {
    // You edited after the AI: only the AI's changes are reverted, yours stay.
    ui.editor.graph.getModel().beginUpdate();
    try { lastAiEdit.undo(); } finally { ui.editor.graph.getModel().endUpdate(); }
    um.history.splice(idx, 1);
    um.indexOfNextAdd -= 1;
  }
  lastAiEdit = null;
  return true;
}


export function hasAiEdit() { return lastAiEdit != null; }

/** Ids of the selected shapes, so the AI knows what you are pointing at. */
export function selectedIds() {
  const graph = ui?.editor?.graph;
  if (!graph) return [];
  return graph.getSelectionCells().map((c) => c.id).filter(Boolean);
}

// ---------------------------------------------------------------------------
// Calm Canvas: the editor's own menus, toolbar, shape library and page tabs are hidden;
// the board fills the window and Patoboard's floating islands drive the editor.
// The shape library and the Format panel come back as floating panels on request.
// ---------------------------------------------------------------------------

/** Room the floating panels take on each side of the window (CSS pixels). */
let insets = { left: 268, right: 396, top: 56, bottom: 74 };

/** The board's view (zoom and position), to put it back later; and clearing the selection. */
export function saveView() {
  if (!ui) return null;
  const v = ui.editor.graph.view;
  return { scale: v.scale, x: v.translate.x, y: v.translate.y };
}
export function restoreView(saved) {
  if (!ui || !saved) return;
  ui.editor.graph.view.scaleAndTranslate(saved.scale, saved.x, saved.y);
}
export function clearSelection() {
  if (ui) ui.editor.graph.clearSelection();
}

export function setInsets(next) {
  insets = { ...insets, ...next };
  const doc = frame.contentDocument;
  if (!doc) return;
  const r = doc.documentElement.style;
  r.setProperty('--pb-left', insets.left + 'px');
  r.setProperty('--pb-right', insets.right + 'px');
}

const CHROME_CSS = `
/* No scrollbars on the board (macOS drew them as a dark line along the edges): it pans
   with the trackpad, the mouse wheel and space-drag. */
.geDiagramContainer { scrollbar-width: none; }
.geDiagramContainer::-webkit-scrollbar { width: 0 !important; height: 0 !important; display: none; }
.geMenubarContainer, .geToolbarContainer, .geHsplit, .geTabContainer, .geFooterContainer,
.geStatus, .geSidebarFooter { display: none !important; }
.geEditor > .geDiagramContainer { position: absolute !important; inset: 0 !important;
  width: auto !important; height: auto !important; left: 0 !important; top: 0 !important; }
.geSidebarContainer { display: none !important; }
/* The shape library (Insert ▸ Shape library) and the editor's full Format panel (Format ▸ More
   options) dock inside the board's left and right edges, like the app's own panels. */
html.pb-shapes .geSidebarContainer:not(.geFormatContainer),
html.pb-format .geFormatContainer {
  display: block !important; position: absolute !important; z-index: 5;
  top: 0 !important; bottom: 0 !important; height: auto !important; width: 250px !important;
  overflow: auto; background: #FAF8F5 !important; box-shadow: 0 0 18px rgba(40,30,10,.06); }
html.pb-shapes .geSidebarContainer:not(.geFormatContainer) { left: var(--pb-left, 0px) !important; border: 0 !important; border-right: 1px solid rgba(40,30,10,.12) !important; }
html.pb-format .geFormatContainer { right: var(--pb-right, 0px) !important; left: auto !important; border: 0 !important; border-left: 1px solid rgba(40,30,10,.12) !important; }
html.pb-dark .geFormatContainer, html.pb-dark .geSidebarContainer { background: #222225 !important; border-color: rgba(255,255,255,.1) !important; }
/* The board: the warm paper canvas with a dot grid. */
.geEditor > .geDiagramContainer { background-color: #F5F3EF !important;
  background-image: radial-gradient(rgba(60,50,30,.16) 1px, transparent 1.3px) !important;
  background-size: 22px 22px !important; background-position: 0 0 !important; background-attachment: local !important; }
.geEditor > .geDiagramContainer > svg { background: transparent !important; }
html.pb-dark .geEditor > .geDiagramContainer { background-color: #19191B !important;
  background-image: radial-gradient(rgba(255,255,255,.09) 1px, transparent 1.3px) !important; }
/* Grid hidden (Settings → Board & app): the plain paper. */
html.pb-nogrid .geEditor > .geDiagramContainer { background-image: none !important; }

/* ---- the editor's own controls in Patoboard's look (Studio layout, warm palette) ---- */
html, body, .geEditor, .mxPopupMenu, .geDialog, .geFormatContainer, .geSidebarContainer, .mxTooltip, input, select, button, textarea {
  font-family: -apple-system, BlinkMacSystemFont, "SF Pro Text", "Helvetica Neue", "IBM Plex Sans Arabic", sans-serif !important; }
/* the right-click menu */
.mxPopupMenu { background: #FFFFFF !important;
  border: 1px solid rgba(40,30,10,.10) !important; border-radius: 8px !important; padding: 5px !important;
  box-shadow: 0 1px 2px rgba(40,30,10,.05), 0 10px 34px rgba(40,30,10,.12) !important; }
.mxPopupMenu table { border-collapse: separate !important; border-spacing: 0 !important; }
.mxPopupMenuItem { font-size: 12.5px !important; color: #1F1E1C !important; padding: 5px 10px !important; }
.mxPopupMenuItem:first-child { border-radius: 5px 0 0 5px; } .mxPopupMenuItem:last-child { border-radius: 0 5px 5px 0; }
.mxPopupMenuItemHover > td, .mxPopupMenuItemHover { background: rgba(40,30,10,.075) !important; color: #1F1E1C !important; }
.mxPopupMenu hr { border: 0 !important; border-top: 1px solid rgba(40,30,10,.08) !important; margin: 4px 6px !important; }
html.pb-dark .mxPopupMenu { background: #2A2A2E !important; border-color: rgba(255,255,255,.08) !important; }
html.pb-dark .mxPopupMenuItem { color: #EDEBE7 !important; }
html.pb-dark .mxPopupMenuItemHover > td, html.pb-dark .mxPopupMenuItemHover { background: rgba(255,255,255,.09) !important; color: #EDEBE7 !important; }
/* dialogs and buttons */
.geDialog { border-radius: 10px !important; border: 1px solid rgba(40,30,10,.08) !important; box-shadow: 0 1px 2px rgba(40,30,10,.05), 0 16px 44px rgba(40,30,10,.16) !important; }
.geBtn { height: 28px !important; min-width: 64px; padding: 0 12px !important; border-radius: 6px !important; border: 1px solid rgba(40,30,10,.15) !important;
  background: #FFFFFF !important; color: #4F4C46 !important; box-shadow: none !important; font-size: 12.5px !important; font-weight: 500 !important; }
.geBtn:hover { border-color: #8E8A83 !important; color: #1F1E1C !important; }
.gePrimaryBtn, .geBtn.gePrimaryBtn { background: #1F1E1C !important; color: #FFFFFF !important; border-color: #1F1E1C !important; }
html.pb-dark .geBtn { background: #2A2A2E !important; color: #C2BFB9 !important; border-color: rgba(255,255,255,.15) !important; }
html.pb-dark .gePrimaryBtn, html.pb-dark .geBtn.gePrimaryBtn { background: #EDEBE7 !important; color: #19191B !important; border-color: #EDEBE7 !important; }
.geDialog input[type=text], .geDialog textarea, .geDialog select, .geFormatContainer input[type=text], .geFormatContainer select {
  border-radius: 6px !important; border: 1px solid rgba(40,30,10,.15) !important; }
.geDialog input:focus, .geDialog textarea:focus, .geFormatContainer input:focus { outline: none !important; border-color: #4F4C46 !important; }
html.pb-dark .geDialog input:focus, html.pb-dark .geDialog textarea:focus, html.pb-dark .geFormatContainer input:focus { border-color: #C2BFB9 !important; }
input[type=checkbox], input[type=radio] { accent-color: #1F1E1C; }
/* tooltips */
.mxTooltip { background: #1F1E1C !important; color: #FFFFFF !important; border: 0 !important; border-radius: 6px !important;
  font-size: 11.5px !important; padding: 4px 8px !important; box-shadow: 0 4px 12px rgba(0,0,0,.2) !important; }
/* the Style panel's tabs and sections */
.geFormatTitle { font-size: 12px !important; font-weight: 550 !important; color: #8E8A83 !important; border: 0 !important; background: transparent !important; }
.geFormatTitle.geActiveFormatTitle { color: #1F1E1C !important; box-shadow: inset 0 -2px 0 #4F4C46; }
html.pb-dark .geFormatTitle.geActiveFormatTitle { color: #EDEBE7 !important; box-shadow: inset 0 -2px 0 #C2BFB9; }
.geFormatSection { border-color: rgba(40,30,10,.08) !important; }
/* selection rectangle */
.mxRubberband { border: 1px solid #4F4C46 !important; background: rgba(40,30,10,.08) !important; }
html.pb-dark .mxRubberband { border-color: #C2BFB9 !important; background: rgba(255,255,255,.08) !important; }
/* the shape library: its search box and titles */
.geSidebarContainer .geTitle { border-radius: 6px; font-size: 12px !important; }
.geSearchSidebar input { border-radius: 8px !important; border: 1px solid rgba(40,30,10,.15) !important; }
`;

/** Selection handles, guides and hover arrows in Patoboard's ink, not the editor's blue. */
function accentColors(win) {
  const amber = dark ? '#C2BFB9' : '#4F4C46';
  const C = win.mxConstants;
  C.HANDLE_FILLCOLOR = amber;
  C.VERTEX_SELECTION_COLOR = amber;
  C.EDGE_SELECTION_COLOR = amber;
  C.GUIDE_COLOR = amber;
  C.DEFAULT_VALID_COLOR = amber;
  C.CONNECT_HANDLE_FILLCOLOR = dark ? '#303034' : '#F0EDE7';
  const H = win.HoverIcons?.prototype;
  if (H && win.HoverIcons.createTriangle) {
    H.arrowFill = amber;
    for (const [k, d] of [['triangleUp', 'up'], ['triangleRight', 'right'], ['triangleDown', 'down'], ['triangleLeft', 'left']]) {
      H[k] = win.HoverIcons.createTriangle(d, amber, '#fff');
    }
  }
  // The handles are images made once at start-up: made again in ink, and handed to the
  // handlers that draw them.
  const svg = win.Graph?.createSvgImage;
  if (H && svg) {
    H.mainHandle = svg(18, 18, `<circle cx="9" cy="9" r="5" stroke="#fff" fill="${amber}"/>`);
    H.endMainHandle = svg(18, 18, `<circle cx="9" cy="9" r="6" stroke="#fff" fill="${amber}"/>`);
    H.terminalHandle = svg(22, 22, `<circle cx="11" cy="11" r="6" stroke="#fff" fill="${amber}"/><circle cx="11" cy="11" r="3" stroke="#fff" fill="transparent"/>`);
    H.endTerminalHandle = svg(22, 22, `<circle cx="11" cy="11" r="7" stroke="#fff" fill="${amber}"/><circle cx="11" cy="11" r="3" stroke="#fff" fill="transparent"/>`);
    H.rotationHandle = svg(16, 16, `<path stroke="${amber}" fill="${amber}" d="M15.55 5.55L11 1v3.07C7.06 4.56 4 7.92 4 12s3.05 7.44 7 7.93v-2.02c-2.84-.48-5-2.94-5-5.91s2.16-5.43 5-5.91V10l4.55-4.45zM19.93 11c-.17-1.39-.72-2.73-1.62-3.89l-1.42 1.42c.54.75.88 1.6 1.02 2.47h2.02zM13 17.9v2.02c1.39-.17 2.74-.71 3.9-1.61l-1.44-1.44c-.75.54-1.59.89-2.46 1.03zm3.89-2.42l1.42 1.41c.9-1.16 1.45-2.5 1.62-3.89h-2.02c-.14.87-.48 1.72-1.02 2.48z"/>`, 24, 24);
    const V = win.mxVertexHandler.prototype, E = win.mxEdgeHandler.prototype;
    V.handleImage = H.mainHandle;
    E.handleImage = H.mainHandle;
    E.endHandleImage = H.endMainHandle;
    E.terminalHandleImage = H.terminalHandle;
    E.endTerminalHandleImage = H.endTerminalHandle;
  }
}

function calmChrome(win) {
  const doc = win.document;
  if (!doc.getElementById('pb-chrome')) {
    const st = doc.createElement('style');
    st.id = 'pb-chrome';
    st.textContent = CHROME_CSS;
    doc.head.appendChild(st);
  }
  doc.documentElement.classList.toggle('pb-dark', dark);
  applyPrefs();
  doc.title = 'Patoboard';
  accentColors(win);
  ui.hsplitPosition = 0;
  ui.formatWidth = 0;
  if (typeof ui.refresh === 'function') ui.refresh(true);
  setInsets({});
  const graph = ui.editor.graph;
  const report = () => hooks.view({ zoom: Math.round(graph.view.scale * 100) });
  graph.view.addListener(win.mxEvent.SCALE, report);
  graph.view.addListener(win.mxEvent.SCALE_AND_TRANSLATE, report);
  // The style panel follows the selection: it hides when nothing is selected.
  graph.getSelectionModel().addListener(win.mxEvent.CHANGE, () => {
    if (graph.isSelectionEmpty() && panels.format) setPanel('format', false);
    hooks.selection();
  });
  // Style changes (undo, the Format tab) also update the Format tab.
  graph.getModel().addListener(win.mxEvent.CHANGE, () => hooks.selection());
  // Leaving the pen with Escape puts the Select tool back.
  if (graph.freehand) graph.addListener('freehandStateChanged', () => hooks.view({ tool: graph.freehand.isDrawing() ? 'pen' : 'select' }));
  report();
}

/** Moves the view so the diagram sits in the middle of the visible area. */
function centerInView() {
  if (!ui) return;
  const graph = ui.editor.graph;
  const b = graph.getGraphBounds();
  if (!b || b.width === 0) return;
  const c = graph.container;
  const visW = c.clientWidth - insets.left - insets.right;
  const visH = c.clientHeight - insets.top - insets.bottom;
  const midX = b.x + b.width / 2, midY = b.y + b.height / 2;
  c.scrollLeft += midX - (c.scrollLeft + insets.left + visW / 2);
  c.scrollTop += midY - (c.scrollTop + insets.top + visH / 2);
}

function action(name) {
  const a = ui?.actions.get(name);
  if (a && a.isEnabled()) a.funct();
  reportZoomSoon();
}

/** The editor animates zooming, so the label is updated once it has settled. */
function reportZoomSoon() {
  for (const ms of [80, 300, 700]) setTimeout(() => ui && hooks.view({ zoom: Math.round(ui.editor.graph.view.scale * 100) }), ms);
}
export const undo = () => action('undo');
export const redo = () => action('redo');
export const zoomIn = () => action('zoomIn');
export const zoomOut = () => action('zoomOut');

/** Fits the board into the visible area; when it already fits, goes back to 100%. */
export function fitOrReset() {
  if (!ui) return;
  const graph = ui.editor.graph;
  reportZoomSoon();
  if (fitScale != null && Math.abs(graph.view.scale - fitScale) < 0.01) { fitScale = null; graph.zoomTo(1); centerInView(); return; }
  const b = graph.getGraphBounds();
  const c = graph.container;
  const s = graph.view.scale;
  const w = (c.clientWidth - insets.left - insets.right - 80) / (b.width / s);
  const h = (c.clientHeight - insets.top - insets.bottom - 80) / (b.height / s);
  graph.zoomTo(Math.max(0.1, Math.min(2, w, h)));
  fitScale = graph.view.scale;
  centerInView();
}
let fitScale = null;

const SHAPES = {
  rect: { w: 150, h: 60, label: '', style: 'rounded=1;whiteSpace=wrap;html=1;arcSize=14;' },
  ellipse: { w: 120, h: 80, label: '', style: 'ellipse;whiteSpace=wrap;html=1;' },
  text: { w: 120, h: 30, label: t('Text'), style: 'text;html=1;align=center;verticalAlign=middle;whiteSpace=wrap;' },
  sticky: { w: 160, h: 140, label: '', style: 'shape=note;size=16;whiteSpace=wrap;html=1;fillColor=#FFE58A;strokeColor=#E6C34A;fontColor=#3B2F00;align=left;verticalAlign=top;spacingLeft=10;spacingTop=10;' },
};

/** Runs a tool from the bottom island. Shapes appear in the middle of what you see. */
export function tool(name, { here = false } = {}) {
  if (!ui) return;
  const graph = ui.editor.graph;
  if (graph.freehand && graph.freehand.isDrawing()) graph.freehand.stopDrawing();
  if (name === 'select') return;
  if (name === 'pen') {
    if (graph.freehand) graph.freehand.startDrawing();
    return;
  }
  const v = visibleArea();
  // Each new shape lands a little lower and to the right, so several don't stack.
  const n = (tool.count = ((tool.count || 0) + 1) % 6);
  let cx = Math.round(v.x + v.width / 2 + n * 18), cy = Math.round(v.y + v.height / 2 + n * 18);
  if (here && lastMenuPoint) { cx = Math.round(lastMenuPoint.x); cy = Math.round(lastMenuPoint.y); }
  const parent = graph.getDefaultParent();
  let cell;
  graph.getModel().beginUpdate();
  try {
    if (name === 'arrow') {
      cell = graph.insertEdge(parent, null, '', null, null, 'endArrow=classic;html=1;rounded=0;');
      cell.geometry.setTerminalPoint(new (frame.contentWindow.mxPoint)(cx - 60, cy), true);
      cell.geometry.setTerminalPoint(new (frame.contentWindow.mxPoint)(cx + 60, cy), false);
    } else {
      const sh = SHAPES[name];
      const spot = freeSpot(cx - sh.w / 2, cy - sh.h / 2, sh.w, sh.h);
      cell = graph.insertVertex(parent, null, sh.label, spot.x, spot.y, sh.w, sh.h, sh.style);
    }
  } finally {
    graph.getModel().endUpdate();
  }
  graph.setSelectionCell(cell);
  graph.container.focus();
  if (name !== 'arrow') graph.startEditingAtCell(cell);
}

/** Places a diagram's shapes and routes its arrows with ELK's layered layout (bundled with the
 *  editor): shapes in rows with few crossings, and arrows that go around shapes instead of
 *  through them. Returns what `layoutDiagram` does plus `routes` (arrow → points relative to the
 *  diagram's top-left: start, bends, end), or null when ELK isn't there or fails. */
async function elkLayout(nodes, arrows, layout, W, H) {
  const win = frame.contentWindow;
  if (!win?.ELK || nodes.length < 2) return null;
  const right = layout === 'right';
  const ids = new Set(nodes.map((n) => n.key));
  const inner = arrows.filter((a) => ids.has(a.from.key) && ids.has(a.to.key) && a.from.key !== a.to.key);
  const graph = {
    id: 'root',
    layoutOptions: {
      'elk.algorithm': 'layered', 'elk.direction': right ? 'RIGHT' : 'DOWN', 'elk.edgeRouting': 'ORTHOGONAL',
      'elk.spacing.nodeNode': '40', 'elk.layered.spacing.nodeNodeBetweenLayers': '60',
      'elk.spacing.edgeNode': '25', 'elk.layered.spacing.edgeNodeBetweenLayers': '25', 'elk.spacing.edgeEdge': '15',
      'elk.layered.nodePlacement.strategy': 'NETWORK_SIMPLEX',
      'elk.layered.nodePlacement.favorStraightEdges': 'true',
      // Keep the AI's order of steps where it can (the first branch stays on the left).
      'elk.layered.considerModelOrder.strategy': 'NODES_AND_EDGES',
      'elk.edgeLabels.inline': 'false',
    },
    children: nodes.map((n) => ({ id: n.key, width: W, height: H })),
    edges: inner.map((a, i) => ({ id: 'e' + i, sources: [a.from.key], targets: [a.to.key],
      labels: a.label ? [{ text: a.label, width: 8 * a.label.length + 8, height: 16 }] : [] })),
  };
  let out;
  try { out = await new win.ELK().layout(graph); } catch (e) { console.warn('ELK layout failed', e); return null; }
  const at = {};
  for (const c of out.children) at[c.id] = { x: Math.round(c.x), y: Math.round(c.y) };
  const routes = new Map();
  for (const e of out.edges || []) {
    const s = e.sections?.[0];
    if (!s) continue;
    routes.set(inner[Number(e.id.slice(1))], [s.startPoint, ...(s.bendPoints || []), s.endPoint].map((p) => ({ x: Math.round(p.x), y: Math.round(p.y) })));
  }
  // Drawn top to bottom (left to right), like a person would.
  const order = [...nodes].sort((a, b) => (right ? at[a.key].x - at[b.key].x || at[a.key].y - at[b.key].y : at[a.key].y - at[b.key].y || at[a.key].x - at[b.key].x));
  const xs = Object.values(at);
  return { at, order, routes, width: Math.max(...xs.map((p) => p.x)) + W, height: Math.max(...xs.map((p) => p.y)) + H };
}

/** Where an arrow's route meets a shape, as the editor's exit/entry point (0–1 across it). */
function sidePoint(p, box) {
  const fx = Math.min(1, Math.max(0, (p.x - box.x) / box.width));
  const fy = Math.min(1, Math.max(0, (p.y - box.y) / box.height));
  return { fx: Math.round(fx * 100) / 100, fy: Math.round(fy * 100) / 100 };
}

/** Places a diagram's shapes: a tidy tree (or a top-down / left-right flow). Each shape hangs
 *  under its first parent; several roots sit side by side. Returns positions relative to
 *  the diagram's top-left, the drawing order (parents first) and the size. */
function layoutDiagram(nodes, arrows, layout, W, H) {
  const GX = 40, GY = 70;
  const byKey = new Map(nodes.map((n) => [n.key, n]));
  const kids = new Map(nodes.map((n) => [n.key, []]));
  const hasParent = new Set();
  for (const a of arrows) {
    const f = a.from.key, t = a.to.key;
    if (f && t && byKey.has(f) && byKey.has(t) && !hasParent.has(t) && f !== t) { kids.get(f).push(t); hasParent.add(t); }
  }
  const roots = nodes.filter((n) => !hasParent.has(n.key)).map((n) => n.key);
  const seen = new Set();
  const order = [];
  const right = layout === 'right';
  const breadth = right ? H : W;  // across the tree
  const depthStep = (right ? W : H) + (right ? GX + 30 : GY);
  const span = new Map();
  const measure = (key) => {
    if (seen.has(key)) return 0;
    seen.add(key);
    const ks = kids.get(key).filter((c) => !seen.has(c));
    kids.set(key, ks);
    const w = ks.reduce((sum, c) => sum + measure(c), 0) + Math.max(0, ks.length - 1) * GX;
    span.set(key, Math.max(breadth, w));
    return span.get(key);
  };
  const at = {};
  let offset = 0;
  const place = (key, start, depth) => {
    const mid = start + span.get(key) / 2;
    at[key] = right ? { x: depth * depthStep, y: mid - H / 2 } : { x: mid - W / 2, y: depth * depthStep };
    order.push(byKey.get(key));
    let s = start + (span.get(key) - (kids.get(key).reduce((t, c) => t + span.get(c), 0) + Math.max(0, kids.get(key).length - 1) * GX)) / 2;
    for (const c of kids.get(key)) { place(c, s, depth + 1); s += span.get(c) + GX; }
  };
  for (const r of roots.length ? roots : [nodes[0].key]) {
    if (seen.has(r)) continue;
    measure(r);
    place(r, offset, 0);
    offset += span.get(r) + GX * 2;
  }
  // Shapes only reachable through a cycle are placed after the rest.
  for (const n of nodes) if (!at[n.key]) { measure(n.key); place(n.key, offset, 0); offset += span.get(n.key) + GX * 2; }
  const xs = Object.values(at);
  const width = Math.max(...xs.map((p) => p.x)) + W, height = Math.max(...xs.map((p) => p.y)) + H;
  return { at, order, width, height };
}

/** The nearest place around (x, y) where a w×h shape overlaps nothing, searching outwards. */
function freeSpot(x, y, w, h, ignore = null) {
  const model = ui.editor.graph.getModel();
  const boxes = Object.values(model.cells).filter((c) => c !== ignore && model.isVertex(c) && c.geometry && !c.geometry.relative).map((c) => c.geometry);
  const free = (px, py) => boxes.every((g) => px + w + 20 <= g.x || px >= g.x + g.width + 20 || py + h + 20 <= g.y || py >= g.y + g.height + 20);
  for (let r = 0; r <= 12; r++) {
    for (const [dx, dy] of [[0, 1], [0, -1], [1, 0], [-1, 0], [1, 1], [-1, 1], [1, -1], [-1, -1]]) {
      const px = x + dx * r * 40, py = y + dy * r * 40;
      if (free(px, py)) return { x: px, y: py };
    }
  }
  return { x, y };
}

const panels = { shapes: false, format: false };
/** Shows or hides the editor's shape library or Format panel as a floating panel. */
export function setPanel(which, on) {
  if (!ui) return false;
  panels[which] = on ?? !panels[which];
  const html = frame.contentDocument.documentElement;
  html.classList.toggle('pb-' + which, panels[which]);
  if (which === 'shapes') ui.hsplitPosition = panels.shapes ? 250 : 0;
  if (which === 'format') ui.formatWidth = panels.format ? 250 : 0;
  ui.refresh(true);
  if (which === 'format' && panels.format && ui.format) ui.format.refresh();
  hooks.view({ panels: { ...panels } });
  return panels[which];
}
export const panelOpen = (which) => panels[which];

// ---------------------------------------------------------------------------
// The Format tab: the style of the selection, and changing it (each change is one undo step).
// ---------------------------------------------------------------------------

/** The selection's style, read from its first shape (and the first arrow), or null. */
export function selectionStyle() {
  if (!ui) return null;
  const graph = ui.editor.graph, model = graph.getModel();
  const cells = graph.getSelectionCells();
  if (!cells.length) return null;
  const shapes = cells.filter((c) => model.isVertex(c)), arrows = cells.filter((c) => model.isEdge(c));
  const styleOf = (c) => (graph.getCurrentCellStyle ? graph.getCurrentCellStyle(c) : graph.getCellStyle(c)) || {};
  const first = styleOf(cells[0]);
  const shape = shapes[0] ? styleOf(shapes[0]) : {};
  const fontStyle = Number(first.fontStyle || 0);
  const arrow = arrows[0] ? styleOf(arrows[0]) : {};
  return {
    // The raw styles, for the Format tab's other controls.
    style: first, shapeStyle: shape, arrowStyle: arrow,
    count: cells.length, shapes: shapes.length, arrows: arrows.length,
    fill: shape.fillColor ?? null, stroke: first.strokeColor ?? null, font: first.fontColor ?? null,
    fontSize: Number(first.fontSize || 12), bold: !!(fontStyle & 1), italic: !!(fontStyle & 2), underline: !!(fontStyle & 4),
    align: first.align || 'center', width: Number(first.strokeWidth || 1), dashed: first.dashed === 1 || first.dashed === '1',
    rounded: shape.rounded === 1 || shape.rounded === '1',
  };
}

/** Sets a style value on the selection: on shapes only, arrows only, or all. */
export function setStyle(key, value, { only } = {}) {
  if (!ui) return;
  const graph = ui.editor.graph, model = graph.getModel();
  let cells = graph.getSelectionCells();
  if (only === 'shapes') cells = cells.filter((c) => model.isVertex(c));
  if (only === 'arrows') cells = cells.filter((c) => model.isEdge(c));
  if (cells.length) graph.setCellStyles(key, value, cells);
}

/** Sets several style values on the selection as one undo step; null removes a value. */
export function setStyles(values, { only } = {}) {
  if (!ui) return;
  const graph = ui.editor.graph, model = graph.getModel();
  let cells = graph.getSelectionCells();
  if (only === 'shapes') cells = cells.filter((c) => model.isVertex(c));
  if (only === 'arrows') cells = cells.filter((c) => model.isEdge(c));
  if (!cells.length) return;
  model.beginUpdate();
  try { for (const [k, v] of Object.entries(values)) graph.setCellStyles(k, v, cells); } finally { model.endUpdate(); }
}

/** Runs one of the editor's own style commands (copyStyle, pasteStyle, editStyle, …). */
export function styleCommand(name) {
  const a = ui?.actions.get(name);
  if (a && a.isEnabled()) a.funct();
}

/** Bold (1), italic (2), underline (4) or strikethrough (8) on or off for the selection. */
export function toggleFontStyle(bit) {
  if (!ui) return;
  const graph = ui.editor.graph;
  const cells = graph.getSelectionCells();
  if (cells.length) graph.toggleCellStyleFlags('fontStyle', bit, cells);
}

/** Brings the selection to the front or sends it to the back. */
export function arrange(where) {
  if (!ui) return;
  const graph = ui.editor.graph;
  if (!graph.isSelectionEmpty()) graph.orderCells(where === 'back');
}

// ---------------------------------------------------------------------------
// Real AI edits (phase 4): checked tool calls from Rust, animated with the AI cursor.
// All edits of one answer become one undo step.
// ---------------------------------------------------------------------------

const KIND = {
  rectangle: { w: 150, h: 60, style: 'whiteSpace=wrap;html=1;' },
  rounded: { w: 150, h: 60, style: 'rounded=1;whiteSpace=wrap;html=1;arcSize=14;' },
  ellipse: { w: 130, h: 80, style: 'ellipse;whiteSpace=wrap;html=1;' },
  decision: { w: 140, h: 90, style: 'rhombus;whiteSpace=wrap;html=1;' },
  sticky: { w: 160, h: 120, style: SHAPES.sticky.style },
  text: { w: 140, h: 30, style: SHAPES.text.style },
  circle: { w: 90, h: 90, style: 'ellipse;whiteSpace=wrap;html=1;aspect=fixed;' },
  triangle: { w: 100, h: 90, style: 'triangle;whiteSpace=wrap;html=1;direction=north;' },
  hexagon: { w: 140, h: 80, style: 'shape=hexagon;perimeter=hexagonPerimeter2;whiteSpace=wrap;html=1;size=0.2;' },
  cylinder: { w: 80, h: 100, style: 'shape=cylinder3;whiteSpace=wrap;html=1;boundedLbl=1;backgroundOutline=1;size=12;' },
  cloud: { w: 150, h: 90, style: 'ellipse;shape=cloud;whiteSpace=wrap;html=1;spacingLeft=30;spacingRight=30;spacingTop=8;' },
  parallelogram: { w: 150, h: 60, style: 'shape=parallelogram;perimeter=parallelogramPerimeter;whiteSpace=wrap;html=1;size=0.15;' },
  document: { w: 140, h: 80, style: 'shape=document;whiteSpace=wrap;html=1;boundedLbl=1;size=0.2;' },
  person: { w: 40, h: 70, style: 'shape=umlActor;verticalLabelPosition=bottom;verticalAlign=top;html=1;outlineConnect=0;' },
  subprocess: { w: 160, h: 60, style: 'shape=process;whiteSpace=wrap;html=1;backgroundOutline=1;size=0.08;' },
  manual_input: { w: 150, h: 64, style: 'shape=manualInput;whiteSpace=wrap;html=1;size=14;boundedLbl=1;' },
  delay: { w: 140, h: 60, style: 'shape=delay;whiteSpace=wrap;html=1;' },
  data_store: { w: 150, h: 60, style: 'shape=dataStorage;whiteSpace=wrap;html=1;fixedSize=1;size=12;' },
  multi_document: { w: 150, h: 84, style: 'shape=mxgraph.flowchart.multi-document;whiteSpace=wrap;html=1;boundedLbl=1;' },
  card: { w: 140, h: 80, style: 'shape=card;whiteSpace=wrap;html=1;size=16;boundedLbl=1;' },
  folder: { w: 140, h: 84, style: 'shape=folder;whiteSpace=wrap;html=1;tabWidth=44;tabHeight=14;tabPosition=left;spacingTop=10;' },
  cube: { w: 130, h: 80, style: 'shape=cube;whiteSpace=wrap;html=1;size=12;boundedLbl=1;darkOpacity=0.05;darkOpacity2=0.1;' },
  callout: { w: 160, h: 90, style: 'shape=callout;whiteSpace=wrap;html=1;perimeter=calloutPerimeter;size=18;position=0.25;base=18;spacingBottom=16;rounded=1;arcSize=10;' },
  step: { w: 150, h: 60, style: 'shape=step;perimeter=stepPerimeter;whiteSpace=wrap;html=1;fixedSize=1;size=18;' },
  block_arrow: { w: 150, h: 70, style: 'shape=singleArrow;whiteSpace=wrap;html=1;arrowWidth=0.55;arrowSize=0.28;' },
  trapezoid: { w: 150, h: 60, style: 'shape=trapezoid;perimeter=trapezoidPerimeter;whiteSpace=wrap;html=1;fixedSize=1;size=18;' },
  star: { w: 100, h: 96, style: 'shape=mxgraph.basic.star;whiteSpace=wrap;html=1;verticalLabelPosition=bottom;verticalAlign=top;' },
};
// Arrows by meaning (the AI's "style"); the editor's names for their ends.
const ARROW = {
  flow: '',
  dashed: 'dashed=1;',
  dotted: 'dashed=1;dashPattern=1 4;',
  'two-way': 'startArrow=classic;startFill=1;',
  line: 'endArrow=none;',
  inherits: 'endArrow=block;endFill=0;endSize=12;',
  contains: 'startArrow=diamondThin;startFill=1;startSize=16;endArrow=none;',
  'one-to-one': 'startArrow=ERmandOne;endArrow=ERmandOne;startFill=0;endFill=0;startSize=10;endSize=10;',
  'one-to-many': 'startArrow=ERmandOne;endArrow=ERmany;startFill=0;endFill=0;startSize=10;endSize=10;',
  'many-to-many': 'startArrow=ERmany;endArrow=ERmany;startFill=0;endFill=0;startSize=10;endSize=10;',
};
const COLOR = {
  yellow: ['#FFF4C2', '#D6B400'], orange: ['#FFE3C2', '#E0860B'], red: ['#FFD9D6', '#D0393E'],
  pink: ['#FFE0EF', '#D6458A'], purple: ['#EBE3FF', '#7C5CD6'], blue: ['#DDEBFF', '#3B7BD9'],
  green: ['#DDF5E6', '#2F9E6B'], gray: ['#EEEDEA', '#8E8A83'], white: ['#FFFFFF', '#1F1E1C'],
};

const hexRgb = (h) => { h = h.replace('#', ''); if (h.length === 3) h = [...h].map((c) => c + c).join(''); return [0, 2, 4].map((i) => parseInt(h.slice(i, i + 2), 16)); };
const toHex = (rgb) => '#' + rgb.map((v) => Math.max(0, Math.min(255, Math.round(v))).toString(16).padStart(2, '0')).join('').toUpperCase();
const darker = (h, f = 0.72) => toHex(hexRgb(h).map((v) => v * f));
const light = (h) => { const [r, g, b] = hexRgb(h).map((v) => v / 255); return 0.2126 * r + 0.7152 * g + 0.0722 * b > 0.55; };

/** A colour of the AI's (a name or a hex colour) as fill, line and text. */
function paint(color) {
  if (!color) return null;
  const c = String(color).toLowerCase();
  if (COLOR[c]) return { fill: COLOR[c][0], stroke: COLOR[c][1], font: null };
  if (/^#[0-9a-f]{3}([0-9a-f]{3})?$/i.test(c)) return hexPaint(c);
  return null;
}
// A strong colour gets white text and a darker edge; a light one, dark text.
const hexPaint = (hex) => {
  const isLight = light(hex);
  return { fill: hex.toUpperCase(), stroke: isLight ? darker(hex, 0.6) : darker(hex), font: isLight ? '#1F1E1C' : '#FFFFFF' };
};
const paintStyle = (color) => {
  const p = paint(color);
  return p ? `fillColor=${p.fill};strokeColor=${p.stroke};` + (p.font ? `fontColor=${p.font};` : '') : '';
};
/** A new shape's style: its kind, then its colour. */
const shapeStyle = (kind, color) => kind.style + paintStyle(color);
/** A new arrow's style: its route, its meaning and its colour. */
function arrowStyle(base, style, color) {
  let out = base + (ARROW[style] || '');
  const p = paint(color);
  if (p) out += `strokeColor=${p.stroke};`;
  return out;
}

/** Restyles cells with the AI's style_shapes values (only those given). */
function restyle(cells, st) {
  const graph = ui.editor.graph, model = graph.getModel();
  const set = (k, v, list = cells) => { if (list.length) graph.setCellStyles(k, v, list); };
  const shapes = cells.filter((c) => c.vertex), arrows = cells.filter((c) => c.edge);
  model.beginUpdate();
  try {
    if (st.fill != null) set('fillColor', st.fill === 'none' ? 'none' : (paint(st.fill)?.fill ?? 'none'), shapes);
    if (st.line != null) set('strokeColor', st.line === 'none' ? 'none' : (paint(st.line)?.stroke ?? null));
    if (st.fill != null && st.text == null && st.fill !== 'none') { const p = paint(st.fill); if (p?.font) set('fontColor', p.font, shapes); }
    if (st.text != null) { const c = String(st.text).toLowerCase(); set('fontColor', c === 'white' ? '#FFFFFF' : (/^#/.test(c) ? paint(c)?.fill : paint(c)?.stroke) || null); }
    if (st.font) set('fontFamily', st.font);
    if (st.font_size) set('fontSize', st.font_size);
    if (st.bold != null) for (const c of cells) { const fs = Number(graph.getCurrentCellStyle(c).fontStyle || 0); graph.setCellStyles('fontStyle', st.bold ? fs | 1 : fs & ~1, [c]); }
    if (st.corners) set('rounded', st.corners === 'rounded' ? 1 : 0);
    if (st.line_width != null) set('strokeWidth', st.line_width);
    if (st.line_style) { set('dashed', st.line_style === 'solid' ? 0 : 1); set('dashPattern', st.line_style === 'dotted' ? '1 4' : null); }
    if (st.shadow != null) set('shadow', st.shadow ? 1 : 0);
    if (st.hand_drawn != null) { set('sketch', st.hand_drawn ? 1 : 0); if (st.hand_drawn) { set('curveFitting', 1); set('jiggle', 2); } }
  } finally { model.endUpdate(); }
}

const GAP = 70;

let run = null; // { undoStart } while an answer is editing the board

/** Call before an answer that may edit the board. */
export function beginAiRun() {
  if (!ui) return;
  stopRequested = false;
  const um = ui.editor.undoManager;
  // Every typed letter is an undo step; the editor keeps 100. Unlimited while the AI works, so
  // its first steps are never dropped before they are merged into one.
  run = { undoStart: um.indexOfNextAdd, size: um.size };
  um.size = 0;
}

/** Call when the answer is over. Returns true if it changed the board. */
export function endAiRun() {
  if (!run || !ui) return false;
  cursorEl.classList.remove('visible');
  trailLine.style.opacity = '0';
  const merged = mergeUndoSince(run.undoStart);
  const um = ui.editor.undoManager;
  um.size = Math.max(run.size || 100, um.history.length);
  run = null;
  if (merged) { lastAiEdit = merged; showAllIfHidden(); }
  return !!merged;
}

/** After the AI drew: if part of the board is out of view, zoom out (never in) and centre it,
 *  so a long diagram isn't cut off at the window's edge. */
function showAllIfHidden() {
  const graph = ui.editor.graph;
  const b = graph.getGraphBounds();
  if (!b || b.width === 0) return;
  const c = graph.container;
  const visW = c.clientWidth - insets.left - insets.right, visH = c.clientHeight - insets.top - insets.bottom;
  const left = c.scrollLeft + insets.left, top = c.scrollTop + insets.top;
  const inside = b.x >= left && b.y >= top && b.x + b.width <= left + visW && b.y + b.height <= top + visH;
  if (inside) return;
  const s = graph.view.scale;
  const fit = Math.min((visW - 120) / (b.width / s), (visH - 160) / (b.height / s));
  if (fit < s) { graph.zoomTo(Math.max(0.25, fit)); reportZoomSoon(); }
  centerInView();
}

/** Where a w×h shape goes next to `near` (diagram coordinates), avoiding other shapes. */
function spotNear(near, position, w, h, ignore) {
  const g = near.geometry;
  let x = g.x + g.width + GAP, y = g.y + (g.height - h) / 2;
  if (position === 'below') { x = g.x + (g.width - w) / 2; y = g.y + g.height + GAP; }
  if (position === 'above') { x = g.x + (g.width - w) / 2; y = g.y - GAP - h; }
  if (position === 'left') { x = g.x - GAP - w; y = g.y + (g.height - h) / 2; }
  return freeSpot(Math.round(x), Math.round(y), w, h, ignore);
}

const center = (c) => toScreen(c.geometry.x + c.geometry.width / 2, c.geometry.y + c.geometry.height / 2);

/** Speed: 1 = normal, 0.45 = fast, 0 = instant (no cursor). */
function timing(speed) { return speed === 'instant' ? 0 : speed === 'fast' ? 0.45 : 1; }

async function showCursor(k) {
  if (!k || cursorEl.classList.contains('visible')) return;
  const box = overlay.getBoundingClientRect();
  placeCursor({ x: box.width - insets.right - 180, y: box.height * 0.35 });
  cursorEl.classList.add('visible');
}

async function typeInto(cell, text, k) {
  const model = ui.editor.graph.getModel();
  if (!k) { model.setValue(cell, text); return; }
  const step = Math.max(1, Math.ceil(text.length / 40)); // long labels type in chunks
  // Not stopped half-way: a Stop during typing lets the label finish, then stops.
  for (let i = step; i < text.length + step; i += step) {
    model.setValue(cell, text.slice(0, i));
    await sleep(45 * k);
  }
}

/** Applies checked calls one by one. `onStep(call, state)` reports 'doing', 'done' or 'failed'.
 *  Returns [{ call, ok, id?, error? }] for the calls that were tried. */
export async function applyEdits(calls, { speed = 'normal', onStep = () => {}, fileInfo = async () => null, newBoard = async () => null, writeCode = async () => { throw new Error('Code files are not available.'); } } = {}) {
  const results = [];
  if (!ui) return calls.map((c) => ({ call: c.call, ok: false, error: 'The board is not open.' }));
  if (!run) beginAiRun();
  const graph = ui.editor.graph;
  const model = graph.getModel();
  const parent = graph.getDefaultParent();
  const k = timing(speed);
  await showCursor(k);
  for (const call of calls) {
    if (stopRequested) break;
    onStep(call, 'doing');
    try {
      const get = (id) => {
        const c = model.getCell(id);
        if (!c) throw new Error('That shape is no longer on the board.');
        // Someone is typing in it: leave it alone rather than fight over it.
        if (graph.isEditing() && graph.getEditingCell() === c) throw new Error('The user is editing that shape right now, so it was left alone.');
        return c;
      };
      let id = null;
      switch (call.op) {
        case 'write_code': {
          // The file is saved in the project, then shown on the board (once: rewriting it
          // keeps the icon where it is).
          const rel = await writeCode(call.path, call.code);
          let icon = Object.values(model.cells).find((c) => fileOf(c) === rel);
          if (!icon) {
            const info = (await fileInfo(rel)) || { rel, name: rel.split('/').pop(), kind: 'code', ext: rel.split('.').pop() };
            const near = call.near ? model.getCell(call.near) : null;
            let spot;
            if (near) spot = spotNear(near, 'right', 48, 60, null);
            else { const v = visibleArea(); spot = freeSpot(Math.round(v.x + v.width - 140), Math.round(v.y + 60), 48, 60); }
            if (k) { say('moving'); await glide(() => toScreen(spot.x + 24, spot.y + 30), 500 * k); await click(); }
            const doc = frame.contentWindow.mxUtils.createXmlDocument();
            const obj = doc.createElement('UserObject');
            obj.setAttribute('label', frame.contentWindow.mxUtils.htmlEntities(info.name));
            obj.setAttribute('patoboard-file', rel);
            model.beginUpdate();
            try { icon = graph.insertVertex(parent, null, obj, spot.x, spot.y, 48, 60, iconStyle(info.kind, info.ext)); }
            finally { model.endUpdate(); }
          }
          results.push({ call: call.call, ok: true, id: icon.id });
          onStep(call, 'done');
          continue;
        }
        case 'add_shape': {
          const kind = KIND[call.kind] || KIND.rounded;
          const near = call.near ? get(call.near) : null;
          let spot;
          if (near) spot = spotNear(near, call.position, kind.w, kind.h);
          else { const v = visibleArea(); spot = freeSpot(Math.round(v.x + v.width / 2 - kind.w / 2), Math.round(v.y + v.height / 2 - kind.h / 2), kind.w, kind.h); }
          const style = shapeStyle(kind, call.color);
          if (k) {
            say('moving');
            if (near) graph.scrollCellToVisible(near);
            await glide(() => toScreen(spot.x + kind.w / 2, spot.y + kind.h / 2), 750 * k);
            await click();
          }
          say('typing');
          const cell = graph.insertVertex(parent, null, '', spot.x, spot.y, kind.w, kind.h, style);
          id = cell.id;
          await typeInto(cell, call.label, k);
          break;
        }
        case 'insert_step': {
          // A new step between `after` and what came next: the later shapes move along by one
          // step (down in a top-down flow, right in a left-to-right one) and the arrows that
          // left `after` now leave the new step.
          const after = get(call.after);
          const kind = KIND[call.kind] || KIND.rounded;
          const model = graph.getModel();
          const outs = graph.getOutgoingEdges(after).filter((e) => e.target);
          const ag = after.geometry;
          const firstNext = outs[0]?.target?.geometry;
          const across = firstNext ? Math.abs(firstNext.x - ag.x) > Math.abs(firstNext.y - ag.y) : false;
          const step = (across ? kind.w : kind.h) + GAP;
          const x = across ? ag.x + ag.width + GAP : ag.x + (ag.width - kind.w) / 2;
          const y = across ? ag.y + (ag.height - kind.h) / 2 : ag.y + ag.height + GAP;
          if (k) { say('moving'); graph.scrollCellToVisible(after); await glide(() => toScreen(x + kind.w / 2, y + kind.h / 2), 750 * k); await click(); }
          let cell;
          model.beginUpdate();
          try {
            // Make room: every shape past `after` in the flow's direction moves along.
            for (const c of model.getChildCells(parent, true, false)) {
              if (c === after || !c.geometry) continue;
              const g = c.geometry;
              const past = across ? g.x >= ag.x + ag.width - 1 : g.y >= ag.y + ag.height - 1;
              if (!past) continue;
              const ng = g.clone();
              if (across) ng.x += step; else ng.y += step;
              model.setGeometry(c, ng);
            }
            cell = graph.insertVertex(parent, null, '', x, y, kind.w, kind.h, shapeStyle(kind, call.color));
            for (const e of outs) model.setTerminal(e, cell, true);
            graph.insertEdge(parent, null, '', after, cell, arrowStyle('edgeStyle=orthogonalEdgeStyle;rounded=1;html=1;'));
          } finally { model.endUpdate(); }
          say('typing');
          id = cell.id;
          await typeInto(cell, call.label, k);
          break;
        }
        case 'connect': {
          const a = get(call.from), b = get(call.to);
          if (k) {
            say('connecting');
            await glide(() => center(a), 600 * k);
            await click();
            trailLine.style.opacity = '1';
            const s0 = center(a);
            trailLine.setAttribute('x1', s0.x); trailLine.setAttribute('y1', s0.y);
            await glide(() => center(b), 650 * k, () => {
              trailLine.setAttribute('x2', cursorPos.x); trailLine.setAttribute('y2', cursorPos.y);
            });
            trailLine.style.opacity = '0';
          }
          const edge = graph.insertEdge(parent, null, call.label || '', a, b, arrowStyle('edgeStyle=orthogonalEdgeStyle;rounded=1;html=1;', call.style, call.color));
          id = edge.id;
          break;
        }
        case 'update_label': {
          const c = get(call.id);
          if (k) { say('typing'); await glide(() => (c.edge ? cursorPos : center(c)), 600 * k); await click(); }
          if (typeof c.value === 'object' && c.value) graph.labelChanged(c, call.text);
          else await typeInto(c, call.text, k);
          id = c.id;
          break;
        }
        case 'set_kind': {
          const c = get(call.id);
          const kind = KIND[call.kind] || KIND.rounded;
          if (k) { say('reshaping'); await glide(() => center(c), 600 * k); await click(); }
          // The new kind's style, keeping the shape's colours and text style.
          const keep = (c.style || '').split(';').filter((p) => /^(fillColor|strokeColor|fontColor|fontSize|fontStyle|strokeWidth|dashed)=/.test(p));
          const model = graph.getModel();
          model.beginUpdate();
          try {
            model.setStyle(c, kind.style + keep.join(';') + (keep.length ? ';' : ''));
            const g = c.geometry.clone();
            // A circle is round; a person or a sticky gets its usual proportions.
            if (call.kind === 'circle') { const d = Math.max(g.width, g.height); g.width = g.height = d; }
            // A person, a sticky note, or anything that was one of the narrow shapes (a person, a
            // circle) takes the new kind's usual size; the others keep theirs.
            const narrow = /umlActor|aspect=fixed/.test(c.style || '') || g.width < 80;
            if (call.kind === 'person' || call.kind === 'sticky' || narrow) { g.width = kind.w; g.height = kind.h; }
            model.setGeometry(c, g);
          } finally { model.endUpdate(); }
          id = c.id;
          break;
        }
        case 'set_color': {
          const c = get(call.id);
          if (k) { say('colouring'); await glide(() => center(c), 600 * k); await click(); }
          const p = paint(call.color) || paint('gray');
          model.beginUpdate();
          try {
            graph.setCellStyles('fillColor', p.fill, [c]);
            graph.setCellStyles('strokeColor', p.stroke, [c]);
            // A strong (hex) colour brings its readable text colour.
            graph.setCellStyles('fontColor', p.font, [c]);
          } finally { model.endUpdate(); }
          id = c.id;
          break;
        }
        case 'move_shape': {
          const c = get(call.id), near = get(call.near);
          const g0 = c.geometry;
          const dest = spotNear(near, call.position, g0.width, g0.height, c);
          if (k) {
            say('dragging');
            await glide(() => center(c), 600 * k);
            await click();
            const from = { x: g0.x, y: g0.y };
            await glide(() => toScreen(dest.x + g0.width / 2, dest.y + g0.height / 2), 800 * k, (e) => {
              const g = c.geometry.clone();
              g.x = Math.round(from.x + (dest.x - from.x) * e);
              g.y = Math.round(from.y + (dest.y - from.y) * e);
              model.setGeometry(c, g);
            });
          }
          const g = c.geometry.clone();
          g.x = dest.x; g.y = dest.y;
          model.setGeometry(c, g);
          id = c.id;
          break;
        }
        case 'add_diagram': {
          const W = 160, H = 60;
          const keys = {};
          const made = [];
          const routed = new Map(); // arrow → its route on the board (from the layout)
          // New shapes hang under the shape already on the board they connect from; the rest
          // form their own diagram in free space (or next to `near`).
          const anchorOf = new Map();
          for (const a of call.arrows) if (a.from.id && a.to.key && !anchorOf.has(a.to.key)) anchorOf.set(a.to.key, a.from.id);
          const kidsOf = new Map();
          for (const a of call.arrows) if (a.from.key && a.to.key) (kidsOf.get(a.from.key) || kidsOf.set(a.from.key, []).get(a.from.key)).push(a.to.key);
          const groups = new Map(); // anchor id (or '') → node keys
          const taken = new Set();
          const collect = (key, list) => { if (taken.has(key)) return; taken.add(key); list.push(key); for (const c of kidsOf.get(key) || []) collect(c, list); };
          for (const [key, anchor] of anchorOf) { if (!groups.has(anchor)) groups.set(anchor, []); collect(key, groups.get(anchor)); }
          const rest = call.nodes.map((n) => n.key).filter((k) => !taken.has(k));
          if (rest.length) groups.set('', rest);
          for (const [anchor, members] of groups) {
            if (stopRequested && made.length) break;
            const set = new Set(members);
            const nodes = call.nodes.filter((n) => set.has(n.key));
            const arrows = call.arrows.filter((a) => set.has(a.from.key) && set.has(a.to.key));
            // A parent class goes above its children: inheritance arrows (child → parent) are laid
            // out the other way round, and their routes turned back.
            // An arrow that closes a loop (an SMS back to the patient who started it all) is laid
            // out backwards too, so the chain starts where it should.
            const nk = (e) => e.key ?? e.id;
            const out = new Map();
            const reaches = (from, to, seen = new Set()) => from === to || (!seen.has(from) && (seen.add(from), (out.get(from) || []).some((n) => reaches(n, to, seen))));
            const laid = arrows.map((a) => {
              const back = a.style === 'inherits' || reaches(nk(a.to), nk(a.from));
              const l = back ? { ...a, from: a.to, to: a.from, orig: a } : a;
              (out.get(nk(l.from)) || out.set(nk(l.from), []).get(nk(l.from))).push(nk(l.to));
              return l;
            });
            const pos = (await elkLayout(nodes, laid, call.layout, W, H)) || layoutDiagram(nodes, laid, call.layout, W, H);
            const base = anchor ? get(anchor) : (call.near ? get(call.near) : null);
            let at;
            if (base) at = spotNear(base, call.layout === 'right' ? 'right' : 'below', pos.width, pos.height, null);
            else { const v = visibleArea(); at = freeSpot(Math.round(v.x + v.width / 2 - pos.width / 2), Math.round(v.y + 40), pos.width, pos.height); }
            // The arrows' routes, on the board.
            for (const [a, pts] of pos.routes || []) {
              const onBoard = pts.map((p) => ({ x: at.x + p.x, y: at.y + p.y }));
              if (a.orig) routed.set(a.orig, onBoard.reverse()); else routed.set(a, onBoard);
            }
            for (const n of pos.order) {
              if (stopRequested && made.length) break; // a Stop keeps what is drawn so far
              const p = pos.at[n.key];
              const x = at.x + p.x, y = at.y + p.y;
              if (k) {
                say(made.length ? 'drawing' : 'moving');
                try {
                  await glide(() => toScreen(x + W / 2, y + H / 2), (made.length ? 300 : 700) * k);
                  await click();
                } catch (e) { if (e instanceof Stopped && made.length) break; throw e; }
              }
              const kind = KIND[n.kind] || KIND.rounded;
              const style = shapeStyle(kind, n.color);
              // Shapes with their own proportions (a person, a circle, a cylinder) keep them,
              // centred in their place in the layout; the others fill it.
              const own = ['person', 'circle', 'cylinder', 'star', 'multi_document', 'folder', 'callout'].includes(n.kind);
              let w = own ? Math.min(W, kind.w) : W, h = own ? Math.min(H + 30, kind.h) : H;
              // A cloud's text sits in its middle: a little bigger, so a long label stays inside.
              if (n.kind === 'cloud') { w = W + 30; h = H + 28; }
              const cell = graph.insertVertex(parent, null, '', x + (W - w) / 2, y + (H - h) / 2, w, h, style);
              keys[n.key] = cell.id;
              made.push(cell.id);
              say('typing');
              await typeInto(cell, n.label, k * 0.5);
            }
          }
          const endCell = (e) => (e.id ? model.getCell(e.id) : keys[e.key] ? model.getCell(keys[e.key]) : null);
          const edgeStyle = call.layout === 'right' ? 'edgeStyle=orthogonalEdgeStyle;rounded=1;html=1;' : 'edgeStyle=orthogonalEdgeStyle;rounded=1;html=1;exitX=0.5;exitY=1;entryX=0.5;entryY=0;';
          for (const a of call.arrows) {
            const f = endCell(a.from), t = endCell(a.to);
            if (!f || !t) continue;
            const pts = routed.get(a);
            if (!pts || pts.length < 2) { graph.insertEdge(parent, null, a.label || '', f, t, arrowStyle(edgeStyle, a.style, a.color)); continue; }
            // The route the layout found: it leaves and enters where it planned, through its bends.
            const out = sidePoint(pts[0], f.geometry), into = sidePoint(pts.at(-1), t.geometry);
            const style = `edgeStyle=orthogonalEdgeStyle;rounded=1;html=1;exitX=${out.fx};exitY=${out.fy};exitDx=0;exitDy=0;entryX=${into.fx};entryY=${into.fy};entryDx=0;entryDy=0;`;
            const edge = graph.insertEdge(parent, null, a.label || '', f, t, arrowStyle(style, a.style, a.color));
            const geo = edge.geometry.clone();
            geo.points = pts.slice(1, -1).map((p) => new (frame.contentWindow.mxPoint)(p.x, p.y));
            model.setGeometry(edge, geo);
          }
          results.push({ call: call.call, ok: true, id: made[0] ?? null, ids: made, keys });
          onStep(call, 'done');
          continue;
        }
        case 'add_flowchart': {
          const W = 170, H = 60, G = 50;
          const down = call.direction !== 'right';
          const n = call.steps.length;
          const bw = down ? W : n * W + (n - 1) * G, bh = down ? n * H + (n - 1) * G : H;
          const near = call.near ? get(call.near) : null;
          let at;
          if (near) at = spotNear(near, down ? 'below' : 'right', bw, bh);
          else { const v = visibleArea(); at = freeSpot(Math.round(v.x + v.width / 2 - bw / 2), Math.round(v.y + 40), bw, bh); }
          const made = [];
          let prev = near;
          for (let i = 0; i < n; i++) {
            if (stopRequested && made.length) break; // a Stop keeps what is drawn so far
            const x = down ? at.x : at.x + i * (W + G), y = down ? at.y + i * (H + G) : at.y;
            if (k) {
              say(i ? 'drawing' : 'moving');
              try {
                await glide(() => toScreen(x + W / 2, y + H / 2), (i ? 380 : 700) * k);
                await click();
              } catch (e) { if (e instanceof Stopped && made.length) break; throw e; }
            }
            const cell = graph.insertVertex(parent, null, '', x, y, W, H, KIND.rounded.style);
            made.push(cell.id);
            say('typing');
            await typeInto(cell, call.steps[i], k * 0.6);
            if (prev) graph.insertEdge(parent, null, '', prev, cell, 'edgeStyle=orthogonalEdgeStyle;rounded=1;html=1;');
            prev = cell;
          }
          // Links the chart to the file it came from: its icon, joined by a dashed line.
          if (call.source && made.length) {
            const model2 = graph.getModel();
            let icon = Object.values(model2.cells).find((c) => fileOf(c) === call.source);
            if (!icon) {
              const info = await fileInfo(call.source);
              if (info) {
                const first = model2.getCell(made[0]).geometry;
                const spot = freeSpot(down ? first.x - 120 : first.x, down ? first.y : first.y - 120, 48, 60);
                const doc = frame.contentWindow.mxUtils.createXmlDocument();
                const obj = doc.createElement('UserObject');
                obj.setAttribute('label', frame.contentWindow.mxUtils.htmlEntities(info.name));
                obj.setAttribute('patoboard-file', info.rel);
                icon = graph.insertVertex(parent, null, obj, spot.x, spot.y, 48, 60, iconStyle(info.kind, info.ext));
              }
            }
            if (icon) graph.insertEdge(parent, null, '', icon, model2.getCell(made[0]), 'dashed=1;endArrow=none;html=1;strokeColor=#B0ABA3;');
          }
          results.push({ call: call.call, ok: true, id: made[0], ids: made });
          onStep(call, 'done');
          continue;
        }
        case 'expand_into_board': {
          const c = get(call.id);
          if (k) { say('opening a board'); await glide(() => center(c), 600 * k); await click(); }
          // The app makes the board, links the shape to it and switches to it.
          const boardId = await newBoard(call.title, c.id);
          if (!boardId) throw new Error('The board could not be made.');
          // Edits that follow go on the new board, as one undo step there.
          if (run) run.undoStart = ui.editor.undoManager.indexOfNextAdd;
          if (k) await showCursor(k);
          results.push({ call: call.call, ok: true, id: boardId });
          onStep(call, 'done');
          continue;
        }
        case 'style_shapes': {
          const all = model.getDescendants(parent).filter((c) => (c.vertex || c.edge) && c !== parent);
          const cells = call.scope === 'all' ? all : call.scope === 'shapes' ? all.filter((c) => c.vertex)
            : call.scope === 'arrows' ? all.filter((c) => c.edge) : call.ids.map(get);
          if (k && cells[0]?.vertex) { say('colouring'); await glide(() => center(cells[0]), 600 * k); await click(); }
          restyle(cells, call.style || {});
          id = cells[0]?.id ?? null;
          break;
        }
        case 'delete': {
          const c = get(call.id);
          if (k && !c.edge) { say('deleting'); await glide(() => center(c), 600 * k); await click(); }
          graph.removeCells([c], true);
          id = c.id;
          break;
        }
        default:
          throw new Error('Unknown edit');
      }
      results.push({ call: call.call, ok: true, id });
      onStep(call, 'done');
    } catch (err) {
      if (err instanceof Stopped) break;
      results.push({ call: call.call, ok: false, error: err.message || String(err) });
      onStep(call, 'failed');
    }
  }
  if (k) say('thinking');
  return results;
}

// ---------------------------------------------------------------------------
// Links between boards: a shape can open another board of the project. The link is the
// board's id in the shape (`patoboard-board`), so renaming the board keeps it working.
// ---------------------------------------------------------------------------

const loadWaiters = [];
/** Resolves when the editor has loaded the next board. */
export function whenLoaded() { return new Promise((r) => loadWaiters.push(r)); }

let boardTitles = new Map();
/** The project's boards, for link badges: [{ id, title }]. */
export function setBoards(list) { boardTitles = new Map(list.map((b) => [b.id, b.title])); refreshLinks(); }

const boardOf = (cell) => {
  const v = cell && cell.value;
  return v && typeof v === 'object' && v.getAttribute ? v.getAttribute('patoboard-board') || null : null;
};

const LINK_ICON = (on) => 'data:image/svg+xml,' + encodeURIComponent(
  `<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 20 20"><circle cx="10" cy="10" r="9" fill="${on ? '#4F4C46' : '#B0ABA3'}" stroke="#fff" stroke-width="1.5"/><path d="M8 6h6v6M14 6l-7 7" fill="none" stroke="#fff" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>`);

/** Puts a small badge on linked shapes; clicking it opens the board. */
function refreshLinks() {
  if (!ui) return;
  const win = frame.contentWindow;
  const graph = ui.editor.graph;
  const model = graph.getModel();
  for (const id in model.cells) {
    const cell = model.cells[id];
    const target = boardOf(cell);
    const old = (graph.getCellOverlays(cell) || []).find((o) => o.patoboardLink);
    if (old && old.patoboardLink !== target + '|' + boardTitles.has(target)) { graph.removeCellOverlay(cell, old); }
    if (!target || (old && old.patoboardLink === target + '|' + boardTitles.has(target))) continue;
    const exists = boardTitles.has(target);
    const o = new win.mxCellOverlay(new win.mxImage(LINK_ICON(exists), 20, 20),
      exists ? t('Open the board “{name}”', { name: boardTitles.get(target) }) : t('The linked board was deleted'),
      win.mxConstants.ALIGN_RIGHT, win.mxConstants.ALIGN_TOP);
    o.cursor = 'pointer';
    o.patoboardLink = target + '|' + exists;
    o.addListener(win.mxEvent.CLICK, () => (exists ? hooks.openBoard(target) : hooks.status(t('The linked board was deleted'))));
    graph.addCellOverlay(cell, o);
  }
}

let lastMenuPoint = null; // where the board was right-clicked, in board coordinates
const graph0 = () => ui.editor.graph;

/** What the right-click menu needs to know about the selection. */
function menuInfo() {
  const graph = ui.editor.graph, cells = graph.getSelectionCells();
  return {
    count: cells.length,
    shapes: cells.filter((c) => graph.getModel().isVertex(c)).length,
    lines: cells.filter((c) => graph.getModel().isEdge(c)).length,
    grouped: cells.some((c) => graph.getModel().getChildCount(c) > 0 && !graph.isSwimlane?.(c)),
    locked: cells.length > 0 && cells.every((c) => graph.isCellLocked(c)),
    canPaste: true,
  };
}

/** Runs one of the editor's commands ("cut", "copy", "duplicate", "toFront"…). */
export function command(name) {
  const a = ui?.actions.get(name);
  if (a && a.isEnabled()) a.funct();
}

/** Pastes where the board was right-clicked. */
export function pasteHere() {
  if (!ui) return;
  ui.pasteFromClipboard(lastMenuPoint);
}

/** Starts typing in the selected shape or line. */
export function editText() {
  const graph = ui?.editor.graph;
  const cell = graph?.getSelectionCell();
  if (cell) { graph.container.focus(); graph.startEditingAtCell(cell); }
}

/** The one selected shape, or null: { id, label, board } (board: the board it links to). */
export function selectedShape() {
  const graph = ui?.editor?.graph;
  if (!graph) return null;
  const cells = graph.getSelectionCells().filter((c) => graph.getModel().isVertex(c));
  if (cells.length !== 1) return null;
  const c = cells[0];
  const label = (graph.convertValueToString(c) || '').replace(/<[^>]*>/g, ' ').replace(/\s+/g, ' ').trim();
  return { id: c.id, label, board: boardOf(c) };
}

/** Links a shape to a board (or removes the link when `boardId` is null). */
export function linkShape(cellId, boardId) {
  if (!ui) return false;
  const win = frame.contentWindow;
  const graph = ui.editor.graph;
  const model = graph.getModel();
  const cell = model.getCell(cellId);
  if (!cell) return false;
  let obj;
  if (cell.value && typeof cell.value === 'object') obj = cell.value.cloneNode(true);
  else {
    obj = win.mxUtils.createXmlDocument().createElement('UserObject');
    obj.setAttribute('label', cell.value || '');
  }
  if (boardId) obj.setAttribute('patoboard-board', boardId);
  else obj.removeAttribute('patoboard-board');
  model.setValue(cell, obj);
  refreshLinks();
  return true;
}

// ---------------------------------------------------------------------------
// Web link cards
// ---------------------------------------------------------------------------

/** A card for a saved web page: title and site; a click opens the saved copy. */
export function insertLinkCard(clip) {
  if (!ui) return null;
  const win = frame.contentWindow;
  const graph = ui.editor.graph;
  const esc = win.mxUtils.htmlEntities;
  const W = 260, H = 88;
  const v = visibleArea();
  const spot = freeSpot(Math.round(v.x + v.width / 2 - W / 2), Math.round(v.y + v.height / 2 - H / 2), W, H);
  const obj = win.mxUtils.createXmlDocument().createElement('UserObject');
  const desc = clip.description ? `<br><span style="color:#6B6A66;font-size:11px">${esc(clip.description.slice(0, 110))}${clip.description.length > 110 ? '…' : ''}</span>` : '';
  obj.setAttribute('label', `<b>${esc(clip.title)}</b><br><span style="color:#4F4C46;font-size:11px">↗ ${esc(clip.site)}</span>${desc}`);
  obj.setAttribute('patoboard-url', clip.url);
  obj.setAttribute('tooltip', clip.url);
  obj.setAttribute('patoboard-file', clip.rel);
  const cell = graph.insertVertex(graph.getDefaultParent(), null, obj, spot.x, spot.y, W, H,
    'rounded=1;arcSize=8;whiteSpace=wrap;html=1;align=left;verticalAlign=top;spacing=10;spacingTop=6;fillColor=#FFFFFF;strokeColor=#D9D5CE;overflow=hidden;');
  graph.setSelectionCell(cell);
  return cell;
}

// ---------------------------------------------------------------------------
// Export (the editor renders the image itself)
// ---------------------------------------------------------------------------

const exportWaiters = [];

/** The board as a data URI: 'png' (at 2×, for sharp text) or 'svg'. */
export function exportImage(format) {
  if (!ui) return Promise.resolve(null);
  return new Promise((resolve) => {
    const timer = setTimeout(() => resolve(null), 20000);
    exportWaiters.push((data) => { clearTimeout(timer); resolve(data); });
    post({ action: 'export', format, scale: format === 'png' ? 2 : 1, border: 24,
      background: dark ? '#19191B' : '#FFFFFF', shadow: false, spinKey: 'export' });
  });
}

/** The board's XML, as it is on screen. */
export function boardXml() { return ui ? screenXml() : null; }

/** Saves what is on screen now (before leaving the project). */
export async function saveNow({ force = false } = {}) {
  captureScreen();
  if (force) held = false;
  await flush();
}

/** True while you are typing in a shape or a change is not saved yet. */
export function busy() {
  return !!(ui && (ui.editor.graph.isEditing() || pending));
}


/** The selected part of the board as a PNG data URL (for a model that can see), or null. */
export function selectionImage() {
  const graph = ui?.editor?.graph;
  if (!graph || graph.isSelectionEmpty()) return Promise.resolve(null);
  return new Promise((resolve) => {
    const timer = setTimeout(() => resolve(null), 10000);
    try {
      // The editor draws the selection (not the whole board) when ignoreSelection is false.
      ui.editor.exportToCanvas((canvas) => { clearTimeout(timer); resolve(canvas.toDataURL('image/png')); },
        1600, null, dark ? '#19191B' : '#FFFFFF', () => { clearTimeout(timer); resolve(null); }, null, false, 1);
    } catch { clearTimeout(timer); resolve(null); }
  });
}

// ---------------------------------------------------------------------------
// Presentation: the order of the steps, and zooming to one shape
// ---------------------------------------------------------------------------

/** The shapes to present, in order: the selected shapes if any (top to bottom, left to
 *  right), else the board's flow (following arrows from where they start), then the rest. */
export function presentationSteps() {
  const graph = ui?.editor?.graph;
  if (!graph) return [];
  const model = graph.getModel();
  const label = (c) => (graph.convertValueToString(c) || '').replace(/<[^>]*>/g, ' ').replace(/&nbsp;/g, ' ').replace(/\s+/g, ' ').trim();
  const isStep = (c) => model.isVertex(c) && c.geometry && !c.geometry.relative && (label(c) || fileOf(c));
  const pos = (a, b) => graph.getBoundingBoxFromGeometry([a]).y - graph.getBoundingBoxFromGeometry([b]).y
    || graph.getBoundingBoxFromGeometry([a]).x - graph.getBoundingBoxFromGeometry([b]).x;
  const step = (c) => ({ id: c.id, label: label(c) || fileOf(c) });
  const selected = graph.getSelectionCells().filter(isStep);
  if (selected.length > 1) return selected.sort(pos).map(step);
  const all = Object.values(model.cells).filter(isStep);
  const into = new Map(all.map((c) => [c.id, 0]));
  const out = new Map(all.map((c) => [c.id, []]));
  for (const e of Object.values(model.cells)) {
    if (!model.isEdge(e) || !e.source || !e.target || !into.has(e.target.id) || !out.has(e.source.id)) continue;
    into.set(e.target.id, into.get(e.target.id) + 1);
    out.get(e.source.id).push(e.target);
  }
  const seen = new Set();
  const order = [];
  const roots = all.filter((c) => into.get(c.id) === 0 && out.get(c.id).length).sort(pos);
  for (const r of roots) {
    const queue = [r];
    while (queue.length) {
      const c = queue.shift();
      if (seen.has(c.id)) continue;
      seen.add(c.id);
      order.push(c);
      queue.push(...out.get(c.id).slice().sort(pos));
    }
  }
  order.push(...all.filter((c) => !seen.has(c.id)).sort(pos));
  return order.map(step);
}

/** Zooms so the shape fills a good part of the window, centred; returns its screen box. */
export function focusCell(id) {
  const graph = ui?.editor?.graph;
  const cell = graph?.getModel().getCell(id);
  if (!cell) return null;
  const b = graph.getBoundingBoxFromGeometry([cell]);
  const c = graph.container;
  const s = Math.max(0.3, Math.min(2.5, (c.clientWidth * 0.5) / b.width, (c.clientHeight * 0.45) / b.height));
  graph.zoomTo(s);
  const t = graph.view.translate;
  c.scrollLeft = (b.x + b.width / 2 + t.x) * s - c.clientWidth / 2;
  c.scrollTop = (b.y + b.height / 2 + t.y) * s - c.clientHeight * 0.42;
  reportZoomSoon();
  return cellBox(id);
}

/** A shape's box on screen (page pixels), or null. */
export function cellBox(id) {
  const graph = ui?.editor?.graph;
  const cell = graph?.getModel().getCell(id);
  if (!cell) return null;
  const b = graph.getBoundingBoxFromGeometry([cell]);
  const a = toScreen(b.x, b.y), z = toScreen(b.x + b.width, b.y + b.height);
  return { x: a.x, y: a.y, width: z.x - a.x, height: z.y - a.y };
}
