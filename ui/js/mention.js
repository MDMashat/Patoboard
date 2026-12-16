// @-mentions: a popup of the project's files while typing "@" in the message box, and
// file chips for mentions in messages (a click opens the file's preview).
import { el } from './dom.js';
import { t } from './i18n.js';

let hooks = {
  files: () => [],          // [{ rel, name, kind }]
  onBoard: () => new Set(), // paths of files on the board (listed first)
  open() {},                // open a file's preview
};
export function init(h) { hooks = { ...hooks, ...h }; }

const KIND_LABEL = { pdf: 'PDF', image: 'IMG', markdown: 'MD', text: 'TXT', code: 'CODE', audio: 'AUD', video: 'VID', other: 'FILE' };

/** How well `rel` matches `q` (letters in order); higher is better, 0 = no match. */
function score(f, q, board) {
  const base = board.has(f.rel) ? 1000 : 0;
  if (!q) return base + 1;
  const name = f.name.toLowerCase(), rel = f.rel.toLowerCase();
  if (name.startsWith(q)) return base + 900 - name.length;
  if (name.includes(q)) return base + 700 - name.length;
  if (rel.includes(q)) return base + 500 - rel.length;
  let i = 0;
  for (const c of rel) if (c === q[i]) i++;
  return i === q.length ? base + 200 - rel.length : 0;
}

/** Text to insert for a file: quoted when the path has spaces. */
export const mentionText = (rel) => (/\s/.test(rel) ? `@"${rel}"` : `@${rel}`);

/** Adds the popup to a textarea. `box` is the element the popup is placed above. */
export function attach(input, box) {
  const pop = el('div', { class: 'mention-pop glass', role: 'listbox', hidden: true });
  box.append(pop);
  let items = [];
  let active = 0;
  let token = null; // { start, end } of the "@…" being typed

  const close = () => { pop.hidden = true; token = null; };
  const choose = (f) => {
    if (!token || !f) return;
    const text = mentionText(f.rel) + ' ';
    input.value = input.value.slice(0, token.start) + text + input.value.slice(token.end);
    const caret = token.start + text.length;
    input.setSelectionRange(caret, caret);
    close();
    input.dispatchEvent(new Event('input'));
    input.focus();
  };
  const show = () => {
    pop.replaceChildren(...items.map((f, i) => el('button', {
      type: 'button', role: 'option', class: 'mention-item', 'aria-selected': String(i === active),
      onmousedown: (e) => { e.preventDefault(); choose(f); },
    },
    el('span', { class: 'kind k-' + f.kind }, KIND_LABEL[f.kind] || 'FILE'),
    el('span', { class: 'm-name' }, f.name),
    el('span', { class: 'm-path' }, f.rel.includes('/') ? f.rel.slice(0, f.rel.lastIndexOf('/')) : ''),
    hooks.onBoard().has(f.rel) ? el('span', { class: 'm-tag' }, t('on board')) : null)));
    if (!items.length) pop.replaceChildren(el('div', { class: 'mention-empty' }, t('No file matches')));
    pop.hidden = false;
    pop.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: 'nearest' });
  };
  const update = () => {
    const before = input.value.slice(0, input.selectionStart);
    const m = /(^|[\s(["'])@"?([^\s"@]*)$/.exec(before);
    if (!m) { close(); return; }
    token = { start: before.length - m[0].length + m[1].length, end: input.selectionStart };
    const q = m[2].toLowerCase();
    const board = hooks.onBoard();
    items = hooks.files()
      .map((f) => ({ f, s: score(f, q, board) }))
      .filter((x) => x.s > 0)
      .sort((a, b) => b.s - a.s)
      .slice(0, 8)
      .map((x) => x.f);
    active = Math.min(active, Math.max(0, items.length - 1));
    show();
  };

  input.addEventListener('input', () => { active = 0; update(); });
  input.addEventListener('click', update);
  input.addEventListener('blur', () => setTimeout(close, 120));
  // Runs before the composer's own Enter handling.
  input.addEventListener('keydown', (e) => {
    if (pop.hidden) return;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      active = (active + (e.key === 'ArrowDown' ? 1 : -1) + items.length) % Math.max(1, items.length);
      show();
    } else if ((e.key === 'Enter' || e.key === 'Tab') && items.length) {
      e.preventDefault();
      e.stopImmediatePropagation();
      choose(items[active]);
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopImmediatePropagation();
      close();
    }
  }, true);
  return { isOpen: () => !pop.hidden };
}

/** The file a mention means: an exact path, else a unique file name. */
export function resolve(ref) {
  const r = ref.replace(/^@/, '').replace(/^"|"$/g, '');
  const files = hooks.files();
  const exact = files.find((f) => f.rel === r);
  if (exact) return exact;
  const byName = files.filter((f) => f.name.toLowerCase() === r.toLowerCase());
  return byName.length === 1 ? byName[0] : null;
}

/** A clickable chip for a project file. */
export function chip(f) {
  return el('button', { type: 'button', class: 'file-chip', title: 'Open ' + f.rel, onclick: () => hooks.open(f.rel) },
    el('span', { class: 'kind k-' + f.kind }, KIND_LABEL[f.kind] || 'FILE'), f.name);
}

/** Replaces @mentions of project files inside `node`'s text with chips (not inside code). */
export function chipify(node) {
  const walker = document.createTreeWalker(node, NodeFilter.SHOW_TEXT, {
    acceptNode: (t) => (t.parentElement.closest('code, pre, .file-chip') ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT),
  });
  const texts = [];
  while (walker.nextNode()) if (walker.currentNode.nodeValue.includes('@')) texts.push(walker.currentNode);
  const re = /(^|[\s(["'])(@"[^"]+"|@[^\s"@]+)/g;
  for (const t of texts) {
    const v = t.nodeValue;
    const parts = [];
    let last = 0;
    for (const m of v.matchAll(re)) {
      // Trailing punctuation belongs to the sentence, not the file name.
      let ref = m[2];
      const trail = /[.,;:!?)\]،؟]+$/.exec(ref.startsWith('@"') ? '' : ref)?.[0] ?? '';
      ref = ref.slice(0, ref.length - trail.length);
      const f = resolve(ref);
      if (!f) continue;
      const start = m.index + m[1].length;
      parts.push(v.slice(last, start), chip(f));
      last = start + ref.length;
    }
    if (!parts.length) continue;
    parts.push(v.slice(last));
    t.replaceWith(...parts.filter((p) => p !== ''));
  }
  return node;
}
