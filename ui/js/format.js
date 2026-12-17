// The Format tab of the AI panel: colours, text and lines of what is selected on the board,
// with Patoboard's own controls. "More options…" opens the full style panel of the board.
import * as board from './board.js';
import { el } from './dom.js';
import { t } from './i18n.js';

const $ = (id) => document.getElementById(id);
const view = $('view-format');
let hooks = { askAi() {} };
export function init(h) { hooks = { ...hooks, ...h }; }

// The same colours the AI uses: [fill, line].
const COLORS = [
  ['white', '#FFFFFF', '#1F1E1C'], ['yellow', '#FFF4C2', '#D6B400'], ['orange', '#FFE3C2', '#E0860B'],
  ['red', '#FFD9D6', '#D0393E'], ['pink', '#FFE0EF', '#D6458A'], ['purple', '#EBE3FF', '#7C5CD6'],
  ['blue', '#DDEBFF', '#3B7BD9'], ['green', '#DDF5E6', '#2F9E6B'], ['gray', '#EEEDEA', '#8E8A83'],
];
const TEXT = [['dark', '#1F1E1C'], ['gray', '#6B6A66'], ['red', '#D0393E'], ['orange', '#C25E1B'], ['blue', '#3B7BD9'], ['green', '#2F9E6B'], ['white', '#FFFFFF']];
const NAMES = {
  white: 'White', yellow: 'Yellow', orange: 'Orange', red: 'Red', pink: 'Pink', purple: 'Purple', blue: 'Blue',
  green: 'Green', gray: 'Gray', dark: 'Dark', none: 'None',
};

