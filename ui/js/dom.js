// Small DOM helpers shared by the UI modules.

export const $ = (id) => document.getElementById(id);

/** el('button', { class, onclick, … }, ...children) */
export function el(tag, attrs = {}, ...children) {
  const n = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (k === 'class') n.className = v;
    else if (k.startsWith('on')) n.addEventListener(k.slice(2), v);
    else if (v === true) n.setAttribute(k, '');
    else if (v !== false && v != null) n.setAttribute(k, v);
  }
  for (const c of children) if (c != null && c !== false) n.append(c);
  return n;
}

export function icon(path) {
  const s = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  s.setAttribute('viewBox', '0 0 24 24');
  s.setAttribute('aria-hidden', 'true');
  s.innerHTML = path;
  return s;
}

export const ICON = {
  trash: '<path d="M4 7h16M10 11v6M14 11v6M6 7l1 13h10l1-13M9 7V4h6v3"></path>',
  folder: '<path d="M3 6h7l2 2h9v11H3z"></path>',
  open: '<path d="M6 9l6 6 6-6"></path>',
  closed: '<path d="M9 6l6 6-6 6"></path>',
  more: '<circle cx="6" cy="12" r="1.2"></circle><circle cx="12" cy="12" r="1.2"></circle><circle cx="18" cy="12" r="1.2"></circle>',
  plus: '<path d="M12 5v14M5 12h14"></path>',
  pin: '<path d="M9 4h6l-1 6 3 3H7l3-3zM12 13v7"></path>',
  copy: '<rect x="8" y="8" width="12" height="12" rx="2"></rect><path d="M16 8V5a1 1 0 00-1-1H5a1 1 0 00-1 1v10a1 1 0 001 1h3"></path>',
  retry: '<path d="M4 12a8 8 0 0114-5.3L20 9"></path><path d="M20 4v5h-5M20 12a8 8 0 01-14 5.3L4 15"></path><path d="M4 20v-5h5"></path>',
  edit: '<path d="M4 20h4L19 9l-4-4L4 16z"></path><path d="M13 7l4 4"></path>',
  check: '<path d="M5 12l5 5 9-10"></path>',
  stop: '<rect x="7" y="7" width="10" height="10" rx="2"></rect>',
  send: '<path d="M12 19V5M5 12l7-7 7 7"></path>',
  close: '<path d="M6 6l12 12M18 6L6 18"></path>',
  board: '<rect x="4" y="5" width="16" height="14" rx="2"></rect><path d="M8 10h4M8 14h8"></path>',
};

/** "4.7 GB" */
export function size(bytes) {
  if (!bytes) return '';
  if (bytes >= 1e9) return (bytes / 1e9).toFixed(1) + ' GB';
  if (bytes >= 1e6) return Math.round(bytes / 1e6) + ' MB';
  return Math.max(1, Math.round(bytes / 1e3)) + ' KB';
}

/** A model's display name: "qwen2.5:7b" → "Qwen2.5 7B", "Qwen3-8B-Q4_K_M" → "Qwen3 8B". */
export function prettyModel(name) {
  if (!name) return 'AI';
  let n = name.replace(/\.gguf$/i, '');
  // Leaves out the file's technical tail: quantization (Q4_K_M, Q8_0), "instruct", "chat".
  for (let prev = ''; prev !== n;) { prev = n; n = n.replace(/[-_. ]?(I?Q\d[\w.]*|F16|BF16|instruct|chat|it)$/i, ''); }
  n = n.replace(/(\d)_(\d)/g, '$1.$2');
  n = n.replace(/[:_-]+/g, ' ').replace(/\b(\d+(?:\.\d+)?)b\b/gi, '$1B').trim();
  // Qwen's own spelling: "Qwen2.5-VL", as in the download list.
  n = n.replace(/\b(qwen[\d.]*) vl\b/i, (_, q) => `${q}-VL`);
  return n.charAt(0).toUpperCase() + n.slice(1);
}
