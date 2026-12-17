// The only place the UI talks to Rust and to native dialogs.
const T = window.__TAURI__;

export const invoke = (cmd, args) => T.core.invoke(cmd, args);

/** URL the webview can load a project file from (PDFs, images, audio, video). */
export const fileUrl = (absPath) => T.core.convertFileSrc(absPath);

/** Listens to an event sent by Rust (e.g. "files-changed"). */
export function listen(event, cb) {
  return T.event.listen(event, (e) => cb(e.payload));
}

/** Shows the macOS folder picker; resolves to a path or null. */
export async function pickFolder(title) {
  const path = await T.dialog.open({ directory: true, multiple: false, title });
  return Array.isArray(path) ? path[0] ?? null : path;
}

/** Shows the macOS file picker; resolves to a list of paths (maybe empty). */
export async function pickFiles(title) {
  const paths = await T.dialog.open({ directory: false, multiple: true, title });
  if (!paths) return [];
  return Array.isArray(paths) ? paths : [paths];
}

/** Native yes/no question. */
export function ask(message, title, okLabel) {
  return T.dialog.ask(message, { title, kind: 'warning', okLabel, cancelLabel: 'Cancel' });
}

/**
 * Calls `cb(paths, point)` when files or folders are dropped on the window.
 * `point` is in CSS pixels of the window.
 */
export function onDrop(cb) {
  const wv = T.webview && T.webview.getCurrentWebview && T.webview.getCurrentWebview();
  if (!wv || !wv.onDragDropEvent) return;
  wv.onDragDropEvent((e) => {
    const p = e.payload;
    if (p.type !== 'drop' || !p.paths || !p.paths.length) return;
    const ratio = window.devicePixelRatio || 1;
    const point = p.position ? { x: p.position.x / ratio, y: p.position.y / ratio } : null;
    cb(p.paths, point);
  });
}

/** Picks one .gguf model file; resolves to a path or null. */
export async function pickModelFile() {
  const path = await T.dialog.open({
    directory: false, multiple: false, title: 'Choose a model file',
    filters: [{ name: 'GGUF model', extensions: ['gguf'] }],
  });
  return Array.isArray(path) ? path[0] ?? null : path;
}

/** Picks one program file (Python); resolves to a path or null. */
export async function pickProgram(title) {
  const path = await T.dialog.open({ directory: false, multiple: false, title });
  return Array.isArray(path) ? path[0] ?? null : path;
}

/** The Save dialog; resolves to a path or null. */
export async function saveDialog(title, defaultPath, filters) {
  return (await T.dialog.save({ title, defaultPath, filters })) ?? null;
}
