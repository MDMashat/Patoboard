// Presentation mode: a full-screen walk through the board, one shape at a time. The shape
// in focus is lit, the rest is dimmed; arrow keys (or Space) move, Esc leaves. Optional
// speaker notes are written by the AI.
import { invoke } from './api.js';
import * as board from './board.js';
import { $, el, icon } from './dom.js';
import { t, isRtl } from './i18n.js';

let hooks = { status() {}, before: async () => {}, after() {} };
export function init(h) { hooks = { ...hooks, ...h }; }

let steps = [];
let at = 0;
let notes = {};
let showNotes = false;
let root = null;
let savedView = null;

export const isOn = () => !!root;

const win = () => window.__TAURI__?.window?.getCurrentWindow?.();

export async function start() {
  steps = board.presentationSteps();
  if (!steps.length) { hooks.status(t('Add some shapes to present')); return; }
  await hooks.before();
  // Your view comes back when the presentation ends; the selection isn't part of the show.
  savedView = board.saveView();
  board.clearSelection();
  at = 0;
  notes = {};
  showNotes = false;
  document.getElementById('app').classList.add('presenting');
  board.setInsets({ left: 0, right: 0, top: 0, bottom: 0 });
  root = build();
  document.body.append(root);
  await win()?.setFullscreen(true).catch(() => {});
  // Full screen settles first, then the first step is placed.
  setTimeout(() => go(0), 450);
}

export async function stop() {
  if (!root) return;
  root.remove();
  root = null;
  document.getElementById('app').classList.remove('presenting');
  await win()?.setFullscreen(false).catch(() => {});
  setTimeout(() => { hooks.after(); board.restoreView(savedView); savedView = null; }, 300);
}

/** Keys while presenting; returns true when the key was used. */
export function key(e) {
  if (!root) return false;
  // The same key can reach two listeners (the page's and the app's shortcuts).
  if (e.__presented) return true;
  e.__presented = true;
  const next = isRtl() ? 'ArrowLeft' : 'ArrowRight', prev = isRtl() ? 'ArrowRight' : 'ArrowLeft';
  if ([next, 'ArrowDown', ' ', 'PageDown', 'Enter'].includes(e.key)) go(at + 1);
  else if ([prev, 'ArrowUp', 'PageUp', 'Backspace'].includes(e.key)) go(at - 1);
  else if (e.key === 'Home') go(0);
  else if (e.key === 'End') go(steps.length - 1);
  else if (e.key === 'Escape') stop();
  else if (e.key.toLowerCase() === 'n') toggleNotes();
  else return false;
  e.preventDefault();
  e.stopPropagation();
  return true;
}

function build() {
  const btn = (label, path, onclick, cls = '') =>
    el('button', { class: 'icon-btn ' + cls, title: label, 'aria-label': label, onclick }, icon(path));
  return el('div', { class: 'present', role: 'dialog', 'aria-label': t('Presentation') },
    el('div', { class: 'present-spot', id: 'present-spot' }),
    el('div', { class: 'present-bar glass' },
      btn(t('Previous'), '<path d="M15 6l-6 6 6 6"></path>', () => go(at - 1)),
      el('div', { class: 'present-text' },
        el('div', { class: 'present-count', id: 'present-count' }),
        el('div', { class: 'present-label', id: 'present-label', dir: 'auto' }),
        el('div', { class: 'present-notes', id: 'present-notes', dir: 'auto', hidden: true })),
      btn(t('Next'), '<path d="M9 6l6 6-6 6"></path>', () => go(at + 1)),
      el('span', { class: 'div' }),
      el('button', { class: 'btn-soft', id: 'present-notes-btn', onclick: () => writeNotes() }, t('Speaker notes')),
      btn(t('Leave (Esc)'), '<path d="M6 6l12 12M18 6L6 18"></path>', () => stop())),
    el('div', { class: 'present-dots', id: 'present-dots' }));
}

function go(i) {
  if (!root) return;
  at = Math.max(0, Math.min(steps.length - 1, i));
  const s = steps[at];
  const box = board.focusCell(s.id);
  // The view moves in the editor's frame; the light follows once it has settled.
  requestAnimationFrame(() => place(board.cellBox(s.id) || box));
  $('present-count').textContent = t('Step {n} of {total}', { n: at + 1, total: steps.length });
  $('present-label').textContent = s.label;
  renderNotes();
  $('present-dots').replaceChildren(...steps.map((_, k) => el('span', { class: k === at ? 'on' : '' })));
}

function place(box) {
  const spot = $('present-spot');
  if (!box || !spot) return;
  const pad = 18;
  Object.assign(spot.style, { left: box.x - pad + 'px', top: box.y - pad + 'px', width: box.width + pad * 2 + 'px', height: box.height + pad * 2 + 'px' });
}

function renderNotes() {
  const n = notes[steps[at]?.id];
  const box = $('present-notes');
  box.hidden = !(showNotes && n);
  box.textContent = n || '';
}

function toggleNotes() {
  if (!Object.keys(notes).length) { writeNotes(); return; }
  showNotes = !showNotes;
  renderNotes();
}

async function writeNotes() {
  const b = $('present-notes-btn');
  if (Object.keys(notes).length) { toggleNotes(); return; }
  b.disabled = true;
  b.textContent = t('Writing notes…');
  try {
    notes = await invoke('speaker_notes', { steps });
    showNotes = true;
    renderNotes();
    b.textContent = t('Speaker notes');
  } catch (err) {
    hooks.status(String(err) === 'NO_MODEL' ? t('Choose an AI model') : String(err));
    b.textContent = t('Speaker notes');
  } finally { b.disabled = false; }
}
