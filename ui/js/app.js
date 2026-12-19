// Patoboard shell: projects (and the open project's boards) on the left, boards in the middle, chat on the right.
import { invoke, pickFolder, pickFiles, ask, onDrop, listen, saveDialog } from './api.js';
import * as board from './board.js';
import * as preview from './preview.js';
import * as history from './history.js';
import * as chat from './chat.js';
import * as settings from './settings.js';
import * as mention from './mention.js';
import * as palette from './palette.js';
import * as dropdowns from './select.js';
import { micButton } from './voice.js';
import * as present from './present.js';
import * as format from './format.js';
import * as assets from './assets.js';
import { $, el, icon, ICON, prettyModel } from './dom.js';
import { t, language, setLanguage, translatePage } from './i18n.js';

const app = $('app');
// macOS draws its traffic-light buttons over the window's top-left corner; Linux and Windows
// draw a normal title bar, so the room kept for those buttons isn't needed there.
document.documentElement.dataset.platform = /Mac/i.test(navigator.platform || navigator.userAgent) ? 'mac' : 'other';

const state = {
  settings: { theme: 'system', show_projects: true, show_chat: true },
  projects: [],        // [{ id, name, path, status }]
  open: null,          // { project, boards, sessions } of the open project
  boardId: null,
  session: null,       // the project's one conversation, shown in the chat
  tab: 'chat',         // the AI panel's tab: 'chat' | 'format' | 'history' | 'assets'
  editing: null,       // what is being renamed inline: 'project:<id>' | 'board'
  files: [],           // the project's files, for @-mentions: [{ rel, name, kind, size }]
  back: [],            // boards a link was followed from (for "← Back")
};

async function refreshFiles() {
  state.files = state.open ? await invoke('list_files').catch(() => []) : [];
}

let messageAt = 0;
/** Shows a message in the status area. "Saved"/"Editing…" (from the board) don't replace a
 *  message shown in the last 4 seconds. Long messages show in full on hover. */
function setStatus(text, { state: isState = false } = {}) {
  if (isState && Date.now() - messageAt < 4000) return;
  if (!isState) messageAt = text ? Date.now() : 0;
  const s = $('status');
  s.textContent = text;
  s.title = text;
  s.classList.toggle('busy', /…$/.test(text));
  fitStatus();
}

/** The status text takes only the room left before the centred tools bar (cut with "…", the
 *  full text on hover); with almost no room it is hidden rather than run under the tools. */
function fitStatus() {
  const s = $('status'), island = $('undo-island'), tools = $('tools');
  if (!s || !island || !tools) return;
  s.style.maxWidth = '';
  const rtl = document.documentElement.dir === 'rtl';
  const isl = island.getBoundingClientRect(), tr = tools.getBoundingClientRect();
  const room = rtl ? isl.right - tr.right : tr.left - isl.left;
  const others = isl.width - s.getBoundingClientRect().width;
  const w = Math.floor(room - others - 14);
  s.style.maxWidth = `${Math.max(0, w)}px`;
  s.style.display = w < 48 ? 'none' : '';
}
window.addEventListener('resize', () => fitStatus());

/** A small text box floating above `anchor`; resolves to the text, or null when cancelled. */
function askText(anchor, placeholder) {
  return new Promise((resolve) => {
    const input = el('input', { class: 'text-input', placeholder, 'aria-label': placeholder });
    const box = el('div', { class: 'glass ask-box' }, input);
    document.body.append(box);
    const r = anchor.getBoundingClientRect();
    box.style.left = Math.max(8, Math.min(innerWidth - 268, r.left + r.width / 2 - 130)) + 'px';
    box.style.top = Math.max(8, r.top - 56) + 'px';
    let done = false;
    const finish = (v) => { if (done) return; done = true; box.remove(); resolve(v && v.trim() ? v.trim() : null); };
    input.addEventListener('keydown', (e) => {
      e.stopPropagation();
      if (e.key === 'Enter') finish(input.value);
      if (e.key === 'Escape') finish(null);
    });
    input.addEventListener('blur', () => finish(input.value));
    input.focus();
  });
}

async function run(task) {
  try { return await task(); } catch (err) { setStatus(String(err)); console.error(err); return undefined; }
}

// ---------------------------------------------------------------------------
// Popup menu
// ---------------------------------------------------------------------------

const menu = $('menu');
/** items: { label, run, danger?, hint?, checked?, disabled? } or { sep: true } or { head: t('Title') } */
function openMenu(anchor, items, { align = 'end' } = {}) {
  menu.replaceChildren(...items.map((it) => {
    if (it.sep) return el('div', { class: 'menu-sep', role: 'separator' });
    if (it.head) return el('div', { class: 'menu-head' }, it.head);
    return el('button', { role: it.checked != null ? 'menuitemradio' : 'menuitem', 'aria-checked': it.checked != null ? String(it.checked) : null,
      class: it.danger ? 'danger' : '', disabled: !!it.disabled, onclick: () => { closeMenu(); it.run(); } },
      it.checked != null ? el('span', { class: 'menu-check' }, it.checked ? icon(ICON.check) : null) : null,
      el('span', { class: 'menu-label' }, it.label),
      it.hint ? el('span', { class: 'menu-hint' }, it.hint) : null);
  }));
  const r = anchor.getBoundingClientRect();
  menu.hidden = false;
  const rtl = document.documentElement.dir === 'rtl';
  const h = menu.offsetHeight, w = menu.offsetWidth;
  // Opens upwards from controls near the bottom of the window.
  menu.style.top = (r.bottom + h + 8 > innerHeight ? Math.max(8, r.top - h - 6) : r.bottom + 4) + 'px';
  const left = align === 'center' ? r.left + r.width / 2 - w / 2
    : (align === 'start') !== rtl ? r.left : r.right - w;
  menu.style.left = Math.min(innerWidth - w - 8, Math.max(8, left)) + 'px';
  menu.querySelector('button:not(:disabled)')?.focus();
}
function closeMenu() { menu.hidden = true; }
document.addEventListener('mousedown', (e) => { if (!menu.hidden && !menu.contains(e.target)) closeMenu(); });
document.addEventListener('keydown', (e) => { if (e.key === 'Escape') closeMenu(); });

/** Replaces a label with a text box; Enter saves, Escape cancels. */
function inlineEdit(target, value, save, cls = 'row-input') {
  const input = el('input', { class: cls, value });
  let done = false;
  const finish = async (ok) => {
    if (done) return;
    done = true;
    state.editing = null;
    if (ok && input.value.trim() && input.value.trim() !== value) await run(() => save(input.value.trim()));
    render();
  };
  input.addEventListener('keydown', (e) => {
    e.stopPropagation();
    if (e.key === 'Enter') finish(true);
    if (e.key === 'Escape') finish(false);
  });
  input.addEventListener('blur', () => finish(true));
  input.addEventListener('click', (e) => e.stopPropagation());
  target.replaceWith(input);
  input.focus();
  input.select();
}

// ---------------------------------------------------------------------------
// Projects
// ---------------------------------------------------------------------------

async function refreshProjects() {
  state.projects = await invoke('list_projects');
}

/** Saves the open project's board, note and history before another project is opened:
 *  Rust only saves into the project that is current. */
async function leaveProject() {
  if (!state.open) return;
  await preview.close();      // a note being edited is saved
  await board.saveNow({ force: true }); // the last change on the board is saved
  await commitNow();          // and kept in this project's history
}

async function addFolder(path) {
  if (!path) return;
  await leaveProject();
  const opened = await run(() => invoke('add_project', { path }));
  if (opened) await showProject(opened);
}

async function chooseFolder() {
  await addFolder(await pickFolder(t('Choose a folder for your project')));
}

async function openProject(id) {
  if (aiBusyHere()) return;
  await leaveProject();
  const opened = await run(() => invoke('open_project', { id }));
  if (opened) await showProject(opened);
  else { await refreshProjects(); render(); }
}

async function showProject(opened) {
  await commitNow();
  await preview.close();
  $('banner').hidden = true;
  await refreshProjects();
  state.open = opened;
  // The board you had open last in this project (else the first one).
  const last = lastBoards()[opened.project.id];
  state.boardId = (opened.boards.some((b) => b.id === last) ? last : opened.boards[0]?.id) ?? null;
  state.session = null;
  chat.sessionChanged();
  // Each board has its own conversation.
  if (state.boardId) state.session = await run(() => invoke('board_conversation', { board: state.boardId }));
  await refreshFiles();
  state.back = [];
  render();
  if (state.boardId) await run(() => board.show(opened.project.id, state.boardId));
}

async function closeProject() {
  await commitNow();
  await preview.close();
  $('banner').hidden = true;
  await board.clear();
  state.open = null;
  state.boardId = null;
  state.session = null;
}

function projectMenu(p, anchor, align) {
  const items = [{ label: t('Rename'), run: () => { state.editing = 'project:' + p.id; render(); } }];
  if (state.open?.project.id === p.id) {
    items.push({ label: t('Project details…'), run: () => settings.open('project') });
    items.push({ label: t('Instructions for the AI…'), run: () => settings.open('project', 'instructions') });
  }
  if (p.status === 'missing') items.push({ label: t('Locate folder…'), run: () => locateProject(p) });
  items.push({ label: t('Remove or delete…'), danger: true, run: () => removeProject(p) });
  openMenu(anchor, items, align ? { align } : undefined);
}

async function locateProject(p) {
  const path = await pickFolder('Where is “' + p.name + '” now?');
  if (!path) return;
  await leaveProject();
  const opened = await run(() => invoke('locate_project', { id: p.id, path }));
  if (opened) setStatus('');
  if (opened) await showProject(opened);
}

/** A choice in a small dialog: resolves to the chosen option's value, or null. */
function choose({ title, text, options, okLabel }) {
  return new Promise((resolve) => {
    let value = options[0].value;
    const list = el('div', { class: 'options', role: 'radiogroup' });
    const ok = el('button', { type: 'button', class: 'primary small' }, okLabel(value));
    const paint = () => {
      list.replaceChildren(...options.map((o) => el('button', { type: 'button', class: 'option' + (o.danger ? ' danger' : ''), role: 'radio',
        'aria-checked': String(o.value === value), onclick: () => { value = o.value; paint(); } },
      el('span', { class: 'radio' }), el('span', { class: 'grow' }, el('strong', {}, o.label), el('span', { class: 'muted small' }, o.detail)))));
      ok.textContent = okLabel(value);
      ok.classList.toggle('danger', !!options.find((o) => o.value === value)?.danger);
    };
    const close = (v) => { back.remove(); document.removeEventListener('keydown', onKey, true); resolve(v); };
    const onKey = (e) => { if (e.key === 'Escape') { e.stopPropagation(); close(null); } };
    ok.addEventListener('click', () => close(value));
    const back = el('div', { class: 'modal-back', onmousedown: (e) => { if (e.target === back) close(null); } },
      el('section', { class: 'modal choose-modal', role: 'dialog', 'aria-modal': 'true' },
        el('header', { class: 'modal-head' }, el('h2', {}, title)),
        el('div', { class: 'choose-body' }, el('p', { class: 'muted' }, text), list,
          el('div', { class: 'set-row end' },
            el('button', { type: 'button', class: 'ghost-btn', onclick: () => close(null) }, t('Cancel')), ok))));
    paint();
    document.body.append(back);
    document.addEventListener('keydown', onKey, true);
    ok.focus();
  });
}

