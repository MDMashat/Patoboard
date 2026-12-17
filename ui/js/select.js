// Dropdowns in Patoboard's own style instead of the system's menu. Every <select> in the
// window is upgraded on its own (now and when one is added later): the real <select> stays,
// hidden, so code that reads .value or listens for "change" works as before. Setting .value
// from code updates the button too. A <select data-native> is left alone.
import { el, icon, ICON } from './dom.js';
import { t } from './i18n.js';

const proto = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value');
const protoIndex = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'selectedIndex');
let open = null; // { select, menu, button, close }

function labelOf(select) {
  const o = select.options[select.selectedIndex];
  return o ? o.textContent : '';
}

function enhance(select) {
  if (select.dataset.native != null || select.multiple || select.closest('.pb-select')) return;
  const button = el('button', {
    type: 'button', class: 'pb-select-btn', 'aria-haspopup': 'listbox', 'aria-expanded': 'false',
    'aria-label': select.getAttribute('aria-label') || select.title || null, title: select.title || null,
  }, el('span', { class: 'pb-select-label' }), icon(ICON.open));
  const wrap = el('span', { class: 'pb-select ' + (select.className || '') });
  select.replaceWith(wrap);
  wrap.append(button, select);
  select.classList.add('pb-select-native');
  select.tabIndex = -1;
  select.setAttribute('aria-hidden', 'true');

  const sync = () => {
    button.querySelector('.pb-select-label').textContent = labelOf(select);
    button.disabled = select.disabled;
  };
  // Values set from code show at once.
  Object.defineProperty(select, 'value', { configurable: true, get() { return proto.get.call(this); }, set(v) { proto.set.call(this, v); sync(); } });
  Object.defineProperty(select, 'selectedIndex', { configurable: true, get() { return protoIndex.get.call(this); }, set(v) { protoIndex.set.call(this, v); sync(); } });
  new MutationObserver(sync).observe(select, { childList: true, subtree: true, attributes: true, attributeFilter: ['disabled', 'selected', 'label'] });
  select.addEventListener('change', sync);
  sync();

  button.addEventListener('click', () => (open?.select === select ? close() : show(select, button)));
  button.addEventListener('keydown', (e) => {
    if (['ArrowDown', 'ArrowUp', 'Enter', ' '].includes(e.key)) { e.preventDefault(); show(select, button); }
  });
}

function pick(select, index) {
  if (index !== select.selectedIndex) {
    select.selectedIndex = index;
    select.dispatchEvent(new Event('input', { bubbles: true }));
    select.dispatchEvent(new Event('change', { bubbles: true }));
  }
}

function close(focusButton = true) {
  if (!open) return;
  const { menu, button } = open;
  open = null;
  menu.remove();
  button.setAttribute('aria-expanded', 'false');
  document.removeEventListener('pointerdown', outside, true);
  window.removeEventListener('resize', closeNow);
  window.removeEventListener('blur', closeNow);
  document.removeEventListener('scroll', onScroll, true);
  if (focusButton) button.focus();
}
const closeNow = () => close(false);
function outside(e) { if (open && !open.menu.contains(e.target) && !open.button.contains(e.target)) close(false); }
function onScroll(e) { if (open && !open.menu.contains(e.target)) close(false); }

function show(select, button) {
  close(false);
  const items = [];
  const menu = el('div', { class: 'menu pb-select-menu', role: 'listbox', 'aria-label': button.getAttribute('aria-label') || '' });
  const add = (o) => {
    const i = o.index;
    const item = el('button', {
      type: 'button', role: 'option', 'aria-selected': String(i === select.selectedIndex), disabled: o.disabled || null,
      onclick: () => { pick(select, i); close(); },
    }, el('span', { class: 'menu-check' }, i === select.selectedIndex ? icon(ICON.check) : null),
      el('span', { class: 'menu-label' }, o.textContent));
    // A font list shows each font in itself.
    if (select.dataset.preview === 'font') item.querySelector('.menu-label').style.fontFamily = o.value;
    items.push(item);
    menu.append(item);
  };
  for (const child of select.children) {
    if (child.tagName === 'OPTGROUP') {
      menu.append(el('div', { class: 'menu-head' }, child.label));
      for (const o of child.children) add(o);
    } else if (child.tagName === 'OPTION' && !child.hidden) add(child);
  }
  if (!items.length) menu.append(el('div', { class: 'menu-head' }, t('No results')));
  document.body.append(menu);

  // Under the button, as wide as it at least; above it when there is no room below.
  const r = button.getBoundingClientRect();
  menu.style.minWidth = `${Math.max(r.width, 140)}px`;
  const h = Math.min(menu.scrollHeight, 320);
  menu.style.maxHeight = '320px';
  const below = window.innerHeight - r.bottom - 8, above = r.top - 8;
  menu.style.top = `${below >= h || below >= above ? r.bottom + 4 : Math.max(8, r.top - 4 - h)}px`;
  const w = menu.offsetWidth;
  const rtl = getComputedStyle(button).direction === 'rtl';
  let left = rtl ? r.right - w : r.left;
  left = Math.max(8, Math.min(left, window.innerWidth - w - 8));
  menu.style.left = `${left}px`;

  open = { select, menu, button };
  button.setAttribute('aria-expanded', 'true');
  const current = items[select.selectedIndex] || items.find((b) => !b.disabled);
  current?.focus();
  current?.scrollIntoView({ block: 'nearest' });

  let typed = '', typedAt = 0;
  menu.addEventListener('keydown', (e) => {
    const enabled = items.filter((b) => !b.disabled);
    const at = enabled.indexOf(document.activeElement);
    const go = (i) => { const b = enabled[(i + enabled.length) % enabled.length]; b?.focus(); b?.scrollIntoView({ block: 'nearest' }); };
    if (e.key === 'ArrowDown') { e.preventDefault(); go(at + 1); }
    else if (e.key === 'ArrowUp') { e.preventDefault(); go(at - 1); }
    else if (e.key === 'Home') { e.preventDefault(); go(0); }
    else if (e.key === 'End') { e.preventDefault(); go(enabled.length - 1); }
    else if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); close(); }
    else if (e.key === 'Tab') close(false);
    else if (e.key.length === 1 && !e.metaKey && !e.ctrlKey) {
      // Type the first letters to jump to an option.
      typed = (Date.now() - typedAt < 700 ? typed : '') + e.key.toLowerCase();
      typedAt = Date.now();
      const hit = enabled.find((b) => b.textContent.trim().toLowerCase().startsWith(typed));
      hit?.focus();
    }
  });
  document.addEventListener('pointerdown', outside, true);
  window.addEventListener('resize', closeNow);
  window.addEventListener('blur', closeNow);
  document.addEventListener('scroll', onScroll, true);
}

/** Upgrades the dropdowns already in the window and every one added later. */
export function init() {
  document.querySelectorAll('select').forEach(enhance);
  new MutationObserver((records) => {
    for (const r of records) for (const n of r.addedNodes) {
      if (n.nodeType !== 1) continue;
      if (n.tagName === 'SELECT') enhance(n);
      else n.querySelectorAll?.('select').forEach(enhance);
    }
  }).observe(document.body, { childList: true, subtree: true });
}
