// The Project assets tab of the AI panel: every file placed on the project's boards,
// grouped by file format (PDF, PNG, MD…), with the boards each one is on.
import { invoke } from './api.js';
import * as board from './board.js';
import { el, icon, size } from './dom.js';
import { t } from './i18n.js';

const $ = (id) => document.getElementById(id);
const view = $('view-assets');
let hooks = { state: () => ({}), open() {}, locate() {}, addFiles() {} };
export function init(h) { hooks = { ...hooks, ...h }; }

const KIND_COLOR = {
  pdf: '#E5484D', image: '#1F8A70', markdown: '#3F3E3B', text: '#6B6A66', code: '#C25E1B',
  audio: '#8E4EC6', video: '#0091FF', other: '#8A8984',
};
const ADD = '<path d="M12 5v14M5 12h14"></path>';
const LOCATE = '<circle cx="12" cy="12" r="7"></circle><circle cx="12" cy="12" r="2"></circle><path d="M12 2v3M12 19v3M2 12h3M19 12h3"></path>';

/** The files on a board's XML. */
function filesIn(xml) {
  if (!xml) return [];
  const doc = new DOMParser().parseFromString(xml, 'application/xml');
  const out = new Set();
  for (const n of doc.querySelectorAll('[patoboard-file]')) out.add(n.getAttribute('patoboard-file'));
  return [...out];
}

const extOf = (rel) => { const m = /\.([^./]+)$/.exec(rel); return m ? m[1].toLowerCase() : ''; };

let drawing = 0;
/** Draws the tab: reads every board of the open project. */
export async function render() {
  if (view.hidden) return;
  const st = hooks.state();
  if (!st.open) { view.replaceChildren(); return; }
  const mine = ++drawing;
  const onBoards = new Map(); // rel -> [{ id, title }]
  for (const b of st.open.boards) {
    const xml = b.id === st.boardId ? board.boardXml() : await invoke('load_board', { board: b.id }).catch(() => null);
    for (const rel of filesIn(xml)) {
      if (!onBoards.has(rel)) onBoards.set(rel, []);
      onBoards.get(rel).push(b);
    }
  }
  if (mine !== drawing || view.hidden) return;

  const known = new Map((st.files ?? []).map((f) => [f.rel, f]));
  const groups = new Map(); // EXT -> rows
  for (const [rel, boards] of onBoards) {
    const f = known.get(rel);
    const ext = extOf(rel);
    const key = ext ? ext.toUpperCase() : t('Other');
    if (!groups.has(key)) groups.set(key, []);
    groups.get(key).push({ rel, boards, f, ext });
  }
  const head = el('div', { class: 'pview-head' },
    el('strong', {}, t('Project assets')),
    el('span', { class: 'muted small' }, onBoards.size === 1 ? t('1 file on your boards') : onBoards.size ? t('{n} files on your boards', { n: onBoards.size }) : ''),
    el('span', { class: 'spacer' }),
    el('button', { class: 'icon-btn small', title: t('Put files on the board…'), 'aria-label': t('Put files on the board…'), onclick: () => hooks.addFiles() }, icon(ADD)));
  if (!onBoards.size) {
    view.replaceChildren(head, el('div', { class: 'fmt-empty' },
      el('strong', {}, t('No files on your boards yet')),
      el('p', { class: 'muted' }, t('Drop files on a board, or use Insert → Files. They are listed here by format.'))));
    return;
  }
  const sorted = [...groups.entries()].sort((a, b) => b[1].length - a[1].length || a[0].localeCompare(b[0]));
  const sections = sorted.map(([key, rows]) => {
    rows.sort((a, b) => a.rel.localeCompare(b.rel));
    return el('section', { class: 'asset-group' },
      el('h4', {}, key, el('span', { class: 'count' }, String(rows.length))),
      ...rows.map(({ rel, boards, f, ext }) => {
        const name = rel.split('/').pop();
        const folder = rel.includes('/') ? rel.slice(0, rel.lastIndexOf('/')) : '';
        const where = boards.map((b) => b.title).join(', ');
        const missing = !f;
        return el('div', { class: 'asset-row' + (missing ? ' missing' : '') },
          el('button', { class: 'asset-main', title: rel, onclick: () => (missing ? null : hooks.open(rel)) },
            el('span', { class: 'asset-ic', style: `--c:${KIND_COLOR[f?.kind] ?? KIND_COLOR.other}` }, (ext || '?').slice(0, 4).toUpperCase()),
            el('span', { class: 'asset-text' },
              el('span', { class: 'asset-name' }, name),
              el('span', { class: 'muted small' }, [folder, t('on {boards}', { boards: where }), f ? size(f.size) : t('Missing')].filter(Boolean).join(' · ')))),
          el('button', { class: 'icon-btn small', title: t('Show on the board'), 'aria-label': t('Show on the board'),
            onclick: () => hooks.locate(rel, boards.find((b) => b.id === st.boardId)?.id ?? boards[0].id) }, icon(LOCATE)));
      }));
  });
  view.replaceChildren(head, el('div', { class: 'asset-list' }, ...sections));
}