/** Remove a project from the list, or delete Patoboard's data or the whole folder (to the Trash). */
async function removeProject(p) {
  const what = await choose({
    title: t('Remove or delete “{name}”', { name: p.name }),
    text: p.path,
    options: [
      { value: 'list', label: t('Remove from Patoboard'), detail: t('The folder and everything in it stay on your computer. You can add it again later.') },
      { value: 'data', label: t('Delete Patoboard’s data'), detail: t('Moves the boards, the conversation, the memory and the history (.pboard) to the Trash. Your own files stay.'), danger: true },
      { value: 'folder', label: t('Delete the whole folder'), detail: t('Moves the folder and every file in it to the Trash. You can put it back from the Trash.'), danger: true },
    ],
    okLabel: (v) => (v === 'list' ? t('Remove') : t('Move to Trash')),
  });
  if (!what) return;
  const wasOpen = state.open?.project.id === p.id;
  if (wasOpen) { await leaveProject(); await closeProject(); }
  const done = await run(() => invoke('delete_project', { id: p.id, what }).then(() => true));
  await refreshProjects();
  render();
  if (done) setStatus(what === 'list' ? t('Removed “{name}” from Patoboard', { name: p.name }) : t('Moved to the Trash: {name}', { name: p.name }));
}

async function renameProject(id, name) {
  await invoke('rename_project', { id, name });
  await refreshProjects();
  if (state.open?.project.id === id) state.open.project.name = name;
}

// ---------------------------------------------------------------------------
// Sessions
// ---------------------------------------------------------------------------

async function refreshSessions() {
  if (state.open) state.open.sessions = await invoke('list_sessions');
}

/** Whether a new topic can start: the conversation has messages since the last one. */
function canStartTopic() {
  const last = state.session?.messages.at(-1);
  return !!last && last.role !== 'topic' && !chat.busy();
}

/** Starts a new topic in the project's conversation: the AI starts fresh after it. */
async function newTopic() {
  if (!state.open || !canStartTopic()) { $('chat-input').focus(); return; }
  const s = await run(() => invoke('new_topic', { board: state.boardId }));
  if (!s) return;
  state.session = s;
  chat.sessionChanged();
  render();
  $('chat-input').focus();
}

// ---------------------------------------------------------------------------
// History: a version is saved after a pause in editing, after AI edits, on outside
// changes, and before switching boards or projects.
// ---------------------------------------------------------------------------

const IDLE_MS = 30_000;
let commitTimer = null;
let commitMessage = null;

function boardTitle(id = state.boardId) {
  return state.open?.boards.find((b) => b.id === id)?.title ?? id;
}

function scheduleCommit(message) {
  commitMessage = message;
  clearTimeout(commitTimer);
  commitTimer = setTimeout(() => commitNow(), IDLE_MS);
}

async function commitNow(who = 'you', message = null) {
  clearTimeout(commitTimer);
  const msg = message ?? commitMessage;
  commitMessage = null;
  if (!state.open || !msg) return;
  await board.flush();
  await invoke('commit_history', { who, message: msg }).catch((e) => console.warn('history', e));
}

// ---------------------------------------------------------------------------
// Files on the board
// ---------------------------------------------------------------------------

async function putFilesOnBoard(paths, point) {
  const files = await run(() => invoke('insert_files', { paths }));
  if (!files || !files.length) return false;
  board.insertFiles(files, point);
  await refreshFiles();
  renderProjectList();
  if (state.tab === 'assets') assets.render();
  const copied = files.length === 1 ? t('Added {name}', { name: files[0].name }) : t('Added {n} files', { n: files.length });
  setStatus(copied);
  return true;
}

async function addFiles() {
  const paths = await pickFiles('Choose files to put on the board');
  if (paths.length) await putFilesOnBoard(paths, null);
}

async function refreshMissing() {
  const rels = board.filesOnBoard();
  if (!rels.length || !state.open) return;
  const infos = await invoke('file_info', { rels }).catch(() => []);
  board.markMissing(new Set(infos.filter((f) => !f.exists).map((f) => f.rel)));
}

let filesTimer = null;
let changedPaths = new Set();
function onFilesChanged(payload) {
  if (!state.open || payload.project !== state.open.project.id) return;
  payload.paths.forEach((p) => changedPaths.add(p));
  clearTimeout(filesTimer);
  filesTimer = setTimeout(() => {
    const paths = [...changedPaths];
    changedPaths = new Set();
    refreshMissing();
    preview.refreshIf(paths);
    refreshFiles().then(() => { renderProjectList(); if (state.tab === 'assets') assets.render(); });
  }, 400);
}

async function onBoardChangedOutside(payload) {
  if (!state.open || payload.project !== state.open.project.id) return;
  // Whatever arrived on disk is kept as a version either way.
  await invoke('commit_history', { who: 'outside', message: `“${boardTitle(payload.board)}” changed outside the app` }).catch(() => {});
  if (payload.board === state.boardId) { board.holdSaves(true); $('banner').hidden = false; }
}

async function newNote() {
  const title = await askText($('insert'), t('Note title'));
  if (!title) return;
  const note = await run(() => invoke('create_note', { title }));
  if (!note) return;
  board.insertFiles([note], null);
  await preview.open(note.rel, { edit: true });
}

function insertMenu() {
  const on = board.panelOpen('shapes');
  openMenu($('insert'), [
    { head: t('Insert') },
    { label: t('Files…'), hint: t('or drop them'), run: addFiles },
    { label: t('Note…'), hint: t('Markdown'), run: newNote },
    { sep: true },
    { label: t('Rectangle'), run: () => board.tool('rect') },
    { label: t('Ellipse'), run: () => board.tool('ellipse') },
    { label: t('Text'), run: () => board.tool('text') },
    { label: t('Sticky note'), run: () => board.tool('sticky') },
    { label: t('Arrow'), run: () => board.tool('arrow') },
    { sep: true },
    { label: on ? t('Hide the shape library') : t('Shape library…'), run: () => board.setPanel('shapes') },
    { label: t('New board…'), hint: t('templates'), run: () => openNewBoard() },
    ...linkItems(),
  ], { align: 'center' });
}

/** "Link to a board" items for the selected shape. */
function linkItems() {
  const shape = board.selectedShape();
  if (!shape) return [{ sep: true }, { label: t('Select a shape to link it to a board'), disabled: true, run() {} }];
  const name = shape.label ? `“${shape.label.slice(0, 24)}${shape.label.length > 24 ? '…' : ''}”` : t('the shape');
  const items = [{ sep: true }, { head: t('Link {name}', { name }) }];
  // Every row of this section has the tick column, so their names line up.
  items.push({ label: t('Open as a new board'), hint: t('linked'), checked: false, run: () => expandShape(shape) });
  for (const b of state.open.boards) {
    if (b.id === state.boardId) continue;
    items.push({ label: t('To “{name}”', { name: b.title }), checked: shape.board === b.id, run: () => { board.linkShape(shape.id, b.id); setStatus(t('Linked to “{name}”', { name: b.title })); } });
  }
  if (shape.board) items.push({ label: t('Remove the link'), danger: true, run: () => { board.linkShape(shape.id, null); setStatus(t('Link removed')); } });
  return items;
}

/** Makes a board named after a shape, links the shape to it and opens it. */
async function expandShape(shape, title = shape.label || t('New board'), { ai = false } = {}) {
  const b = await run(() => invoke('create_board', { title: title.slice(0, 80), template: null }));
  if (!b) return null;
  board.linkShape(shape.id, b.id);
  await refreshBoards();
  const loaded = board.whenLoaded();
  await switchBoard(b.id, { follow: true, ai });
  await loaded;
  setStatus(t('Opened “{name}” as its own board', { name: b.title }));
  return b.id;
}

// ---------------------------------------------------------------------------
// Boards
// ---------------------------------------------------------------------------

/** While the AI is changing a board, you stay on it: its edits are meant for that board. */
function aiBusyHere() {
  if (!chat.busy()) return false;
  setStatus(t('The AI is still working on this board. Wait, or press Stop (Esc).'));
  return true;
}

const lastBoards = () => { try { return JSON.parse(localStorage.getItem('patoboard-last-boards')) || {}; } catch { return {}; } };
function rememberBoard(projectId, boardId) {
  const all = lastBoards();
  all[projectId] = boardId;
  localStorage.setItem('patoboard-last-boards', JSON.stringify(all));
}

async function switchBoard(id, { follow = false, ai = false } = {}) {
  if (!state.open || id === state.boardId) return;
  if (!ai && aiBusyHere()) return;
  rememberBoard(state.open.project.id, id);
  // A link remembers where you came from; picking a tab starts afresh.
  if (follow) state.back.push(state.boardId);
  else state.back = [];
  await commitNow();
  await preview.close();
  $('banner').hidden = true;
  state.boardId = id;
  // The board's own conversation: the AI doesn't mix boards up.
  const conv = await run(() => invoke('board_conversation', { board: id }));
  if (conv && state.boardId === id) { state.session = conv; chat.sessionChanged(); }
  render();
  await run(() => board.show(state.open.project.id, id));
  // A new board has its own undo history: the AI's undo offer is for the board it changed.
  $('ai-undo').hidden = true;
  showAiIsland();
  chat.render();
  if (state.tab !== 'chat') refreshTab();
}

async function refreshBoards() {
  if (!state.open) return;
  state.open.boards = await invoke('list_boards').catch(() => state.open.boards);
  board.setBoards(state.open.boards);
}

// ----- rename and delete boards -----

async function renameBoard(b) {
  const tab = [...document.querySelectorAll('#tabs .tab')].find((t) => t.textContent.startsWith(b.title));
  const title = await askText(tab || $('tabs'), b.title);
  if (!title || title === b.title) return;
  await run(() => invoke('rename_board', { board: b.id, title }));
  await refreshBoards();
  renderTopbar();
}

