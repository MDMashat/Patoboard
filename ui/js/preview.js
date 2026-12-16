// The file preview that opens when a file icon on the board is clicked.
// Notes (.md, .txt) can be edited here; other files are read-only with an "Open" button.
import { invoke, fileUrl } from './api.js';
import { renderMarkdown } from './md.js';
import { highlightLines, languageOf } from './highlight.js';
import { t } from './i18n.js';

const $ = (id) => document.getElementById(id);
const panel = $('preview');
const body = $('preview-body');
const editBtn = $('preview-edit');
const saveBtn = $('preview-save');

let shown = null;      // FileInfo of the file shown
let editor = null;     // the textarea while editing a note
let savedText = '';
let hooks = { status() {}, noteSaved() {} };

export function init(h) { hooks = { ...hooks, ...h }; }
export function showing() { return shown ? shown.rel : null; }

const EDITABLE = new Set(['md', 'markdown', 'txt']);

function sizeText(bytes) {
  if (bytes < 1024) return bytes + ' B';
  if (bytes < 1024 * 1024) return (bytes / 1024).toFixed(0) + ' KB';
  return (bytes / 1024 / 1024).toFixed(1) + ' MB';
}

function message(html) {
  const div = document.createElement('div');
  div.className = 'preview-msg';
  div.innerHTML = html;
  body.replaceChildren(div);
}

const esc = (s) => s.replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));

/** Opens the preview for a project file. `edit` starts a note in edit mode. */
export async function open(rel, { edit = false } = {}) {
  await saveIfEdited();
  let info;
  try {
    [info] = await invoke('file_info', { rels: [rel] });
  } catch (err) {
    hooks.status(String(err));
    return;
  }
  shown = info;
  editor = null;
  panel.hidden = false;
  $('preview-name').textContent = info.name;
  $('preview-name').title = info.rel;
  $('preview-meta').textContent = info.exists ? sizeText(info.size) : '';
  $('preview-open').hidden = !info.exists;
  $('preview-web').hidden = true;
  $('preview-reveal').hidden = !info.exists;
  editBtn.hidden = true;
  saveBtn.hidden = true;

  if (!info.exists) {
    message(`<strong>${esc(t('File not found.'))}</strong><br>${esc(t('It was at {path} in this project.', { path: info.rel }))} `
      + esc(t('It may have been moved, renamed or deleted. Put it back there and the icon works again.')));
    return;
  }
  await renderFile(info, edit);
}

async function renderFile(info, edit) {
  switch (info.kind) {
    case 'pdf': {
      const frame = document.createElement('iframe');
      frame.className = 'fill';
      frame.title = info.name;
      frame.src = fileUrl(info.abs);
      body.replaceChildren(frame);
      break;
    }
    case 'image': {
      const img = document.createElement('img');
      img.alt = info.name;
      img.src = fileUrl(info.abs);
      body.replaceChildren(img);
      break;
    }
    case 'audio':
    case 'video': {
      const media = document.createElement(info.kind);
      media.controls = true;
      media.src = fileUrl(info.abs);
      body.replaceChildren(media);
      break;
    }
    case 'markdown':
    case 'text':
    case 'code': {
      let text;
      try {
        text = await invoke('read_text', { rel: info.rel });
      } catch (err) {
        message(`<strong>${esc(String(err))}</strong><br>${esc(t('Use “Open” to see it in its own app.'))}`);
        return;
      }
      savedText = text;
      editBtn.hidden = !EDITABLE.has(info.ext);
      if (edit && EDITABLE.has(info.ext)) startEditing(text);
      else showText(info, text);
      break;
    }
    default:
      message(`${esc(t('There’s no preview for .{ext} files yet.', { ext: info.ext || '?' }))}<br>`
        + esc(t('Use “Open” to see it in its own app.')));
  }
}

let webUrl = null;
function showText(info, text) {
  // A saved web page (web/…md) can open the live page.
  const src = info.kind === 'markdown' ? /^Source: (https?:\/\/\S+)$/m.exec(text.slice(0, 2000)) : null;
  webUrl = src ? src[1] : null;
  $('preview-web').hidden = !webUrl;
  if (info.kind === 'markdown') {
    const div = document.createElement('div');
    div.className = 'md';
    div.innerHTML = renderMarkdown(text); // escaped inside renderMarkdown
    body.replaceChildren(div);
  } else {
    const pre = document.createElement('pre');
    pre.className = 'code';
    // Each line is its own span (for the line numbers); highlightLines escapes everything.
    for (const line of highlightLines(text, languageOf(info.ext))) {
      const span = document.createElement('span');
      span.innerHTML = line || ' ';
      pre.append(span);
    }
    body.replaceChildren(pre);
  }
  editBtn.textContent = t('Edit');
  saveBtn.hidden = true;
}

function startEditing(text) {
  editor = document.createElement('textarea');
  editor.className = 'note-editor';
  editor.value = text;
  editor.spellcheck = true;
  editor.setAttribute('aria-label', t('Note text'));
  editor.addEventListener('input', () => { saveBtn.disabled = editor.value === savedText; });
  editor.addEventListener('keydown', (e) => {
    if ((e.metaKey || e.ctrlKey) && e.key === 's') { e.preventDefault(); save(); }
  });
  body.replaceChildren(editor);
  editBtn.textContent = t('Done');
  saveBtn.hidden = false;
  saveBtn.disabled = true;
  editor.focus();
  editor.setSelectionRange(editor.value.length, editor.value.length);
}

async function save() {
  if (!editor || !shown) return true;
  if (editor.value === savedText) return true;
  try {
    await invoke('write_text', { rel: shown.rel, text: editor.value });
    savedText = editor.value;
    saveBtn.disabled = true;
    hooks.status(t('Note saved'));
    hooks.noteSaved(shown);
    return true;
  } catch (err) {
    hooks.status('Note not saved: ' + err);
    return false;
  }
}

/** Notes are saved when you leave them, so nothing typed is lost. */
async function saveIfEdited() {
  if (editor) await save();
}

editBtn.addEventListener('click', async () => {
  if (!shown) return;
  if (editor) {
    if (await save()) { editor = null; showText(shown, savedText); }
  } else {
    startEditing(savedText);
  }
});
saveBtn.addEventListener('click', save);
$('preview-web').addEventListener('click', () => webUrl && invoke('open_url', { url: webUrl }).catch((e) => hooks.status(String(e))));
$('preview-open').addEventListener('click', () => shown && invoke('open_file', { rel: shown.rel }).catch((e) => hooks.status(String(e))));
$('preview-reveal').addEventListener('click', () => shown && invoke('reveal_file', { rel: shown.rel }).catch((e) => hooks.status(String(e))));
$('preview-close').addEventListener('click', () => close());

export async function close() {
  await saveIfEdited();
  shown = null;
  editor = null;
  panel.hidden = true;
  body.replaceChildren();
}

/** Called when files changed on disk: refreshes the preview if it shows one of them. */
export async function refreshIf(paths) {
  if (!shown || editor || !paths.includes(shown.rel)) return;
  await open(shown.rel);
}
