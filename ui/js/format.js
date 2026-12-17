// The Format tab of the AI panel: every style and text option for what is selected on the
// board, in one place with Patoboard's own controls (the editor's own style panel is not used).
import * as board from './board.js';
import { el, icon } from './dom.js';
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

function swatches(label, items, current, onPick, { none = false, fallback = '', custom = true } = {}) {
  const list = items.map(([name, color]) =>
    el('button', { class: 'swatch', style: `--c:${color}`, title: t(NAMES[name]), 'aria-label': t(NAMES[name]),
      'aria-pressed': String(same(current, color, fallback)), onclick: () => onPick(color) }));
  if (none) list.push(el('button', { class: 'swatch none', title: t('None'), 'aria-label': t('None'),
    'aria-pressed': String(current === 'none'), onclick: () => onPick('none') }));
  if (custom) {
    // Any other colour: the system colour picker, starting from the colour in use.
    const isOther = current && current !== 'none' && !items.some(([, c]) => same(current, c, fallback));
    const cur = norm(current, fallback || '#ffffff');
    const input = el('input', { type: 'color', value: /^#[0-9a-f]{6}$/.test(cur) ? cur : '#3b7bd9', 'aria-label': t('Other colour…'),
      onchange: (e) => onPick(e.target.value.toUpperCase()) });
    list.push(el('label', { class: 'swatch custom', title: t('Other colour…'), 'aria-pressed': String(!!isOther),
      style: isOther ? `--c:${current}` : null }, input));
  }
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

// Sections that fold remember whether they are open.
const OPEN_KEY = 'patoboard-format-open';
const openSecs = (() => { try { return JSON.parse(localStorage.getItem(OPEN_KEY)) || {}; } catch { return {}; } })();
function section(id, title, children, { fold = false, open = true } = {}) {
  if (!fold) return el('section', { class: 'fmt-sec' }, el('h4', {}, t(title)), ...children);
  const d = el('details', { class: 'fmt-sec fmt-fold', open: (openSecs[id] ?? open) || null },
    el('summary', {}, el('h4', {}, t(title))), ...children);
  d.addEventListener('toggle', () => { openSecs[id] = d.open; try { localStorage.setItem(OPEN_KEY, JSON.stringify(openSecs)); } catch { /* private */ } });
  return d;
}
const row = (label, ...content) => el('div', { class: 'fmt-row' }, el('span', { class: 'fmt-label' }, t(label)), ...content);
const group = (...c) => el('div', { class: 'fmt-group' }, ...c);

function dropdown(label, options, value, onPick, extra = {}) {
  const s = el('select', { 'aria-label': t(label), class: 'fmt-select', ...extra },
    ...options.map(([v, text]) => el('option', { value: v }, text)));
  s.value = value;
  if (s.selectedIndex < 0) s.selectedIndex = 0;
  s.addEventListener('change', () => onPick(s.value));
  return row(label, s);
}

function stepper(label, value, { min = 0, max = 100, step = 1, onPick }) {
  const v = Number(value);
  const set = (n) => onPick(Math.max(min, Math.min(max, Math.round(n * 10) / 10)));
  const input = el('input', { type: 'number', class: 'fmt-input', min, max, step, value: String(v), 'aria-label': t(label),
    onchange: (e) => { const n = Number(e.target.value); if (Number.isFinite(n)) set(n); } });
  return row(label, group(
    el('button', { class: 'fmt-toggle', 'aria-label': t('Less'), title: t('Less'), onclick: () => set(v - step) }, '−'),
    input,
    el('button', { class: 'fmt-toggle', 'aria-label': t('More'), title: t('More'), onclick: () => set(v + step) }, '+')));
}

function slider(label, value, onPick) {
  const out = el('span', { class: 'fmt-num' }, `${value}%`);
  const input = el('input', { type: 'range', class: 'fmt-range', min: 0, max: 100, step: 5, value: String(value), 'aria-label': t(label),
    style: `--pct:${value}%`,
    oninput: (e) => { out.textContent = `${e.target.value}%`; e.target.style.setProperty('--pct', `${e.target.value}%`); },
    onchange: (e) => onPick(Number(e.target.value)) });
  return row(label, group(input, out));
}

const on = (v) => v === 1 || v === '1' || v === true;
const FONTS = ['Helvetica', 'Arial', 'Verdana', 'Tahoma', 'Trebuchet MS', 'Georgia', 'Times New Roman', 'Garamond', 'Courier New', 'Lucida Console', 'Comic Sans MS'];
// Arrow ends: [value, label], value "kind:filled".
const ENDS = () => [
  ['none:0', t('None')], ['classic:1', t('Arrow')], ['classicThin:1', t('Thin arrow')], ['open:0', t('Open arrow')],
  ['block:1', t('Block')], ['block:0', t('Block outline')], ['oval:1', t('Dot')], ['oval:0', t('Circle')],
  ['diamond:1', t('Diamond')], ['diamond:0', t('Diamond outline')], ['box:0', t('Box')], ['dash:0', t('Dash')], ['cross:0', t('Cross')],
  ['ERone:0', t('One (ER)')], ['ERmandOne:0', t('Exactly one (ER)')], ['ERmany:0', t('Many (ER)')],
  ['ERoneToMany:0', t('One or many (ER)')], ['ERzeroToOne:0', t('Zero or one (ER)')], ['ERzeroToMany:0', t('Zero or many (ER)')],
];
const endValue = (kind, fill) => {
  const k = !kind || kind === 'none' ? 'none' : kind;
  const filled = fill == null ? 1 : Number(fill);
  const list = ENDS().map(([v]) => v);
  return list.find((v) => v === `${k}:${filled}`) || list.find((v) => v.startsWith(k + ':')) || 'none:0';
};
// The nine places for a label, as the editor sets them.
const POSITIONS = {
  topLeft: ['left', 'top', 'right', 'bottom'], top: ['center', 'top', 'center', 'bottom'], topRight: ['right', 'top', 'left', 'bottom'],
  left: ['left', 'middle', 'right', 'middle'], center: ['center', 'middle', null, null], right: ['right', 'middle', 'left', 'middle'],
  bottomLeft: ['left', 'bottom', 'right', 'top'], bottom: ['center', 'bottom', 'center', 'top'], bottomRight: ['right', 'bottom', 'left', 'top'],
};
const positionOf = (st) => {
  const lp = st.labelPosition || 'center', vlp = st.verticalLabelPosition || 'middle';
  return Object.keys(POSITIONS).find((k) => POSITIONS[k][0] === lp && POSITIONS[k][1] === vlp) || 'center';
};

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
  // Redrawn after every change: the same selection keeps its place in the tab.
  const key = board.selectedIds().join(',');
  const scroll = key === lastKey ? view.scrollTop : 0;
  lastKey = key;
  const redraw = () => queueMicrotask(render);
  const set = (values, opts) => { board.setStyles(values, opts); redraw(); };
  const st = s.style, sh = s.shapeStyle, ar = s.arrowStyle;
  const what = s.count === 1 ? (s.arrows ? t('1 arrow') : t('1 shape')) : t('{n} items', { n: s.count });
  const out = [el('div', { class: 'fmt-head' }, el('strong', {}, what),
    el('button', { class: 'ghost-btn small', onclick: () => hooks.askAi() }, t('Ask AI about this')))];

  // ---- Shape ----
  if (s.shapes) {
    const grad = sh.gradientColor && sh.gradientColor !== 'none' ? (sh.gradientDirection || 'south') : 'none';
    out.push(section('shape', 'Shape', [
      swatches('Fill', COLORS.map(([n, f]) => [n, f]), s.fill, (c) => {
        const values = { fillColor: c };
        // A coloured fill gets its matching line, like the AI's colours.
        const pair = COLORS.find(([, f]) => same(f, c));
        if (pair && pair[0] !== 'white') values.strokeColor = pair[2];
        set(values, { only: 'shapes' });
      }, { none: true, fallback: '#FFFFFF' }),
      dropdown('Pattern', [['auto', t('Solid')], ['hatch', t('Hatch')], ['dots', t('Dots')], ['cross-hatch', t('Cross hatch')],
        ['dashed', t('Dashed')], ['zigzag-line', t('Zigzag')]], sh.fillStyle || 'auto',
      (v) => set(v === 'auto' ? { fillStyle: null } : { fillStyle: v, ...(on(sh.sketch) ? {} : { sketch: 1, curveFitting: 1, jiggle: 2 }) }, { only: 'shapes' })),
      dropdown('Gradient', [['none', t('None')], ['south', t('Downwards')], ['north', t('Upwards')], ['east', t('To the right')],
        ['west', t('To the left')], ['radial', t('From the centre')]], grad,
      (v) => {
        // A new gradient fades to white, or to light blue on a white shape, so it shows.
        const white = !s.fill || same(s.fill, '#FFFFFF', '#FFFFFF') || s.fill === 'none';
        set(v === 'none' ? { gradientColor: 'none' } : { gradientColor: grad === 'none' ? (white ? '#DDEBFF' : '#FFFFFF') : sh.gradientColor, gradientDirection: v }, { only: 'shapes' });
      }),
      grad !== 'none' && swatches('To', COLORS.map(([n, f]) => [n, f]), sh.gradientColor, (c) => set({ gradientColor: c }, { only: 'shapes' }), { fallback: '#FFFFFF' }),
      seg('Corners', [['sharp', t('Sharp')], ['rounded', t('Rounded')]], s.rounded ? 'rounded' : 'sharp',
        (v) => set({ rounded: v === 'rounded' ? 1 : 0 }, { only: 'shapes' })),
    ].filter(Boolean)));
  }

  // ---- Line, or Arrow when only arrows are selected ----
  const dash = !on(st.dashed) ? 'solid' : String(st.dashPattern || '').startsWith('1 ') ? 'dotted' : 'dashed';
  const lineRows = [
    // The white fill's line is black: it is named so.
    swatches('Colour', COLORS.map(([n, , l]) => [n === 'white' ? 'dark' : n, l]), s.stroke, (c) => set({ strokeColor: c }), { none: true, fallback: '#1F1E1C' }),
    stepper('Width', s.width, { min: 0, max: 20, step: 1, onPick: (w) => set({ strokeWidth: w }) }),
    seg('Pattern', [['solid', t('Solid')], ['dashed', t('Dashed')], ['dotted', t('Dotted')]], dash,
      (v) => set(v === 'solid' ? { dashed: 0, dashPattern: null } : v === 'dashed' ? { dashed: 1, dashPattern: null } : { dashed: 1, dashPattern: '1 4' })),
  ];
  if (s.arrows) {
    const path = ar.edgeStyle === 'orthogonalEdgeStyle' && on(ar.curved) ? 'curved' : (ar.edgeStyle || 'none');
    lineRows.push(
      dropdown('Path', [['none', t('Straight')], ['orthogonalEdgeStyle', t('Right angles')], ['elbowEdgeStyle', t('One bend')],
        ['curved', t('Curved')], ['entityRelationEdgeStyle', t('Entity relation')], ['isometricEdgeStyle', t('Isometric')]], path,
      (v) => set(v === 'curved' ? { edgeStyle: 'orthogonalEdgeStyle', curved: 1, rounded: 0 } : { edgeStyle: v === 'none' ? null : v, curved: 0 }, { only: 'arrows' })),
      path !== 'curved' && seg('Corners', [['sharp', t('Sharp')], ['rounded', t('Rounded')]], on(ar.rounded) ? 'rounded' : 'sharp',
        (v) => set({ rounded: v === 'rounded' ? 1 : 0 }, { only: 'arrows' })),
      dropdown('Begins with', ENDS(), endValue(ar.startArrow, ar.startFill), (v) => { const [k, f] = v.split(':'); set({ startArrow: k, startFill: Number(f) }, { only: 'arrows' }); }),
      dropdown('Ends with', ENDS(), endValue(ar.endArrow ?? 'classic', ar.endFill), (v) => { const [k, f] = v.split(':'); set({ endArrow: k, endFill: Number(f) }, { only: 'arrows' }); }),
      stepper('Ends size', Number(ar.endSize ?? 6), { min: 1, max: 30, step: 1, onPick: (n) => set({ startSize: n, endSize: n }, { only: 'arrows' }) }),
      dropdown('Crossings', [['none', t('Cross over')], ['arc', t('Arc')], ['gap', t('Gap')], ['sharp', t('Sharp')], ['line', t('Line')]],
        ar.jumpStyle || 'none', (v) => set({ jumpStyle: v === 'none' ? null : v }, { only: 'arrows' })),
    );
  }
  out.push(section('line', s.shapes ? 'Line' : 'Arrow', lineRows.filter(Boolean)));

  // ---- Text ----
  const fontStyle = Number(st.fontStyle || 0);
  const family = String(st.fontFamily || 'Helvetica').split(',')[0].replace(/["']/g, '').trim();
  const fonts = FONTS.includes(family) ? FONTS : [family, ...FONTS];
  out.push(section('text', 'Text', [
    dropdown('Font', fonts.map((f) => [f, f]), family, (v) => set({ fontFamily: v }), { 'data-preview': 'font' }),
    stepper('Size', s.fontSize, { min: 6, max: 96, step: 1, onPick: (n) => set({ fontSize: n }) }),
    swatches('Colour', TEXT, s.font, (c) => set({ fontColor: c }), { fallback: '#1F1E1C' }),
    row('Style', group(
      toggle('Bold', s.bold, () => { board.toggleFontStyle(1); redraw(); }, el('b', {}, 'B')),
      toggle('Italic', s.italic, () => { board.toggleFontStyle(2); redraw(); }, el('i', {}, 'I')),
      toggle('Underline', s.underline, () => { board.toggleFontStyle(4); redraw(); }, el('u', {}, 'U')),
      toggle('Strikethrough', !!(fontStyle & 8), () => { board.toggleFontStyle(8); redraw(); }, el('s', {}, 'S')))),
    row('Align', group(...[['left', 'Left', 'M4 6h16M4 10h10M4 14h16M4 18h10'], ['center', 'Center', 'M4 6h16M7 10h10M4 14h16M7 18h10'],
      ['right', 'Right', 'M4 6h16M10 10h10M4 14h16M10 18h10'], ['justify', 'Justify', 'M4 6h16M4 10h16M4 14h16M4 18h16']]
      .map(([v, label, d]) => toggle(label, s.align === v, () => set({ align: v }), icon(`<path d="${d}"></path>`))))),
    seg('Vertical', [['top', t('Top')], ['middle', t('Middle')], ['bottom', t('Bottom')]], st.verticalAlign || 'middle', (a) => set({ verticalAlign: a })),
  ]));

  // ---- Text layout (folds) ----
  out.push(section('layout', 'Text layout', [
    dropdown('Position', [['topLeft', t('Top left')], ['top', t('Top')], ['topRight', t('Top right')], ['left', t('Left')], ['center', t('Centre')],
      ['right', t('Right')], ['bottomLeft', t('Bottom left')], ['bottom', t('Bottom')], ['bottomRight', t('Bottom right')]], positionOf(st),
    (v) => { const [lp, vlp, al, va] = POSITIONS[v]; set({ labelPosition: lp, verticalLabelPosition: vlp, align: al ?? 'center', verticalAlign: va ?? 'middle' }); }),
    dropdown('Direction', [['', t('Automatic')], ['ltr', t('Left to right')], ['rtl', t('Right to left')],
      ['vertical-lr', t('Vertical, left to right')], ['vertical-rl', t('Vertical, right to left')]], st.textDirection === 'auto' ? '' : (st.textDirection || ''),
    (v) => set({ textDirection: v || null })),
    swatches('Background', COLORS.map(([n, f]) => [n, f]), st.labelBackgroundColor || 'none', (c) => set({ labelBackgroundColor: c === 'none' ? null : c }), { none: true }),
    swatches('Border', COLORS.map(([n, , l]) => [n === 'white' ? 'dark' : n, l]), st.labelBorderColor || 'none', (c) => set({ labelBorderColor: c === 'none' ? null : c }), { none: true }),
    row('Options', group(
      toggle('Wrap text', st.whiteSpace === 'wrap', () => set({ whiteSpace: st.whiteSpace === 'wrap' ? null : 'wrap' })),
      toggle('Text shadow', on(st.textShadow), () => set({ textShadow: on(st.textShadow) ? null : 1 })))),
    slider('Opacity', Number(st.textOpacity ?? 100), (n) => set({ textOpacity: n })),
    stepper('Spacing', Number(st.spacing ?? 2), { min: 0, max: 60, step: 2, onPick: (n) => set({ spacing: n }) }),
    el('div', { class: 'fmt-group wide' },
      el('button', { class: 'ghost-btn small', onclick: () => board.styleCommand('copyTextStyle') }, t('Copy text style')),
      el('button', { class: 'ghost-btn small', onclick: () => { board.styleCommand('pasteTextStyle'); redraw(); } }, t('Paste text style')),
      el('button', { class: 'ghost-btn small', onclick: () => { board.styleCommand('removeFormat'); redraw(); } }, t('Clear formatting'))),
  ], { fold: true, open: false }));

  // ---- Effects (folds) ----
  out.push(section('effects', 'Effects', [
    slider('Opacity', Number(st.opacity ?? 100), (n) => set({ opacity: n })),
    row('Effects', group(
      toggle('Shadow', on(st.shadow), () => set({ shadow: on(st.shadow) ? 0 : 1 })),
      toggle('Hand-drawn', on(st.sketch), () => set(on(st.sketch) ? { sketch: 0 } : { sketch: 1, curveFitting: 1, jiggle: 2 })),
      s.shapes ? toggle('Glass', on(sh.glass), () => set({ glass: on(sh.glass) ? 0 : 1 }, { only: 'shapes' })) : null)),
  ], { fold: true, open: false }));

  // ---- Style tools (folds) ----
  out.push(section('tools', 'Style tools', [
    el('div', { class: 'fmt-group wide' },
      el('button', { class: 'ghost-btn small', onclick: () => board.styleCommand('copyStyle') }, t('Copy style')),
      el('button', { class: 'ghost-btn small', onclick: () => { board.styleCommand('pasteStyle'); redraw(); } }, t('Paste style')),
      el('button', { class: 'ghost-btn small', title: t('New shapes and arrows start with this style'), onclick: () => board.styleCommand('setAsDefaultStyle') }, t('Use for new shapes')),
      el('button', { class: 'ghost-btn small', onclick: () => board.styleCommand('editStyle') }, t('Edit style as text…'))),
  ], { fold: true, open: false }));

  out.push(section('arrange', 'Arrange', [
    el('div', { class: 'fmt-group wide' },
      el('button', { class: 'ghost-btn small', onclick: () => board.arrange('front') }, t('Bring to front')),
      el('button', { class: 'ghost-btn small', onclick: () => board.arrange('back') }, t('Send to back')))]));

  view.replaceChildren(...out);
  view.scrollTop = scroll;
}
let lastKey = '';