async function deleteBoard(b) {
  if (state.open.boards.length < 2) { setStatus('A project keeps at least one board'); return; }
  const ok = await ask(t('Delete the board “{name}”?\n\nIt stays in the project’s history, where it can be copied back.', { name: b.title }), t('Delete board'), t('Delete'));
  if (!ok) return;
  if (state.boardId === b.id) await switchBoard(state.open.boards.find((x) => x.id !== b.id).id);
  await commitNow();
  await run(() => invoke('delete_board', { board: b.id }));
  await commitNow('you', `Deleted the board “${b.title}”`);
  await refreshBoards();
  render();
}

/** A copy of a board (its saved state, after the last change is saved). */
/** The next or previous board tab. */
function stepBoard(dir) {
  const list = state.open?.boards ?? [];
  const i = list.findIndex((b) => b.id === state.boardId);
  if (list.length > 1 && i >= 0) switchBoard(list[(i + dir + list.length) % list.length].id);
}

async function duplicateBoard(b = state.open?.boards.find((x) => x.id === state.boardId)) {
  if (!b) return;
  await board.saveNow();
  const copy = await run(() => invoke('duplicate_board', { board: b.id, title: t('{name} copy', { name: b.title }) }));
  if (!copy) return;
  await refreshBoards();
  await switchBoard(copy.id);
  setStatus(t('Made “{name}”', { name: copy.title }));
}

function boardMenu(b, anchor, align = 'center') {
  openMenu(anchor, [
    { label: t('Rename'), run: () => renameBoard(b) },
    { label: t('Duplicate'), run: () => duplicateBoard(b) },
    { label: t('Delete'), danger: true, disabled: state.open.boards.length < 2, run: () => deleteBoard(b) },
  ], { align });
}

// ----- new board: name, template, or a description for the AI -----

const TPL_ICON = {
  blank: '<rect x="8" y="8" width="84" height="44" rx="5" stroke-dasharray="4 3"></rect>',
  'mind-map': '<ellipse cx="50" cy="30" rx="14" ry="8"></ellipse><path d="M36 28L18 14M36 32L18 46M64 28l18-14M64 32l18 14"></path><rect x="6" y="9" width="14" height="8" rx="4"></rect><rect x="6" y="42" width="14" height="8" rx="4"></rect><rect x="80" y="9" width="14" height="8" rx="4"></rect><rect x="80" y="42" width="14" height="8" rx="4"></rect>',
  swot: '<rect x="14" y="6" width="34" height="22" rx="3"></rect><rect x="52" y="6" width="34" height="22" rx="3"></rect><rect x="14" y="32" width="34" height="22" rx="3"></rect><rect x="52" y="32" width="34" height="22" rx="3"></rect>',
  'lean-canvas': '<rect x="6" y="6" width="88" height="48" rx="3"></rect><path d="M24 6v34M42 6v34M60 6v34M78 6v34M6 40h88M50 40v14M24 23h18M60 23h18"></path>',
  kanban: '<rect x="8" y="6" width="25" height="48" rx="3"></rect><rect x="38" y="6" width="25" height="48" rx="3"></rect><rect x="68" y="6" width="25" height="48" rx="3"></rect><rect x="11" y="14" width="19" height="9" rx="2"></rect><rect x="11" y="26" width="19" height="9" rx="2"></rect><rect x="41" y="14" width="19" height="9" rx="2"></rect>',
  'user-flow': '<ellipse cx="12" cy="30" rx="7" ry="5"></ellipse><rect x="24" y="24" width="18" height="12" rx="3"></rect><path d="M60 20l10 10-10 10-10-10z"></path><rect x="78" y="24" width="16" height="12" rx="3"></rect><path d="M19 30h5M42 30h8M70 30h8"></path>',
  yours: '<path d="M30 10h28l12 12v28H30z"></path><path d="M58 10v12h12"></path>',
};
let nbTemplate = 'blank';

async function openNewBoard(name = '') {
  if (!state.open) return;
  const list = await invoke('list_templates').catch(() => [{ id: 'blank', name: t('Blank'), description: t('An empty board.'), source: 'built-in' }]);
  nbTemplate = 'blank';
  const grid = $('nb-templates');
  const draw = () => grid.replaceChildren(...list.map((tpl) => {
    const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    svg.setAttribute('viewBox', '0 0 100 60');
    svg.innerHTML = TPL_ICON[tpl.id] || TPL_ICON.yours;
    // Built-in templates' names and descriptions come from Rust in English.
    const name = tpl.source === 'built-in' ? t(tpl.name) : tpl.name;
    return el('button', { type: 'button', class: 'tpl', role: 'radio', 'aria-checked': String(nbTemplate === tpl.id),
      onclick: () => { nbTemplate = tpl.id; if (!$('nb-name').value.trim() || $('nb-name').dataset.auto) { $('nb-name').value = tpl.id === 'blank' ? '' : name; $('nb-name').dataset.auto = '1'; } draw(); } },
    svg, el('strong', {}, name), el('span', {}, t(tpl.description)));
  }));
  draw();
  $('nb-name').value = name;
  delete $('nb-name').dataset.auto;
  $('nb-describe').value = '';
  $('nb-status').textContent = '';
  $('newboard').hidden = false;
  $('nb-describe').focus();
}
function closeNewBoard() { $('newboard').hidden = true; }