// A shape without a colour of its own shows the defaults (white fill, black line and text), and
// the editor's black (#000000) is the palette's black: so the swatch in use is always marked.
const norm = (c, fallback) => {
  let v = (c == null || c === '' || c === 'default' ? fallback : c).toLowerCase();
  // The editor's own defaults come as "light-dark(#ffffff, …)": the light colour is the one.
  const ld = /^light-dark\(\s*([^,]+),/.exec(v);
  if (ld) v = ld[1].trim();
  return v === '#000000' || v === 'black' ? '#1f1e1c' : v === 'white' ? '#ffffff' : v;
};
const same = (a, b, fallback = '') => norm(a, fallback) === norm(b, fallback);

function swatches(label, items, current, onPick, { none = false, fallback = '' } = {}) {
  const list = items.map(([name, color]) =>
    el('button', { class: 'swatch', style: `--c:${color}`, title: t(NAMES[name]), 'aria-label': t(NAMES[name]),
      'aria-pressed': String(same(current, color, fallback)), onclick: () => onPick(color) }));
  if (none) list.push(el('button', { class: 'swatch none', title: t('None'), 'aria-label': t('None'),
    'aria-pressed': String(current === 'none'), onclick: () => onPick('none') }));
  return el('div', { class: 'fmt-row' }, el('span', { class: 'fmt-label' }, t(label)), el('div', { class: 'swatches' }, ...list));
}

function toggle(label, on, onclick, content) {
  return el('button', { class: 'fmt-toggle', 'aria-pressed': String(on), title: t(label), 'aria-label': t(label), onclick }, content ?? t(label));
}

function seg(label, options, current, onPick) {
  return el('div', { class: 'fmt-row' }, el('span', { class: 'fmt-label' }, t(label)),
    el('div', { class: 'segmented small', role: 'radiogroup', 'aria-label': t(label) }, ...options.map(([v, text]) =>
      el('button', { role: 'radio', 'aria-checked': String(current === v), onclick: () => onPick(v) }, text))));
}

/** Draws the tab for the current selection. */
export function render() {
  if (view.hidden) return;
  const s = board.selectionStyle();
  if (!s) {
    view.replaceChildren(el('div', { class: 'fmt-empty' },
      el('strong', {}, t('Nothing selected')),
      el('p', { class: 'muted' }, t('Select shapes or arrows on the board to change their colours, text and lines.'))));
    return;
  }
  const redraw = () => queueMicrotask(render);
  const what = s.count === 1 ? (s.arrows ? t('1 arrow') : t('1 shape')) : t('{n} items', { n: s.count });
  const out = [el('div', { class: 'fmt-head' }, el('strong', {}, what),
    el('button', { class: 'ghost-btn small', onclick: () => hooks.askAi() }, t('Ask AI about this')))];

  if (s.shapes) {
    out.push(el('section', { class: 'fmt-sec' }, el('h4', {}, t('Shape')),
      swatches('Fill', COLORS.map(([n, f]) => [n, f]), s.fill, (c) => {
        board.setStyle('fillColor', c, { only: 'shapes' });
        // A coloured fill gets its matching line, like the AI's colours.
        const pair = COLORS.find(([, f]) => same(f, c));
        if (pair && pair[0] !== 'white') board.setStyle('strokeColor', pair[2], { only: 'shapes' });
        redraw();
      }, { none: true, fallback: '#FFFFFF' }),
      el('div', { class: 'fmt-row' }, el('span', { class: 'fmt-label' }, t('Corners')),
        el('div', { class: 'fmt-group' },
          toggle('Rounded', s.rounded, () => { board.setStyle('rounded', s.rounded ? 0 : 1, { only: 'shapes' }); redraw(); })))));
  }

  out.push(el('section', { class: 'fmt-sec' }, el('h4', {}, t('Line')),
    // The white fill's line is black: it is named so.
    swatches('Colour', COLORS.map(([n, , l]) => [n === 'white' ? 'dark' : n, l]), s.stroke, (c) => { board.setStyle('strokeColor', c); redraw(); }, { none: true, fallback: '#1F1E1C' }),
    seg('Width', [[1, '1'], [2, '2'], [4, '4']], s.width, (w) => { board.setStyle('strokeWidth', w); redraw(); }),
    el('div', { class: 'fmt-row' }, el('span', { class: 'fmt-label' }, t('Style')),
      el('div', { class: 'fmt-group' }, toggle('Dashed', s.dashed, () => { board.setStyle('dashed', s.dashed ? 0 : 1); redraw(); })))));

  const size = el('span', { class: 'fmt-num' }, String(s.fontSize));
  const setSize = (d) => { board.setStyle('fontSize', Math.max(6, Math.min(96, s.fontSize + d))); redraw(); };
  out.push(el('section', { class: 'fmt-sec' }, el('h4', {}, t('Text')),
    swatches('Colour', TEXT, s.font, (c) => { board.setStyle('fontColor', c); redraw(); }, { fallback: '#1F1E1C' }),
    el('div', { class: 'fmt-row' }, el('span', { class: 'fmt-label' }, t('Size')),
      el('div', { class: 'fmt-group' },
        el('button', { class: 'fmt-toggle', 'aria-label': t('Smaller'), title: t('Smaller'), onclick: () => setSize(-2) }, '−'),
        size,
        el('button', { class: 'fmt-toggle', 'aria-label': t('Larger'), title: t('Larger'), onclick: () => setSize(2) }, '+'))),
    el('div', { class: 'fmt-row' }, el('span', { class: 'fmt-label' }, t('Style')),
      el('div', { class: 'fmt-group' },
        toggle('Bold', s.bold, () => { board.toggleFontStyle(1); redraw(); }, el('b', {}, 'B')),
        toggle('Italic', s.italic, () => { board.toggleFontStyle(2); redraw(); }, el('i', {}, 'I')),
        toggle('Underline', s.underline, () => { board.toggleFontStyle(4); redraw(); }, el('u', {}, 'U')))),
    seg('Align', [['left', t('Left')], ['center', t('Center')], ['right', t('Right')]], s.align, (a) => { board.setStyle('align', a); redraw(); })));

  out.push(el('section', { class: 'fmt-sec' }, el('h4', {}, t('Arrange')),
    el('div', { class: 'fmt-group wide' },
      el('button', { class: 'ghost-btn small', onclick: () => board.arrange('front') }, t('Bring to front')),
      el('button', { class: 'ghost-btn small', onclick: () => board.arrange('back') }, t('Send to back')))));

  out.push(el('button', { class: 'link-btn fmt-more', onclick: () => board.setPanel('format', true) }, t('More options…')));
  view.replaceChildren(...out);
}
