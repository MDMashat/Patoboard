// The Project assets tab of the AI panel: every file placed on the project's boards,
// grouped by file format (PDF, PNG, MD…), with the boards each one is on.
import { invoke } from './api.js';
import * as board from './board.js';
import { el, icon, size } from './dom.js';
import { t } from './i18n.js';
import { references } from './chat.js';

const $ = (id) => document.getElementById(id);
const view = $('view-assets');
let hooks = { state: () => ({}), open() {}, locate() {}, addFiles() {} };
export function init(h) { hooks = { ...hooks, ...h }; }

// The same colours as the file chips in the chat and the projects panel (style.css, --kind-…).
const KIND_COLOR = {
  pdf: 'var(--kind-pdf)', image: 'var(--kind-image)', markdown: 'var(--kind-markdown)', text: 'var(--kind-text)', code: 'var(--kind-code)',
  audio: 'var(--kind-audio)', video: 'var(--kind-video)', other: 'var(--kind-other)',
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

const MONTHS = ['Jan.', 'Feb.', 'Mar.', 'Apr.', 'May', 'Jun.', 'Jul.', 'Aug.', 'Sep.', 'Oct.', 'Nov.', 'Dec.'];
/** IEEE authors: "A. Smith", "A. Smith and B. Jones", "A. Smith, B. Jones, and C. Lee"; over six: "A. Smith et al." */
function ieeeAuthors(a) {
  if (!a?.length) return '';
  if (a.length > 6) return `${a[0]} et al.`;
  if (a.length === 1) return a[0];
  if (a.length === 2) return `${a[0]} and ${a[1]}`;
  return `${a.slice(0, -1).join(', ')}, and ${a.at(-1)}`;
}

/** One reference in IEEE style, as pieces (titles and journals stay in their own direction).
 *  Article: A. Smith and B. Jones, “Title,” Journal, vol. 8, no. 2, pp. 1–9, 2016, doi: 10.x/y.
 *  Online:  “Title,” Wikipedia, The Free Encyclopedia. [Online]. Available: URL. [Accessed: Dec. 17, 2026]. */
function ieee(r) {
  const d = new Date(r.at || Date.now());
  const accessed = `${MONTHS[d.getMonth()]} ${d.getDate()}, ${d.getFullYear()}`;
  if (r.kind === 'article') {
    const who = ieeeAuthors(r.authors);
    const tail = [r.volume && `vol. ${r.volume}`, r.issue && `no. ${r.issue}`, r.pages && (/[-–]/.test(r.pages) ? `pp. ${r.pages.replace('-', '–')}` : `p. ${r.pages}`), r.year].filter(Boolean).join(', ');
    return [who ? `${who}, ` : '', el('bdi', {}, `“${r.title},”`), ' ', el('i', {}, r.venue || ''), tail ? `, ${tail}` : '',
      r.doi ? `, doi: ${r.doi}.` : '.'];
  }
  let host = r.url, title = r.title;
  try { host = new URL(r.url).hostname.replace(/^www\./, ''); } catch { /* as it is */ }
  const site = r.venue || (/wikipedia\.org$/.test(host) ? 'Wikipedia, The Free Encyclopedia' : host);
  return [el('bdi', {}, `“${title || host},”`), ' ', el('i', {}, site), '. [Online]. Available: ',
    el('span', { class: 'ref-url' }, r.url), `. [Accessed: ${accessed}].`];
}

let showRemoved = false;
/** The sources this board's conversation used, numbered as the AI cites them. A deleted one
 *  keeps its number (earlier answers cite it) and the AI doesn't use it again on this board. */
function referenceSection(session) {
  const refs = references(session).map((r, i) => ({ ...r, n: i + 1 }));
  const kept = refs.filter((r) => !r.removed), gone = refs.filter((r) => r.removed);
  if (!refs.length) return null;
  const st = hooks.state();
  const setRemoved = async (r, removed) => {
    const s = await invoke('set_ref_removed', { board: st.boardId, url: r.url, removed }).catch(() => null);
    if (s && st.session?.id === s.id) st.session = s;
    render();
  };
  const row = (r) => el('div', { class: 'ref-row' + (r.removed ? ' removed' : '') },
    el('button', { type: 'button', class: 'ref-item', title: t('Open in the browser'), onclick: () => invoke('open_url', { url: r.url }).catch(() => {}) },
      el('span', { class: 'ref-n' }, `[${r.n}]`),
      el('span', { dir: 'ltr' }, ...ieee(r))),
    r.removed
      ? el('button', { class: 'ghost-btn small', onclick: () => setRemoved(r, false) }, t('Restore'))
      : el('button', { class: 'icon-btn small ref-del', title: t('Delete: the AI won’t use this source on this board again'), 'aria-label': t('Delete reference'),
        onclick: () => setRemoved(r, true) }, icon(TRASH)));
  return el('section', { class: 'asset-group refs' },
    el('h4', {}, t('References'), el('span', { class: 'count' }, String(kept.length))),
    el('div', { class: 'ref-list' }, ...kept.map(row)),
    gone.length ? el('button', { class: 'link-btn small ref-toggle', onclick: () => { showRemoved = !showRemoved; render(); } },
      showRemoved ? t('Hide deleted ({n})', { n: gone.length }) : t('Show deleted ({n})', { n: gone.length })) : null,
    showRemoved ? el('div', { class: 'ref-list' }, ...gone.map(row)) : null);
}
const TRASH = '<path d="M4 7h16M10 11v6M14 11v6M6 7l1 13h10l1-13M9 7V4h6v3"></path>';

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
  const refs = referenceSection(st.session);
  if (!onBoards.size) {
    view.replaceChildren(head, el('div', { class: 'asset-list' }, el('div', { class: 'fmt-empty' },
      el('strong', {}, t('No files on your boards yet')),
      el('p', { class: 'muted' }, t('Drop files on a board, or use Insert → Files. They are listed here by format.'))), refs));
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
  view.replaceChildren(head, el('div', { class: 'asset-list' }, ...sections, refs));
}