async function createBoard(e) {
  e?.preventDefault();
  const describe = $('nb-describe').value.trim();
  let title = $('nb-name').value.trim();
  if (!title && describe) title = describe.split(/\s+/).slice(0, 5).join(' ');
  if (!title) { $('nb-status').textContent = t('Give the board a name'); $('nb-name').focus(); return; }
  try {
    const b = await invoke('create_board', { title, template: describe ? null : nbTemplate });
    closeNewBoard();
    await refreshBoards();
    await switchBoard(b.id);
    setStatus(t('Made “{name}”', { name: b.title }));
    if (describe) {
      // The AI draws it on the new, empty board.
      await board.whenLoaded().catch(() => {});
      // In the description's own language, so an Arabic request is all Arabic.
      const arabic = /[\u0600-\u06FF]/.test(describe);
      // (An English description in the Arabic window stays English.)
      chat.send(arabic ? `ارسم هذا على اللوحة: ${describe}` : language() === 'ar' ? `Draw this on the board: ${describe}` : t('Draw this on the board: {text}', { text: describe }));
    }
  } catch (err) {
    $('nb-status').textContent = String(err);
  }
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

function render() {
  renderPanels();
  renderProjectList();
  renderTopbar();
  renderStage();
  renderChat();
}

// Below 1200 px the projects panel floats over the board instead of taking room from it:
// hidden until ⌘1 (or its button), and gone again when you click the board.
const NARROW = 1200;
const isNarrow = () => window.innerWidth < NARROW;
let projectsPeek = false;
const projectsShown = () => (isNarrow() ? projectsPeek : state.settings.show_projects);

function renderPanels() {
  const narrow = isNarrow();
  app.dataset.overlay = narrow ? 'on' : 'off';
  app.dataset.projects = projectsShown() ? 'on' : 'off';
  app.dataset.chat = state.settings.show_chat ? 'on' : 'off';
  app.dataset.swap = chatSwapped() ? 'on' : 'off';
  const tp = $('toggle-projects'), tc = $('toggle-chat');
  tp.setAttribute('aria-expanded', String(projectsShown()));
  tc.setAttribute('aria-expanded', String(state.settings.show_chat));
  $('new-topic').disabled = !canStartTopic();
  applyWidths();
  // The board knows how much of the window the panels cover, to center things in the rest.
  const side = $('projects-panel').offsetWidth + 16, chatW = $('chat-panel').offsetWidth + 16;
  const startW = projectsShown() && !narrow ? side : 8, endW = state.settings.show_chat ? chatW : 8;
  // The projects panel is on the left, unless the layout is mirrored (Arabic, or the chat moved).
  const flip = mirrored();
  board.setInsets({ left: flip ? endW : startW, right: flip ? startW : endW });
  // After the panels' slide, the room beside the tools bar is known.
  setTimeout(fitStatus, 260);
}

// ----- the chat panel on either side (drag its grip across, or ⌘K → Move the chat) -----
/** Whether the chat was moved to the other side (the projects panel then takes its place). */
const chatSwapped = () => state.settings.chat_side === 'start';
/** Whether the chat is on the left of the window: Arabic and a moved chat each flip the layout. */
const mirrored = () => (document.documentElement.dir === 'rtl') !== chatSwapped();
const chatOnLeft = () => mirrored();
/** Puts the chat on the left or right of the window. */
function moveChat(toLeft) {
  if (toLeft === chatOnLeft()) return;
  const rtl = document.documentElement.dir === 'rtl';
  state.settings.chat_side = toLeft !== rtl ? 'start' : 'end';
  renderPanels();
  saveSettings();
  setStatus(toLeft ? t('The chat is on the left') : t('The chat is on the right'));
}
function setupChatDock() {
  const grip = $('chat-grip'), panel = $('chat-panel');
  let hint = null;
  grip.addEventListener('pointerdown', (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    e.stopPropagation(); // not a window drag
    grip.setPointerCapture(e.pointerId);
    const startX = e.clientX;
    let moved = false;
    const move = (ev) => {
      const dx = ev.clientX - startX;
      if (!moved && Math.abs(dx) < 6) return;
      if (!moved) {
        moved = true;
        app.classList.add('docking');
        hint = document.createElement('div');
        hint.className = 'dock-hint';
        document.body.append(hint);
      }
      panel.style.transform = `translateX(${dx}px)`;
      // Past the middle of the window, the other side is where it lands.
      const toLeft = ev.clientX < window.innerWidth / 2;
      const other = toLeft !== chatOnLeft();
      hint.classList.toggle('left', toLeft);
      hint.classList.toggle('on', other);
      hint.style.width = panel.offsetWidth + 'px';
    };
    const up = (ev) => {
      grip.removeEventListener('pointermove', move); grip.removeEventListener('pointerup', up); grip.removeEventListener('pointercancel', up);
      panel.style.transform = '';
      app.classList.remove('docking');
      hint?.remove(); hint = null;
      if (moved && ev.type === 'pointerup') moveChat(ev.clientX < window.innerWidth / 2);
    };
    grip.addEventListener('pointermove', move);
    grip.addEventListener('pointerup', up);
    grip.addEventListener('pointercancel', up);
  });
  grip.addEventListener('keydown', (e) => {
    if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') { e.preventDefault(); moveChat(e.key === 'ArrowLeft'); }
  });
}
setupChatDock();

// ----- resizing the side panels (drag the inner edge; double-click for the default) -----
const WIDTH = { projects: { key: 'side_w', css: '--side-w', min: 180, max: 440 }, chat: { key: 'chat_w', css: '--chat-w', min: 300, max: 720 } };
/** A width that leaves the board at least 620 px (room for its floating toolbars) between the two panels. */
function fitWidth(which, w) {
  const spec = WIDTH[which];
  // The other panel takes room only while it is shown beside the board.
  const otherShown = which === 'projects' ? state.settings.show_chat : (projectsShown() && !isNarrow());
  const other = otherShown ? (which === 'projects' ? $('chat-panel') : $('projects-panel')).offsetWidth : 0;
  const room = window.innerWidth - other - 620 - 32;
  return Math.round(Math.max(spec.min, Math.min(spec.max, room, w)));
}
function applyWidths() {
  for (const which of Object.keys(WIDTH)) {
    const { key, css } = WIDTH[which], w = state.settings[key];
    if (w) app.style.setProperty(css, fitWidth(which, w) + 'px'); else app.style.removeProperty(css);
  }
}
function setupResize(which) {
  const handle = $('resize-' + which), panel = which === 'projects' ? $('projects-panel') : $('chat-panel');
  const set = (w) => { state.settings[WIDTH[which].key] = fitWidth(which, w); renderPanels(); };
  const done = () => { renderPanels(); saveSettings(); };
  handle.addEventListener('pointerdown', (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    handle.setPointerCapture(e.pointerId);
    const r = panel.getBoundingClientRect();
    // Which side of the panel is its outer (window) edge.
    const fromLeft = (which === 'projects') !== mirrored();
    app.classList.add('resizing'); handle.classList.add('active');
    const move = (ev) => set(fromLeft ? ev.clientX - r.left : r.right - ev.clientX);
    const up = () => {
      handle.removeEventListener('pointermove', move); handle.removeEventListener('pointerup', up); handle.removeEventListener('pointercancel', up);
      app.classList.remove('resizing'); handle.classList.remove('active');
      done();
    };
    handle.addEventListener('pointermove', move);
    handle.addEventListener('pointerup', up);
    handle.addEventListener('pointercancel', up);
  });
  handle.addEventListener('dblclick', () => { state.settings[WIDTH[which].key] = 0; done(); });
  handle.addEventListener('keydown', (e) => {
    if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') return;
    e.preventDefault();
    const grow = (e.key === 'ArrowRight') !== mirrored() === (which === 'projects');
    set(panel.offsetWidth + (grow ? 16 : -16));
    done();
  });
}
setupResize('projects');
setupResize('chat');
window.addEventListener('resize', () => applyWidths());

function renderProjectList() {
  const list = $('project-list');
  const rows = [];
  for (const p of state.projects) {
    const isOpen = state.open?.project.id === p.id;
    const label = el('span', { class: 'label' }, p.name);
    const main = el('button', { class: 'row-main', 'aria-expanded': String(isOpen), onclick: () => (isOpen ? null : openProject(p.id)) },
      icon(isOpen ? ICON.open : ICON.closed),
      el('span', { class: 'folder' }, icon(ICON.folder)),
      label,
      p.status === 'missing' ? el('span', { class: 'badge' }, t('Missing')) : null);
    rows.push(el('div', { class: 'row project', title: p.path, 'data-project': p.id },
      main,
      el('button', { class: 'icon-btn small more', 'aria-label': 'Options for ' + p.name,
        onclick: (e) => projectMenu(p, e.currentTarget) }, icon(ICON.more))));
    if (state.editing === 'project:' + p.id) queueMicrotask(() => inlineEdit(main, p.name, (v) => renameProject(p.id, v)));

    if (isOpen) {
      // The open project's boards (the same as the tabs above the board).
      for (const b of state.open.boards) {
        const bmain = el('button', { class: 'row-main', title: b.title, onclick: () => switchBoard(b.id) },
          el('span', { class: 'board-ic' }, icon(ICON.board)), el('span', { class: 'label' }, b.title));
        rows.push(el('div', { class: 'row sub', 'data-board': b.id, 'aria-current': String(state.boardId === b.id) }, bmain));
      }
      // Its files (● = on this board); the rest are one ⌘K away.
      if (state.files.length) {
        const onBoard = new Set(board.filesOnBoard());
        const files = [...state.files].sort((a, b) => (onBoard.has(b.rel) - onBoard.has(a.rel)) || a.name.localeCompare(b.name));
        const MAX = 8;
        rows.push(el('div', { class: 'side-sub' }, t('Files')));
        for (const f of files.slice(0, MAX)) {
          rows.push(el('div', { class: 'row sub file', 'data-file': f.rel },
            el('button', { class: 'row-main', title: f.rel, onclick: () => preview.open(f.rel) },
              el('span', { class: 'file-kind k-' + f.kind }, (f.name.split('.').pop() || '').slice(0, 4).toUpperCase()),
              el('bdi', { class: 'label' }, f.name),
              onBoard.has(f.rel) ? el('span', { class: 'on-board', title: t('On this board') }) : null)));
        }
        if (files.length > MAX) {
          rows.push(el('div', { class: 'row sub more-files' },
            el('button', { class: 'row-main muted', onclick: () => palette.open() }, t('{n} more files… (⌘K)', { n: files.length - MAX }))));
        }
      }
    }
  }
  list.replaceChildren(...rows);
}

/** "now", "14:05", "Dec 12" */
function shortWhen(ms) {
  if (!ms) return '';
  const d = new Date(ms), now = new Date();
  if (now - d < 60_000) return t('now');
  if (d.toDateString() === now.toDateString()) return d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
  return d.toLocaleDateString([], { month: 'short', day: 'numeric' });
}

function renderTopbar() {
  const tabs = $('tabs');
  // Where you are: project › board.
  const crumb = $('crumb') || document.createElement('div');
  if (!state.open) { crumb.replaceChildren(el('span', { class: 'proj' }, 'Patoboard')); tabs.replaceChildren(); return; }
  crumb.replaceChildren(
    el('span', { class: 'proj', title: state.open.project.path, 'data-tauri-drag-region': '' }, state.open.project.name),
    state.boardId ? el('span', { class: 'sep' }, '›') : '',
    state.boardId ? el('bdi', { class: 'board-name', 'data-tauri-drag-region': '' }, boardTitle()) : '');
  const items = state.open.boards.map((b) =>
    el('button', { class: 'tab', 'aria-current': String(b.id === state.boardId), title: b.title, onclick: () => switchBoard(b.id),
      ondblclick: () => renameBoard(b), oncontextmenu: (e) => { e.preventDefault(); boardMenu(b, e.currentTarget); } },
      icon(ICON.board),
      el('bdi', { class: 'tab-label' }, b.title)));
  const add = el('button', { class: 'icon-btn small', title: t('New board (templates)'), 'aria-label': t('New board'),
    onclick: () => openNewBoard() }, icon(ICON.plus));
  // Many boards: the tabs scroll (wheel or trackpad), faded at the edges, and "All boards"
  // lists every one to jump to.
  const strip = el('div', { class: 'tabs-strip' }, ...items);
  const all = el('button', { class: 'icon-btn small tabs-all', title: t('All boards'), 'aria-label': t('All boards'), 'aria-haspopup': 'menu',
    onclick: (e) => openMenu(e.currentTarget, [{ head: t('Boards ({n})', { n: state.open.boards.length }) },
      ...state.open.boards.map((b) => ({ label: b.title, checked: b.id === state.boardId, run: () => switchBoard(b.id) }))], { align: 'end' }) },
    icon(ICON.open));
  tabs.replaceChildren(strip, all, add);
  strip.addEventListener('wheel', (e) => {
    if (Math.abs(e.deltaY) > Math.abs(e.deltaX)) { strip.scrollLeft += document.documentElement.dir === 'rtl' ? -e.deltaY : e.deltaY; e.preventDefault(); }
  }, { passive: false });
  const edges = () => {
    const max = strip.scrollWidth - strip.clientWidth;
    const pos = Math.abs(strip.scrollLeft);
    strip.classList.toggle('more-before', pos > 2);
    strip.classList.toggle('more-after', pos < max - 2);
    all.hidden = max <= 2;
  };
  strip.addEventListener('scroll', edges);
  requestAnimationFrame(() => {
    strip.querySelector('.tab[aria-current="true"]')?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
    edges();
  });
  board.setBoards(state.open.boards);
  // "← Main": back to the board a link came from.
  const back = state.back.at(-1);
  const backBoard = back && state.open.boards.find((b) => b.id === back);
  $('board-back').hidden = !backBoard;
  if (backBoard) $('board-back').textContent = '← ' + backBoard.title;
}

function renderStage() {
  const stage = $('stage');
  const empty = $('empty');
  let card = null;
  if (!state.projects.length) {
    card = el('div', { class: 'empty-card' },
      el('span', { class: 'duck big-duck', 'aria-hidden': 'true' }),
      el('h1', {}, t('Start with a folder')),
      el('p', {}, t('A project is any folder on your computer, for example one on your Desktop. Its files can go on the board, and the AI will be able to read them.')),
      el('div', { class: 'actions' }, el('button', { class: 'primary', onclick: chooseFolder }, t('Open a folder…'))),
      el('p', { class: 'hint' }, t('Or drop a folder anywhere in this window.')));
  } else if (!state.open) {
    const missing = state.projects.find((p) => p.id === state.settings.last_project && p.status === 'missing');
    card = el('div', { class: 'empty-card' },
      el('h1', {}, missing ? t('Folder not found') : t('Pick a project')),
      el('p', {}, missing
        ? el('span', {}, `“${missing.name}” was at `, el('code', {}, missing.path), '. It may have been moved, renamed or be on an unplugged drive.')
        : t('Choose a project on the left, or open another folder.')),
      el('div', { class: 'actions' },
        missing ? el('button', { class: 'primary', onclick: () => locateProject(missing) }, t('Locate folder…'))
                : el('button', { class: 'primary', onclick: chooseFolder }, t('Open a folder…'))));
  }
  empty.hidden = !card;
  if (card) empty.replaceChildren(card);
  stage.classList.toggle('no-board', !!card);
  const ready = !card && !!board.editor();
  $('open-history').disabled = !ready;
  $('present').disabled = !ready;
  app.classList.toggle('no-board', !ready);
}

function renderChat() { chat.render(); }

// ---------------------------------------------------------------------------
// Settings: panels and theme
// ---------------------------------------------------------------------------

const systemDark = matchMedia('(prefers-color-scheme: dark)');

function applyTheme() {
  const theme = state.settings.theme;
  const darkOn = theme === 'dark' || (theme === 'system' && systemDark.matches);
  document.documentElement.dataset.theme = darkOn ? 'dark' : 'light';
  board.setDark(darkOn);
  applyLook();
}

/** Settings → Board & app: grid, snapping, the interface's text size, the duck's swimming. */
function applyLook() {
  const s = state.settings;
  board.setPrefs({ grid: s.grid !== false, snap: s.snap !== false });
  const root = document.documentElement;
  // The window's own zoom (like ⌘+ in a browser): text and controls grow together.
  const zoom = { small: 0.9, normal: 1, large: 1.12 }[s.ui_scale] ?? 1;
  window.__TAURI__?.webview?.getCurrentWebview?.().setZoom?.(zoom).catch?.(() => {});
  root.dataset.motion = s.duck_motion === false ? 'still' : 'on';
}
systemDark.addEventListener('change', applyTheme);

async function saveSettings() {
  await run(() => invoke('set_settings', { settings: state.settings }));
}

// ----- the AI panel's tabs: Chat · Format · History · Project assets -----
const TABS = ['chat', 'format', 'history', 'assets'];
function showTab(name) {
  if (!TABS.includes(name)) return;
  state.tab = name;
  if (!state.settings.show_chat) togglePanel('chat');
  for (const tab of TABS) $('tab-' + tab).setAttribute('aria-selected', String(tab === name));
  $('messages').hidden = $('composer').hidden = name !== 'chat';
  $('view-format').hidden = name !== 'format';
  $('view-history').hidden = name !== 'history';
  $('view-assets').hidden = name !== 'assets';
  $('toggle-format').setAttribute('aria-pressed', String(name === 'format'));
  refreshTab();
}
/** Redraws the tab shown (after a board switch, a restore, file changes…). */
function refreshTab() {
  if (state.tab === 'format') format.render();
  if (state.tab === 'history' && state.boardId) history.open(state.boardId, boardTitle());
  if (state.tab === 'assets') assets.render();
}
let formatFrame = 0;
function selectionChanged() {
  if (state.tab !== 'format' || formatFrame) return;
  formatFrame = requestAnimationFrame(() => { formatFrame = 0; format.render(); });
}
for (const tab of TABS) $('tab-' + tab).addEventListener('click', () => showTab(tab));

function togglePanel(which) {
  if (which === 'projects' && isNarrow()) { projectsPeek = !projectsPeek; renderPanels(); return; }
  const key = which === 'projects' ? 'show_projects' : 'show_chat';
  state.settings[key] = !state.settings[key];
  renderPanels();
  saveSettings();
}

/** App shortcuts (also while the board has the keyboard). */
export const SHORTCUTS = [
  ['⌘K', 'Command menu'], ['⌘N', 'New topic'], ['⇧⌘N', 'New board…'], ['⇧⌘D', 'Duplicate this board'], ['⌘[ / ⌘]', 'Previous / next board'], ['⌘L', 'Focus the chat'],
  ['⌘1', 'Hide projects'], ['⌘2', 'Hide chat'], ['⌘,', 'Settings'],
  ['⌥⌘P', 'Present this board'], ['→ / ←', 'Next / previous step'],
  ['↵', 'Send'], ['Esc', 'Stop the answer'], ['⌘Z', 'Undo'], ['⇧⌘Z', 'Redo'],
];
function onKey(e) {
  if (present.isOn() && present.key(e)) return;
  if ((e.metaKey || e.ctrlKey) && e.altKey && e.key.toLowerCase() === 'p') { e.preventDefault(); present.start(); return; }
  if (!(e.metaKey || e.ctrlKey) || e.altKey) return;
  const k = e.key.toLowerCase();
  const act = (fn) => { e.preventDefault(); e.stopPropagation(); fn(); };
  if (e.shiftKey) {
    if (k === 'n') act(() => openNewBoard());
    if (k === 'd') act(() => duplicateBoard());
    return;
  }
  if (k === '1') act(() => togglePanel('projects'));
  if (k === '2') act(() => togglePanel('chat'));
  if (k === ',') act(() => settings.open());
  if (k === 'k') act(() => (palette.isOpen() ? palette.close() : palette.open()));
  if (k === 'n') act(() => newTopic());
  if (e.key === ']') act(() => stepBoard(1));
  if (e.key === '[') act(() => stepBoard(-1));
  if (k === 'l') act(() => { showTab('chat'); $('chat-input').focus(); });
}

// ----- export -----

/** A file name for the board or project, without characters macOS dislikes. */
const fileName = (s) => (s || 'Patoboard').replace(/[\/:*?"<>|]+/g, '-').trim();

async function exportBoard(kind) {
  if (!state.open || !board.editor()) return;
  const ext = kind === 'board' ? 'patoboard' : kind;
  const path = await saveDialog(t('Export'), `${state.open.project.path}/${fileName(boardTitle())}.${ext}`, [{ name: kind === 'board' ? 'Patoboard' : ext.toUpperCase(), extensions: [ext] }]);
  if (!path) return;
  setStatus(t('Exporting…'));
  try {
    if (kind === 'board') {
      await invoke('save_text_export', { path, text: board.boardXml() });
    } else {
      // The editor draws the image; a PDF is made from the PNG.
      const data = await board.exportImage(kind === 'svg' ? 'svg' : 'png');
      if (!data) throw new Error('The board could not be drawn');
      await invoke('save_export', { path, data, pdf: kind === 'pdf' });
    }
    setStatus(t('Exported to {name}', { name: path.split('/').pop() }));
  } catch (err) { setStatus(String(err)); }
}

async function exportSession() {
  if (!state.session) return;
  const path = await saveDialog(t('Export'), `${state.open.project.path}/${fileName(state.open.project.name + ' conversation')}.md`, [{ name: 'Markdown', extensions: ['md'] }]);
  if (!path) return;
  try {
    const text = await invoke('session_markdown', { id: state.session.id });
    await invoke('save_text_export', { path, text });
    setStatus(t('Exported to {name}', { name: path.split('/').pop() }));
  } catch (err) { setStatus(String(err)); }
}

async function exportProject(withHistory) {
  if (!state.open) return;
  await leaveProject();
  const parent = state.open.project.path.split('/').slice(0, -1).join('/');
  const path = await saveDialog(t('Export'), `${parent}/${fileName(state.open.project.name)}.zip`, [{ name: 'Zip', extensions: ['zip'] }]);
  if (!path) return;
  setStatus(t('Exporting…'));
  try {
    await invoke('export_project_zip', { path, withHistory });
    setStatus(t('Exported to {name}', { name: path.split('/').pop() }));
  } catch (err) { setStatus(String(err)); }
}

// ----- ⌘K: everything you can open or do -----

const FILE_ICON = '<path d="M14 3H7a2 2 0 00-2 2v14a2 2 0 002 2h10a2 2 0 002-2V8z"></path><path d="M14 3v5h5"></path>';
function paletteItems() {
  const A = t('Actions');
  const has = !!state.open, ready = has && !!board.editor();
  const ACT = '<path d="M13 3L5 13.5h6L10 21l8-10.5h-6z"></path>';
  const item = (group, label, run, hint) => ({ group, label: t(label), en: label, hint, run, icon: ACT });
  const actions = [
    item(A, 'New topic', newTopic, '⌘N'),
    item(A, 'New board…', () => openNewBoard(), '⇧⌘N'),
    item(A, 'Duplicate this board', () => duplicateBoard(), '⇧⌘D'),
    item(A, 'Next board', () => stepBoard(1), '⌘]'),
    item(A, 'Previous board', () => stepBoard(-1), '⌘['),
    item(A, 'Focus the chat', () => { showTab('chat'); $('chat-input').focus(); }, '⌘L'),
    item(A, 'Format the selection', () => showTab('format')),
    item(A, 'Project assets', () => showTab('assets')),
    item(A, projectsShown() ? 'Hide projects' : 'Show projects', () => togglePanel('projects'), '⌘1'),
    item(A, state.settings.show_chat ? 'Hide chat' : 'Show chat', () => togglePanel('chat'), '⌘2'),
    item(A, 'Settings', () => settings.open(), '⌘,'),
    item(A, 'AI model', () => settings.open('ai')),
    item(A, 'Open a folder…', chooseFolder),
    item(A, chatOnLeft() ? 'Move the chat to the right' : 'Move the chat to the left', () => moveChat(!chatOnLeft())),
    item(A, document.documentElement.dataset.theme === 'dark' ? 'Switch to light theme' : 'Switch to dark theme', () => {
      state.settings.theme = document.documentElement.dataset.theme === 'dark' ? 'light' : 'dark'; applyTheme(); saveSettings();
    }),
    // One command per other language, named in that language too ("Switch to Spanish · Español").
    ...[['en', 'Switch to English', 'English'], ['ar', 'Switch to Arabic', 'العربية'], ['es', 'Switch to Spanish', 'Español'], ['fr', 'Switch to French', 'Français']]
      .filter(([code]) => code !== language())
      .map(([code, label, own]) => ({ ...item(A, label, () => settingsHooks.setLanguage(code)), label: `${t(label)} · ${own}` })),
  ];
  if (ready) {
    actions.push(
      item(A, 'Present this board', () => present.start(), '⌥⌘P'),
      item(A, 'Files…', addFiles), item(A, 'Note…', newNote), item(A, 'Board history…', () => showTab('history')),
      item(A, 'Export board as PNG…', () => exportBoard('png')), item(A, 'Export board as PDF…', () => exportBoard('pdf')),
      item(A, 'Export board as SVG…', () => exportBoard('svg')), item(A, 'Export board as a Patoboard file…', () => exportBoard('board')),
    );
  }
  if (state.session?.messages.length) actions.push(item(A, 'Export conversation as Markdown…', exportSession));
  if (has) actions.push(item(A, 'Export project as zip…', () => exportProject(false)), item(A, 'Export project as zip, with its history…', () => exportProject(true)));
  // Boards, then files, then actions, then other projects.
  const items = [];
  for (const b of state.open?.boards ?? []) items.push({ group: t('Boards'), label: b.title, icon: ICON.board, hint: b.id === state.boardId ? t('Shown now') : '', run: () => switchBoard(b.id) });
  const onBoard = new Set(board.filesOnBoard());
  for (const f of state.files) items.push({ group: t('Files'), label: f.name, icon: FILE_ICON, hint: [f.rel.includes('/') ? f.rel : '', onBoard.has(f.rel) ? t('on this board') : ''].filter(Boolean).join(' · '), run: () => preview.open(f.rel) });
  items.push(...actions);
  for (const p of state.projects) if (p.id !== state.open?.project.id) items.push({ group: t('Projects'), label: p.name, hint: p.path, icon: ICON.folder, run: () => openProject(p.id) });
  return items;
}

// ---------------------------------------------------------------------------
// Wiring
// ---------------------------------------------------------------------------

// ----- right-click: Patoboard's own menus, by what is under the pointer --------------
// The web view's menu (Reload, Inspect Element…) never shows.

/** An anchor for openMenu() at a point on screen. */
const pointAt = (x, y) => ({ getBoundingClientRect: () => ({ left: x, right: x, top: y, bottom: y, width: 0, height: 0 }) });

const isEditable = (n) => !!n && (n.isContentEditable || n.tagName === 'TEXTAREA'
  || (n.tagName === 'INPUT' && /^(text|search|url|email|number|password|)$/i.test(n.type || '')));

/** Cut / Copy / Paste / Select all for a text field (here or on the board, `doc`). */
function textMenu(doc, field, x, y) {
  const plain = field.tagName === 'INPUT' || field.tagName === 'TEXTAREA';
  const sel = doc.getSelection();
  const range = !plain && sel.rangeCount ? sel.getRangeAt(0).cloneRange() : null;
  const start = plain ? field.selectionStart : 0, end = plain ? field.selectionEnd : 0;
  const picked = plain ? field.value.slice(start, end) : sel.toString();
  const readOnly = field.readOnly || field.disabled;
  // The menu takes the focus: give it back, with the same selection, before acting.
  const back = () => {
    field.focus();
    if (plain) field.setSelectionRange(start, end);
    else if (range) { sel.removeAllRanges(); sel.addRange(range); }
  };
  const copy = () => navigator.clipboard.writeText(picked).catch(() => {});
  openMenu(pointAt(x, y), [
    { label: t('Cut'), hint: '⌘X', disabled: !picked || readOnly, run: async () => { await copy(); back(); doc.execCommand('delete'); } },
    { label: t('Copy'), hint: '⌘C', disabled: !picked, run: copy },
    { label: t('Paste'), hint: '⌘V', disabled: readOnly, run: async () => {
      const text = await invoke('clipboard_text').catch(() => '');
      back();
      if (text) doc.execCommand('insertText', false, text);
    } },
    { sep: true },
    { label: t('Select all'), hint: '⌘A', run: () => { field.focus(); if (plain) field.select(); else doc.execCommand('selectAll'); } },
  ], { align: 'start' });
}

/** The chat box, with `text` added (for "Ask Pato about this"). */
function askAbout(text, { quote = true } = {}) {
  if (!state.settings.show_chat) togglePanel('chat');
  showTab('chat');
  const input = $('chat-input');
  const add = quote ? text.trim().split('\n').map((l) => '> ' + l).join('\n') + '\n' : text + ' ';
  input.value = (input.value ? input.value.trimEnd() + (quote ? '\n' : ' ') : '') + add;
  input.dispatchEvent(new Event('input', { bubbles: true }));
  input.focus();
  input.setSelectionRange(input.value.length, input.value.length);
}

function fileMenu(f, x, y) {
  const onBoard = new Set(board.filesOnBoard()).has(f.rel);
  openMenu(pointAt(x, y), [
    { label: t('Preview'), run: () => preview.open(f.rel) },
    { label: t('Open in its app'), run: () => invoke('open_file', { rel: f.rel }).catch((e) => setStatus(String(e))) },
    { label: t('Show in Finder'), run: () => invoke('reveal_file', { rel: f.rel }).catch((e) => setStatus(String(e))) },
    { sep: true },
    onBoard
      ? { label: t('Show on this board'), disabled: !state.boardId, run: () => board.selectFile(f.rel) }
      : { label: t('Put on this board'), disabled: !state.boardId, run: () => { board.insertFiles([f], null); renderProjectList(); } },
    { label: t('Ask Pato about this file'), run: () => askAbout(mention.mentionText(f.rel), { quote: false }) },
  ], { align: 'start' });
}

/** The menu for a chat message: the same actions as its buttons, plus Copy for selected text. */
function messageMenu(turn, picked, x, y) {
  const items = [];
  if (picked) items.push({ label: t('Copy'), hint: '⌘C', run: () => navigator.clipboard.writeText(picked).catch(() => {}) },
    { label: t('Ask Pato about this'), run: () => askAbout(picked) }, { sep: true });
  for (const b of turn.querySelectorAll('.msg-actions button, .edits-card button')) {
    const label = b.getAttribute('aria-label') || b.textContent.trim();
    if (label) items.push({ label: label === t('Copy') ? t('Copy message') : label, disabled: b.disabled, run: () => b.click() });
  }
  if (items.length) openMenu(pointAt(x, y), items, { align: 'start' });
}

// WebKit selects the word under the pointer on a right-click: only text selected before the
// click counts as "selected" in the menus.
let selectedBefore = '';
document.addEventListener('mousedown', (e) => { if (e.button === 2) selectedBefore = getSelection().toString().trim(); }, true);

/** The board's right-click menu, for the selection or for empty space. */
function canvasMenu(info, x, y) {
  const at = pointAt(x, y);
  const cmd = (name) => () => board.command(name);
  if (!info.count) {
    return openMenu(at, [
      { label: t('Paste here'), hint: '⌘V', run: () => board.pasteHere() },
      { sep: true },
      { label: t('Add a note here'), run: () => board.tool('sticky', { here: true }) },
      { label: t('Add a shape here'), run: () => board.tool('rect', { here: true }) },
      { label: t('Add text here'), run: () => board.tool('text', { here: true }) },
      { sep: true },
      { label: t('Select all'), hint: '⌘A', run: cmd('selectAll') },
      { label: t('Fit the board in view'), run: () => board.fitOrReset() },
    ], { align: 'start' });
  }
  const one = info.count === 1;
  const items = [
    one ? { label: t('Edit text'), hint: '↵', run: () => board.editText() } : null,
    { label: t('Ask Pato about this'), run: () => { showTab('chat'); const input = $('chat-input'); if (!input.value.trim()) input.value = t('About the selection: '); input.focus(); chat.renderComposer(); } },
    { sep: true },
    { label: t('Cut'), hint: '⌘X', run: cmd('cut') },
    { label: t('Copy'), hint: '⌘C', run: cmd('copy') },
    { label: t('Duplicate'), hint: '⌘D', run: cmd('duplicate') },
    { sep: true },
    { label: t('Bring to front'), hint: '⇧⌘F', run: cmd('toFront') },
    { label: t('Send to back'), hint: '⇧⌘B', run: cmd('toBack') },
    info.count > 1 ? { label: t('Group'), hint: '⌘G', run: cmd('group') } : null,
    info.grouped ? { label: t('Ungroup'), hint: '⇧⌘U', run: cmd('ungroup') } : null,
    { label: info.locked ? t('Unlock') : t('Lock'), run: cmd('lockUnlock') },
    { label: t('Style…'), run: () => { if (!state.settings.show_chat) togglePanel('chat'); showTab('format'); } },
  ];
  // Linking a shape to another board (one shape only).
  if (one && info.shapes === 1 && state.open) items.push(...linkItems());
  items.push({ sep: true }, { label: t('Delete'), hint: '⌫', danger: true, run: cmd('delete') });
  openMenu(at, items.filter(Boolean), { align: 'start' });
}

function onContextMenu(e) {
  if (e.defaultPrevented) return; // a control with its own menu (the board tabs) took it
  e.preventDefault();
  const n = e.target instanceof Element ? e.target : e.target.parentElement;
  if (!n) return;
  const x = e.clientX, y = e.clientY;
  if (isEditable(n)) return textMenu(document, n, x, y);
  const picked = selectedBefore;
  selectedBefore = '';
  if (!picked) getSelection().removeAllRanges();
  const turn = n.closest('.turn');
  if (turn) return messageMenu(turn, picked, x, y);
  if (picked) {
    return openMenu(pointAt(x, y), [
      { label: t('Copy'), hint: '⌘C', run: () => navigator.clipboard.writeText(picked).catch(() => {}) },
      { label: t('Ask Pato about this'), run: () => askAbout(picked) },
    ], { align: 'start' });
  }
  const row = n.closest('[data-project], [data-board], [data-file]');
  if (row?.dataset.file) {
    const f = state.files.find((x) => x.rel === row.dataset.file);
    return f ? fileMenu(f, x, y) : undefined;
  }
  if (row?.dataset.board) {
    const b = state.open?.boards.find((x) => x.id === row.dataset.board);
    return b ? boardMenu(b, pointAt(x, y), 'start') : undefined;
  }
  if (row?.dataset.project) {
    const p = state.projects.find((x) => x.id === row.dataset.project);
    return p ? projectMenu(p, pointAt(x, y), 'start') : undefined;
  }
  // Empty space in a panel: what that panel is for. Buttons and the rest get no menu.
  if (n.closest('button, a, select, label')) return;
  if (n.closest('#projects-panel')) {
    return openMenu(pointAt(x, y), [
      { label: t('Open a folder as a project…'), run: chooseFolder },
      state.open ? { label: t('New board…'), hint: '⇧⌘N', run: () => openNewBoard() } : null,
      { sep: true },
      { label: t('Settings…'), hint: '⌘,', run: () => settings.open() },
    ].filter(Boolean), { align: 'start' });
  }
  if (n.closest('#messages')) {
    return openMenu(pointAt(x, y), [
      { label: t('New topic'), hint: '⌘N', disabled: !canStartTopic(), run: newTopic },
    ], { align: 'start' });
  }
}
document.addEventListener('contextmenu', onContextMenu);

$('toggle-projects').addEventListener('click', () => togglePanel('projects'));
$('toggle-chat').addEventListener('click', () => togglePanel('chat'));
$('add-project').addEventListener('click', chooseFolder);
$('new-topic').addEventListener('click', newTopic);
$('open-palette').addEventListener('click', () => palette.open());
$('side-search').addEventListener('click', () => palette.open());
$('open-settings').addEventListener('click', () => settings.open());
document.addEventListener('keydown', onKey, true);

$('composer').addEventListener('submit', (e) => {
  clearTimeout(summaryTimer);
  e.preventDefault();
  if (chat.busy()) { chat.stop(); return; }
  const input = $('chat-input');
  const text = input.value;
  if (!text.trim()) return;
  input.value = '';
  renderScope();
  chat.send(text);
});
$('chat-input').addEventListener('input', () => chat.renderComposer());
$('chat-input').addEventListener('keydown', (e) => {
  if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) { e.preventDefault(); if (!chat.busy()) $('composer').requestSubmit(); }
});

// While the AI edits, its Stop rides on its cursor (one place to look); afterwards the
// island at the bottom offers to undo its edit.
let islandWho = null; // who made the last edit, when it was not Patoboard's AI ("Claude Code")
function showAiIsland() {
  const editing = !$('ai-stop').hidden;
  $('ai-cursor').classList.toggle('working', editing);
  $('ai-island').hidden = editing || $('ai-undo').hidden;
  const who = islandWho ?? (models?.models.some((m) => m.id === models.default) ? $('model-name').textContent : t('AI'));
  $('ai-island').querySelector('strong').textContent = $('ai-stop').hidden ? `${who} edited this board` : `${who} is editing this board`;
}
let aiUndoTimer = null;
$('ai-stop').addEventListener('click', () => { if (chat.busy()) chat.stop(); else board.stopAi(); });
$('ai-cursor-stop').addEventListener('click', () => $('ai-stop').click());
$('ai-undo').addEventListener('click', undoAiEdit);

board.init({
  status: (msg) => setStatus(t(msg), { state: msg === 'Saved' || msg === 'Editing…' }),
  editorReady: () => renderStage(),
  key: onKey,
  saved: (id) => scheduleCommit(`Edited “${boardTitle(id)}”`),
  openFile: (rel) => preview.open(rel),
  loaded: () => { refreshMissing(); renderProjectList(); },
  openBoard: (id) => switchBoard(id, { follow: true }),
  escape: () => onEscape(),
  pasteLink: (url) => clipLink(url),
  selection: () => selectionChanged(),
  pointer: () => { if (isNarrow() && projectsPeek) { projectsPeek = false; renderPanels(); } },
  contextmenu: (doc, field, x, y) => textMenu(doc, field, x, y),
  boardMenu: (info, x, y) => canvasMenu(info, x, y),
  view: (v) => {
    if (v.zoom != null) $('zoom-pct').textContent = v.zoom + '%';
    if (v.tool) setTool(v.tool);
  },
});
preview.init({
  status: setStatus,
  noteSaved: (f) => scheduleCommit(`Edited note “${f.name}”`),
});
history.init({
  status: setStatus,
  beforeOpen: () => commitNow(),
  restored: (xml, label) => { board.showXml(xml); setStatus('Restored the version from ' + label); },
  copied: async (info) => { state.open.boards.push(info); await switchBoard(info.id); setStatus('Copied as “' + info.title + '”'); },
  done: () => { if (state.tab === 'history') refreshTab(); },
});
format.init({
  askAi: () => {
    showTab('chat');
    const input = $('chat-input');
    if (!input.value.trim()) input.value = t('About the selection: ');
    input.focus();
    chat.renderComposer();
  },
});
assets.init({
  state: () => state,
  open: (rel) => preview.open(rel),
  addFiles: () => addFiles(),
  locate: async (rel, boardId) => {
    if (boardId !== state.boardId) { await switchBoard(boardId); await board.whenLoaded().catch(() => {}); }
    if (!board.selectFile(rel)) setStatus(t('That file is not on this board any more'));
  },
});

chat.init({
  state: () => state,
  status: setStatus,
  sessionsChanged: async () => { await refreshSessions(); renderProjectList(); },
  flushBoard: () => board.flush(),
  selected: () => board.selectedIds(),
  openSettings: (tab) => settings.open(tab),
  answered: () => { refreshModel(); scheduleSummary(); },
  // The part of the board you selected, as a picture: for a model that can see, or for the
  // image model that describes it to the main model.
  images: async () => {
    const m = models?.models.find((x) => x.id === models.default);
    if (!m?.vision && !models?.vision_model) return [];
    const img = await board.selectionImage();
    return img ? [img] : [];
  },
  started: async () => {
    islandWho = null;
    // Your own edits so far are a version of their own; the AI's changes get the next one.
    await commitNow();
    board.beginAiRun();
  },
  finished: () => {
    const changed = board.endAiRun();
    if (changed) {
      $('ai-undo').hidden = false;
      showAiIsland();
      clearTimeout(aiUndoTimer);
      aiUndoTimer = setTimeout(() => { $('ai-undo').hidden = true; showAiIsland(); }, 20_000);
      const steps = state.session?.messages.at(-1)?.edits ?? [];
      commitMessage = null;
      commitNow('ai', steps.length === 0 ? 'Edited the board' : steps.length === 1 ? steps[0] : `${steps[0]} (+${steps.length - 1} more)`);
    }
    $('ai-stop').hidden = true;
    showAiIsland();
    return changed;
  },
  stopBoard: () => board.stopAi(),
  canUndo: () => board.hasAiEdit(),
  showShapes: (names) => board.showByLabels(names),
  undo: () => undoAiEdit(),
});

// When a session goes quiet, the AI writes a short summary (shown on hover in the list)
// and, if the session still has its automatic title, a better one.
let summaryTimer = null;
function scheduleSummary() {
  clearTimeout(summaryTimer);
  const project = state.open?.project.id, session = state.session?.id;
  if (!project || !session) return;
  summaryTimer = setTimeout(async () => {
    if (chat.busy()) return;
    const s = await invoke('summarize_session', { project, session }).catch(() => null);
    if (!s) return;
    if (state.session?.id === s.id) state.session = s;
    await refreshSessions();
    render();
  }, window.__summaryMs ?? 45_000);
}

// ----- web links: paste a URL on the board -----
async function clipLink(url) {
  setStatus(t('Saving the link…'));
  try {
    const clip = await invoke('clip_link', { url });
    board.insertLinkCard(clip);
    await refreshFiles();
    setStatus(t('Saved “{title}” ({rel})', { title: clip.title, rel: clip.rel }));
  } catch (e) {
    setStatus(String(e));
  }
}

$('board-back').addEventListener('click', async () => {
  const id = state.back.pop();
  const rest = [...state.back];
  await switchBoard(id);
  state.back = rest;
  renderTopbar();
});
$('newboard-form').addEventListener('submit', createBoard);
$('newboard-close').addEventListener('click', closeNewBoard);
$('nb-cancel').addEventListener('click', closeNewBoard);
$('nb-name').addEventListener('input', () => delete $('nb-name').dataset.auto);

// What the AI may read: the board and mentioned files, or also every file in the project.
// A visible switch: "Board" (with the number of files you @mention) | "+ Files".
function renderScope() {
  const all = !!state.settings.ai_search;
  $('scope-board').setAttribute('aria-checked', String(!all));
  $('scope-all').setAttribute('aria-checked', String(all));
  $('scope-board').title = t('The AI reads the board and the files you @mention.');
  $('scope-all').title = t('The AI also searches all the project’s files.');
  const refs = ($('chat-input').value.match(/(^|\s)(@"[^"]+"|@[^\s"@]+)/g) ?? []).map((r) => r.trim());
  const n = new Set(refs.map((r) => mention.resolve(r.replace(/[.,;:!?)\]،؟]+$/, ''))?.rel).filter(Boolean)).size;
  $('scope-n').textContent = n ? ' · ' + t(n === 1 ? '1 file' : '{n} files', { n }) : '';
}
function setScope(all) {
  if (!!state.settings.ai_search === all) return;
  state.settings.ai_search = all;
  renderScope();
  saveSettings();
  setStatus(all ? t('The AI can search all project files') : t('The AI reads the board and mentioned files'));
}
$('scope-board').addEventListener('click', () => setScope(false));
$('scope-all').addEventListener('click', () => setScope(true));
$('chat-input').addEventListener('input', () => renderScope());

