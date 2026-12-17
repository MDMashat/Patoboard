// ⌘K command menu: one search box to jump to any project, session, board or file, and to run
// any action. Works in English and Arabic (an item matches its label in either language).
import { el, icon } from './dom.js';
import { t } from './i18n.js';

let hooks = { items: () => [], ask() {} }; // items(): [{ group, label, en?, hint?, icon?, run }]

// The Patoboard duck ("duck" from Material Design Icons, Apache 2.0), filled, facing left like the app icon.
const DUCK = '<path style="fill:currentColor;stroke:none" fill-rule="evenodd" d="M8.5,5A1.5,1.5 0 0,0 7,6.5A1.5,1.5 0 0,0 8.5,8A1.5,1.5 0 0,0 10,6.5A1.5,1.5 0 0,0 8.5,5ZM10,2A5,5 0 0,1 15,7C15,8.7 14.15,10.2 12.86,11.1C14.44,11.25 16.22,11.61 18,12.5C21,14 22,12 22,12C22,12 21,21 15,21H9C9,21 4,21 4,16C4,13 7,12 6,10C2,10 2,6.5 2,6.5C3,7 4.24,7 5,6.65C5.19,4.05 7.36,2 10,2Z"></path>';
const RECENT_KEY = 'patoboard-palette-recent';
const recent = () => { try { return JSON.parse(localStorage.getItem(RECENT_KEY)) || []; } catch { return []; } };
function remember(it) {
  const key = (it.origGroup ?? it.group) + '\u0000' + (it.en ?? it.label);
  const list = [key, ...recent().filter((k) => k !== key)].slice(0, 5);
  localStorage.setItem(RECENT_KEY, JSON.stringify(list));
}
export function init(h) { hooks = { ...hooks, ...h }; }

let back = null;
let items = [];
let shown = [];
let active = 0;

export const isOpen = () => !!back && !back.hidden;

function score(item, q) {
  if (!q) return 1;
  const hay = [item.label, item.en, item.hint, item.group].filter(Boolean).join(' ').toLowerCase();
  const label = item.label.toLowerCase();
  // The English name counts like the label: in Arabic, "english" finds "Switch to English" first.
  const en = (item.en || '').toLowerCase();
  if (label.startsWith(q) || en.startsWith(q)) return 100;
  if (label.includes(q) || en.includes(q)) return 80;
  if (hay.includes(q)) return 60;
  // Every word of the query somewhere.
  const words = q.split(/\s+/).filter(Boolean);
  if (words.length > 1 && words.every((w) => hay.includes(w))) return 40;
  let i = 0;
  for (const c of label) if (c === q[i]) i++;
  return i === q.length ? 20 : 0;
}

export function open() {
  if (!back) build();
  items = hooks.items();
  back.hidden = false;
  const input = back.querySelector('input');
  input.value = '';
  input.placeholder = t('Search, or ask Pato…');
  filter('');
  input.focus();
}

export function close() { if (back) back.hidden = true; }

const SEARCH = '<circle cx="11" cy="11" r="6.5"></circle><path d="M16 16l4.5 4.5"></path>';
const key = (k) => el('kbd', {}, k);

function build() {
  const input = el('input', { class: 'palette-input', 'aria-label': t('Command menu'), autocomplete: 'off', spellcheck: 'false' });
  const list = el('div', { class: 'palette-list', role: 'listbox' });
  const head = el('div', { class: 'palette-head' },
    el('span', { class: 'palette-search' }, icon(SEARCH)), input,
    el('button', { type: 'button', class: 'palette-esc', title: t('Close'), onclick: () => close() }, 'esc'));
  const foot = el('div', { class: 'palette-foot' },
    el('span', {}, key('↑'), key('↓'), ' ', t('to move')),
    el('span', {}, key('↵'), ' ', t('to open')),
    el('span', { class: 'palette-foot-ask' }, el('span', { class: 'palette-duck' }, icon(DUCK)), t('Type a question to ask Pato')));
  const box = el('div', { class: 'palette glass', role: 'dialog', 'aria-modal': 'true' }, head, list, foot);
  back = el('div', { class: 'palette-back', hidden: true, onmousedown: (e) => { if (e.target === back) close(); } }, box);
  document.body.append(back);
  input.addEventListener('input', () => filter(input.value));
  input.addEventListener('keydown', (e) => {
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      active = (active + (e.key === 'ArrowDown' ? 1 : -1) + shown.length) % Math.max(1, shown.length);
      paint();
    } else if (e.key === 'Enter') {
      e.preventDefault();
      choose(shown[active]);
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      close();
    }
  });
}

function filter(q) {
  q = q.trim().toLowerCase();
  shown = items.map((it) => ({ it, s: score(it, q) })).filter((x) => x.s > 0)
    .sort((a, b) => b.s - a.s).slice(0, 40).map((x) => x.it);
  // Without a query: what you used recently, then the groups in their order.
  if (!q) {
    const byKey = new Map(items.map((it) => [it.group + '\u0000' + (it.en ?? it.label), it]));
    const rec = recent().map((k) => byKey.get(k)).filter(Boolean).map((it) => ({ ...it, origGroup: it.group, group: t('Recent') }));
    shown = [...rec, ...items].slice(0, 50);
  } else {
    // A question for the AI is always one Enter away.
    const raw = back.querySelector('input').value.trim();
    const askRow = { group: t('Ask'), label: t('Ask Pato: “{q}”', { q: raw }), icon: DUCK, ask: true, run: () => hooks.ask(raw) };
    shown = shown.length && score(shown[0], q) >= 80 ? [...shown, askRow] : [askRow, ...shown];
  }
  active = 0;
  paint();
}

function paint() {
  const list = back.querySelector('.palette-list');
  if (!shown.length) { list.replaceChildren(el('div', { class: 'palette-empty' }, t('No results'))); return; }
  const rows = [];
  let group = null;
  shown.forEach((it, i) => {
    if (it.group !== group) { group = it.group; rows.push(el('div', { class: 'palette-group' }, group)); }
    rows.push(el('button', { type: 'button', class: 'palette-item', role: 'option', 'aria-selected': String(i === active),
      onmousemove: () => { if (active !== i) { active = i; paint(); } },
      onclick: () => choose(it) },
    el('span', { class: 'palette-ic' + (it.ask ? ' ai' : '') }, it.icon ? icon(it.icon) : null),
    // <bdi>: an English name in the Arabic layout stays next to its icon, in its own direction.
    el('span', { class: 'palette-label' }, el('bdi', {}, it.label)),
    hintOf(it.hint)));
  });
  list.replaceChildren(...rows);
  list.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: 'nearest' });
}

/** A shortcut ("⇧⌘N") as key chips; any other hint ("on this board") as quiet text. */
function hintOf(hint) {
  if (!hint) return null;
  if (/^[⌘⇧⌥⌃]+.{1,3}$/.test(hint)) return el('span', { class: 'palette-keys' }, ...[...hint].map(key));
  return el('span', { class: 'palette-hint' }, hint);
}

function choose(it) {
  if (!it) return;
  close();
  if (!it.ask) remember(it);
  it.run();
}
