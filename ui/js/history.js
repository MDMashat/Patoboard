// The History tab of the AI panel: versions saved in the project's hidden git repo, what each
// one changed compared with now, and "Restore this version" / "Copy as a new board".
import { invoke } from './api.js';
import { t } from './i18n.js';

const $ = (id) => document.getElementById(id);
const back = $('view-history');
const list = $('versions');
const detail = $('version-detail');

let ctx = null; // { board, title, nowXml }
let hooks = { restored() {}, copied() {}, status() {}, beforeOpen: async () => {}, done() {} };

export function init(h) { hooks = { ...hooks, ...h }; }

const WHO = { you: t('You'), ai: 'AI', outside: t('Outside the app'), restore: 'Restore' };

export function when(ms) {
  const d = new Date(ms);
  const now = new Date();
  const time = d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
  const day = (x) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const diff = Math.round((day(now) - day(d)) / 86400000);
  if (diff === 0) return t('Today {time}', { time });
  if (diff === 1) return t('Yesterday {time}', { time });
  return d.toLocaleDateString([], { month: 'short', day: 'numeric', year: d.getFullYear() === now.getFullYear() ? undefined : 'numeric' }) + ', ' + time;
}

/** Shape labels and arrow count of a board's XML. */
export function summarize(xml) {
  const doc = new DOMParser().parseFromString(xml || '<mxfile/>', 'application/xml');
  const labels = [];
  let arrows = 0;
  for (const cell of doc.getElementsByTagName('mxCell')) {
    if (cell.getAttribute('edge') === '1') { arrows++; continue; }
    if (cell.getAttribute('vertex') !== '1') continue;
    const holder = cell.parentElement && cell.parentElement.tagName !== 'root' ? cell.parentElement : cell;
    const raw = holder.getAttribute('label') ?? holder.getAttribute('value') ?? '';
    const text = new DOMParser().parseFromString(raw, 'text/html').body.textContent.trim();
    labels.push(text || '(shape without text)');
  }
  return { labels, arrows };
}

function changes(then, now) {
  const count = (arr) => arr.reduce((m, l) => m.set(l, (m.get(l) || 0) + 1), new Map());
  const a = count(then.labels), b = count(now.labels);
  const onlyThen = [], onlyNow = [];
  for (const [l, n] of a) for (let i = 0; i < n - (b.get(l) || 0); i++) onlyThen.push(l);
  for (const [l, n] of b) for (let i = 0; i < n - (a.get(l) || 0); i++) onlyNow.push(l);
  return { onlyThen, onlyNow };
}

const el = (tag, cls, text) => { const n = document.createElement(tag); if (cls) n.className = cls; if (text != null) n.textContent = text; return n; };

export async function open(board, title) {
  await hooks.beforeOpen();
  let versions, nowXml;
  try {
    versions = await invoke('history_log', { board });
    nowXml = await invoke('load_board', { board });
  } catch (err) {
    hooks.status(String(err));
    return;
  }
  ctx = { board, title, nowXml };
  $('history-board').textContent = '· ' + title;
  if (!versions.length) {
    list.replaceChildren();
    detail.replaceChildren(el('p', 'preview-msg', t('No versions yet. Patoboard saves one when you pause editing, after each AI edit, and when the board changes outside the app.')));
    return;
  }
  list.replaceChildren(...versions.map((v, i) => {
    const li = el('li');
    const b = el('button');
    b.append(el('span', 'when', i === 0 ? t('Latest · {when}', { when: when(v.time) }) : when(v.time)));
    const what = el('span', 'what');
    what.append(el('span', 'dot ' + v.who), document.createTextNode(`${WHO[v.who] || v.who} · ${v.message}`));
    b.append(what);
    b.addEventListener('click', () => select(v, b));
    li.append(b);
    return li;
  }));
  select(versions[0], list.querySelector('button'));
}

async function select(v, button) {
  for (const b of list.querySelectorAll('button')) b.setAttribute('aria-current', String(b === button));
  let xml;
  try {
    xml = await invoke('board_at', { version: v.id, board: ctx.board });
  } catch (err) {
    detail.replaceChildren(el('p', 'preview-msg', String(err)));
    return;
  }
  const then = summarize(xml), now = summarize(ctx.nowXml);
  const { onlyThen, onlyNow } = changes(then, now);
  const same = xml === ctx.nowXml;
  const out = [el('h3', null, when(v.time) + ' · ' + (WHO[v.who] || v.who)), el('p', null, v.message)];
  out.push(el('p', null, t('{shapes} shapes and {arrows} arrows in this version.', { shapes: then.labels.length, arrows: then.arrows })));
  if (same) {
    out.push(el('p', null, t('This is how the board looks now.')));
  } else if (!onlyThen.length && !onlyNow.length) {
    out.push(el('p', null, t('Same shapes as now; positions, styles or arrows differ.')));
  } else {
    // Said from the point of view of restoring: what would come back, what would go.
    const section = (title, items, cls) => {
      if (!items.length) return;
      const ul = el('ul', 'change-list');
      for (const l of items) ul.append(el('li', cls, l));
      out.push(el('p', null, title), ul);
    };
    section(t('Restoring brings back:'), onlyThen, 'added');
    section(t('Restoring removes (added since):'), onlyNow, 'removed');
  }
  const actions = el('div', 'detail-actions');
  const restore = el('button', 'primary', t('Restore this version'));
  restore.disabled = same;
  restore.addEventListener('click', async () => {
    try {
      const restored = await invoke('restore_board', { version: v.id, board: ctx.board, label: when(v.time) });
      close();
      hooks.restored(restored, when(v.time));
    } catch (err) { hooks.status(String(err)); }
  });
  const copy = el('button', 'ghost-btn', t('Copy as a new board'));
  copy.addEventListener('click', async () => {
    try {
      const info = await invoke('copy_board_version', { version: v.id, board: ctx.board, title: `${ctx.title} (${when(v.time)})` });
      close();
      hooks.copied(info);
    } catch (err) { hooks.status(String(err)); }
  });
  actions.append(restore, copy);
  out.push(actions);
  detail.replaceChildren(...out);
}

/** After restoring or copying: the tab shows the history again, with the new version. */
function close() { const c = ctx; ctx = null; hooks.done(c); }
export function isOpen() { return !back.hidden; }