mention.init({
  files: () => state.files,
  onBoard: () => new Set(board.filesOnBoard()),
  open: (rel) => preview.open(rel),
});
mention.attach($('chat-input'), $('composer'));
// Voice input: speak, and the words appear in the message box.
$('send').before(micButton($('chat-input'), {
  status: setStatus,
  onMissing: () => { setStatus(t('Download a speech model first (Settings → AI model → Voice input)')); settings.open('ai', 'voice'); },
}));

// The AI's checked edits: animate them on the board, then tell Rust how they went.
listen('ai-edits', async (p) => {
  chat.editsArrived(p.request, p.calls);
  $('ai-stop').hidden = false;
  showAiIsland();
  // Running code needs your approval in the chat; everything else is drawn on the board.
  const runs = p.calls.filter((c) => c.op === 'run_code');
  let edits = p.calls.filter((c) => c.op !== 'run_code');
  // Settings → Answers → "Ask me before the AI changes the board": the plan first, then Apply or Skip.
  const skipped = [];
  if (edits.length && state.settings.ai_confirm_edits && !(await chat.askToApply(p.request, edits))) {
    for (const c of edits) skipped.push({ call: c.call, ok: false, error: 'The user chose not to make these changes. Ask what they would like instead; don’t try them again.' });
    edits = [];
  }
  const results = await board.applyEdits(edits, {
    speed: state.settings.ai_speed || 'normal',
    onStep: (call, st) => chat.stepState(p.request, call.call, st),
    fileInfo: async (rel) => (await invoke('file_info', { rels: [rel] }).catch(() => []))[0] ?? null,
    newBoard: (title, cellId) => expandShape({ id: cellId, label: title }, title, { ai: true }),
    writeCode: async (rel, code) => { const saved = await invoke('write_code_file', { rel, code }); refreshFiles(); return saved; },
  });
  results.push(...skipped);
  for (const call of runs) results.push(await chat.askToRun(p.request, call));
  await invoke('ai_edits_done', { request: p.request, results }).catch(() => {});
});

function undoAiEdit() {
  if (board.undoAi()) { setStatus(t('AI changes undone')); scheduleCommit('Undid the AI’s changes'); }
  $('ai-undo').hidden = true;
  showAiIsland();
  chat.render();
}

// ----- the model picker in the composer -----
let models = null;
async function refreshModel() {
  models = await invoke('ai_overview').catch(() => null);
  const m = models?.models.find((x) => x.id === models.default);
  $('model-name').textContent = m ? prettyModel(m.name) : t('No model');
  board.setAiName(m ? prettyModel(m.name) : 'AI');
  const dot = $('model-dot');
  dot.classList.toggle('ready', !!(m && models.engine_running));
  dot.classList.toggle('none', !m || !models.engine);
  $('model-pill').title = !m ? t('Choose an AI model') : !models.engine ? t('The AI engine is missing')
    : models.engine_running ? t('{name} is loaded and ready', { name: m.name }) : t('{name}: loads with your next question', { name: m.name });
  setModelState(!m ? '' : models.engine_running ? 'ready' : 'idle');
}
/** The model's state in words next to its name: ready, loading…, or nothing when not loaded. */
function setModelState(s) {
  $('model-state').textContent = { ready: t('ready'), loading: t('loading…'), looking: t('looking…') }[s] ?? '';
  $('model-state').dataset.state = s;
}
listen('ai-status', (p) => {
  if (p.state === 'loading' || p.state === 'looking') setModelState(p.state);
  else if (['thinking', 'editing', 'searching', 'reading', 'checking', 'web'].includes(p.state)) setModelState('ready');
});
async function modelMenu() {
  await refreshModel();
  const items = [{ head: t('AI model') }];
  for (const m of models?.models ?? []) {
    items.push({ label: prettyModel(m.name), hint: m.exists ? '' : t('missing'), checked: m.id === models.default, disabled: !m.exists,
      run: async () => { await run(() => invoke('model_set_default', { id: m.id })); refreshModel(); } });
  }
  if (!models?.models.length) items.push({ label: t('No model yet'), disabled: true, run() {} });
  items.push({ sep: true }, { label: t('Manage models…'), hint: '⌘,', run: () => settings.open('ai') });
  openMenu($('model-pill'), items, { align: 'start' });
}
const settingsHooks = {
  setLanguage: async (lang) => {
    state.settings.language = lang;
    await saveSettings();
    await leaveProject();
    setLanguage(lang);
    location.reload();
  },
};
dropdowns.init();
palette.init({
  items: paletteItems,
  ask: (q) => { showTab('chat'); if (q) chat.send(q); else $('chat-input').focus(); },
});
settings.init({
  status: setStatus,
  settings: () => state.settings,
  saveSettings,
  applyTheme,
  project: () => state.open && { id: state.open.project.id, name: state.open.project.name },
  deleteProject: () => { const p = state.projects.find((x) => x.id === state.open?.project.id); if (p) removeProject(p); },
  chooseFolder,
  hasProjects: () => state.projects.length > 0,
  modelsChanged: () => refreshModel(),
  setLanguage: (lang) => settingsHooks.setLanguage(lang),
  shortcuts: () => SHORTCUTS,
});
settings.wire();

$('insert').addEventListener('click', insertMenu);
$('show-projects').addEventListener('click', () => togglePanel('projects'));
$('show-chat').addEventListener('click', () => togglePanel('chat'));
$('undo').addEventListener('click', () => board.undo());
$('redo').addEventListener('click', () => board.redo());
$('zoom-in').addEventListener('click', () => board.zoomIn());
$('zoom-out').addEventListener('click', () => board.zoomOut());
$('zoom-pct').addEventListener('click', () => board.fitOrReset());
$('toggle-format').addEventListener('click', () => showTab(state.tab === 'format' ? 'chat' : 'format'));
for (const b of document.querySelectorAll('#tools [data-tool]')) {
  b.addEventListener('click', () => { board.tool(b.dataset.tool); setTool(b.dataset.tool === 'pen' ? 'pen' : 'select'); });
}
function setTool(name) {
  for (const b of document.querySelectorAll('#tools [data-tool="select"], #tools [data-tool="pen"]')) b.setAttribute('aria-pressed', String(b.dataset.tool === name));
}
$('model-pill').addEventListener('click', modelMenu);
$('open-history').addEventListener('click', () => state.boardId && showTab(state.tab === 'history' ? 'chat' : 'history'));
$('banner-reload').addEventListener('click', async () => { $('banner').hidden = true; await board.reloadFromDisk(); setStatus(t('Reloaded from disk')); });
$('banner-keep').addEventListener('click', async () => {
  $('banner').hidden = true;
  board.holdSaves(false);
  await board.saveScreen();
  await commitNow('you', `Kept my version of “${boardTitle()}”`);
  setStatus(t('Kept your version'));
});
function onEscape() {
  if (!$('setup').hidden) return;
  if (palette.isOpen()) { palette.close(); return; }
  if (!$('newboard').hidden) { closeNewBoard(); return; }
  if (settings.isOpen()) settings.close();
  else if (chat.busy()) chat.stop();
  else if (!$('preview').hidden && !document.activeElement?.classList.contains('note-editor')) preview.close();
}
document.addEventListener('keydown', (e) => { if (present.isOn()) { present.key(e); return; } if (e.key === 'Escape') onEscape(); }, true);
present.init({
  status: setStatus,
  before: async () => { closeMenu(); await preview.close(); await commitNow(); },
  after: () => { renderPanels(); board.fitOrReset(); },
});
$('present').addEventListener('click', () => present.start());
listen('files-changed', onFilesChanged);
listen('board-changed-outside', onBoardChangedOutside);
window.addEventListener('blur', () => { if (commitMessage) commitNow(); });

onDrop(async (paths, point) => {
  // Files dropped on an open board go on the board; a folder becomes a project.
  if (state.open && board.editor() && !$('stage').classList.contains('no-board')) {
    if (await putFilesOnBoard(paths, point)) return;
  }
  for (const p of paths) {
    await leaveProject();
    const opened = await invoke('add_project', { path: p }).catch(() => null);
    if (opened) { await showProject(opened); return; }
  }
  setStatus(t('Drop a folder to open it as a project'));
});

async function start() {
  state.settings = await invoke('get_settings');
  // The language is cached so every screen knows it from the first moment; a change reloads.
  if ((state.settings.language || 'en') !== language()) { setLanguage(state.settings.language); location.reload(); return; }
  translatePage();
  applyTheme();
  await refreshProjects();
  const opened = await run(() => invoke('startup'));
  if (opened) await showProject(opened);
  else render();
  await settings.maybeSetup();
  refreshModel();
  renderScope();
  // Settings → Board & app → "Check for updates at start" (on unless turned off).
  if (state.settings.check_updates !== false) {
    invoke('check_update').then((u) => { if (u?.newer) showUpdate(u); }).catch(() => {});
  }
}

const UPDATE_LATER = 'patoboard-update-later'; // { v, at }: the version put off, and when
const WEEK = 7 * 24 * 60 * 60 * 1000;

/** The "new version" notice over the board. "Later" puts that version off for a week. */
function showUpdate(u) {
  let put = null;
  try { put = JSON.parse(localStorage.getItem(UPDATE_LATER)); } catch { /* not put off */ }
  if (put?.v === u.latest && Date.now() - put.at < WEEK) return;
  const box = $('update-notice');
  const close = () => { box.hidden = true; };
  $('update-text').textContent = t('Patoboard {v} is available', { v: u.latest });
  $('update-get').onclick = () => {
    invoke('open_url', { url: u.url }).then(close).catch((e) => setStatus(String(e)));
  };
  $('update-later').onclick = () => {
    localStorage.setItem(UPDATE_LATER, JSON.stringify({ v: u.latest, at: Date.now() }));
    close();
  };
  box.hidden = false;
}
start();

// Small windows: the floating projects panel closes when you go back to the board, and the
// layout follows the window's width.
let wasNarrow = isNarrow();
window.addEventListener('resize', () => {
  if (isNarrow() !== wasNarrow) { wasNarrow = isNarrow(); projectsPeek = false; renderPanels(); }
});
$('stage').addEventListener('pointerdown', () => { if (isNarrow() && projectsPeek) { projectsPeek = false; renderPanels(); } }, true);

// Quitting (⌘Q or the menu bar icon): save the board, a note being edited and the history
// version first, then quit.
listen('save-and-quit', async () => {
  try { if (chat.busy()) chat.stop(); await leaveProject(); } catch { /* quit anyway */ }
  invoke('quit_now').catch(() => {});
});

// ----- MCP: an agent such as Claude Code reading and editing the board you see -----
// Rust asks (`mcp-request`); the answer goes back through `ai_edits_done`.
const mcpState = () => ({
  project: state.open ? { id: state.open.project.id, name: state.open.project.name, path: state.open.project.path } : null,
  board: state.boardId ? { id: state.boardId, title: boardTitle() } : null,
  boards: (state.open?.boards ?? []).map((b) => ({ id: b.id, title: b.title })),
});
let mcpBusy = Promise.resolve();
listen('mcp-request', (p) => {
  // One at a time, in order: an agent's edits build on each other.
  mcpBusy = mcpBusy.then(() => mcpHandle(p)).catch(() => {});
});
async function mcpHandle({ request, op, args }) {
  const reply = (v) => invoke('ai_edits_done', { request, results: v }).catch(() => {});
  try {
    if (op === 'state') return reply(mcpState());
    if (op === 'open_project') {
      if (!state.projects.some((x) => x.id === args.id)) return reply({ error: 'There is no project with that id (see get_state).' });
      if (state.open?.project.id !== args.id) { await openProject(args.id); await board.whenLoaded().catch(() => {}); }
      return reply(mcpState());
    }
    if (!state.open) return reply({ error: 'No project is open in Patoboard.' });
    if (op === 'open_board') {
      if (!state.open.boards.some((b) => b.id === args.id)) return reply({ error: 'There is no board with that id in the open project (see get_state).' });
      if (state.boardId !== args.id) { const loaded = board.whenLoaded(); await switchBoard(args.id); await loaded.catch(() => {}); }
      return reply(mcpState());
    }
    if (op === 'create_board') {
      const b = await invoke('create_board', { title: String(args.title).slice(0, 80), template: null });
      await refreshBoards();
      const loaded = board.whenLoaded();
      await switchBoard(b.id);
      await loaded.catch(() => {});
      return reply(mcpState());
    }
    if (op === 'read') return reply({ ...mcpState(), xml: board.boardXml() ?? '' });
    if (op === 'image') return reply({ png: await board.exportImage('png') });
    if (op === 'edits') {
      if (chat.busy()) return reply({ error: 'Patoboard’s own AI is editing this board; try again in a moment.' });
      if (!board.editor()) return reply({ error: 'The board is not ready yet.' });
      // Like the AI's edits: your edits so far are a version, the agent's are one undo step.
      await commitNow();
      board.beginAiRun();
      board.setAiName('Claude Code');
      islandWho = 'Claude Code';
      $('ai-stop').hidden = false;
      showAiIsland();
      let results = [];
      try {
        results = await board.applyEdits(args.calls, {
          speed: state.settings.ai_speed || 'normal',
          fileInfo: async (rel) => (await invoke('file_info', { rels: [rel] }).catch(() => []))[0] ?? null,
        });
      } finally {
        const changed = board.endAiRun();
        board.setAiName($('model-name').textContent);
        $('ai-stop').hidden = true;
        if (changed) {
          $('ai-undo').hidden = false;
          clearTimeout(aiUndoTimer);
          aiUndoTimer = setTimeout(() => { $('ai-undo').hidden = true; showAiIsland(); }, 20_000);
          commitMessage = null;
          await commitNow('ai', 'Claude Code: ' + (args.calls[0]?.step ?? 'edited the board'));
        }
        showAiIsland();
      }
      return reply({ results });
    }
    reply({ error: 'Unknown request' });
  } catch (err) {
    reply({ error: String(err) });
  }
}

// The panel's tabs show their names only when every name fits whole; otherwise icons (the
// names stay in the tooltips). Measured, so it works for any language and panel width.
{
  const tabs = document.querySelector('.chat-head .ptabs');
  if (tabs && 'ResizeObserver' in window) {
    const fit = () => {
      tabs.classList.remove('icons-only');
      const cut = [...tabs.querySelectorAll('button span')].some((sp) => sp.offsetWidth && sp.scrollWidth > sp.offsetWidth + 1)
        || tabs.scrollWidth > tabs.clientWidth + 1;
      tabs.classList.toggle('icons-only', cut);
    };
    new ResizeObserver(fit).observe(tabs.parentElement);
  }
}
