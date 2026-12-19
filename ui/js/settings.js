// Settings window (AI models, appearance, project instructions) and the first-run setup.
import { invoke, listen, ask, pickModelFile, pickProgram } from './api.js';
import { $, el, icon, ICON, size, prettyModel } from './dom.js';
import { t } from './i18n.js';

let hooks = {
  status() {},
  settings: () => ({}),     // the app's settings object (edited in place)
  saveSettings() {},
  applyTheme() {},
  project: () => null,      // the open project's { id, name } or null
  chooseFolder() {},
  hasProjects: () => false,
  modelsChanged() {},
  setLanguage() {},
  shortcuts: () => [],
};
export function init(h) { hooks = { ...hooks, ...h }; }

let tab = 'ai';
let overview = null;
/** Download progress by id: { done, total, state, error } */
const progress = {};

// Where a model or the engine came from, without other apps' names: Patoboard's own words
// (the exact folder shows on hover).
const SOURCE = {
  download: t('Downloaded'),
  file: t('Your file'),
  ollama: t('Already on your computer'),
  'atomic-chat': t('Already on your computer'),
  huggingface: t('Already on your computer'),
  'lm-studio': t('Already on your computer'),
  patoboard: t('Built in'),
  homebrew: t('Already on your computer'),
};

let speech = null;
export async function refresh() {
  speech = await invoke('speech_overview').catch(() => null);
  overview = await invoke('ai_overview');
  for (const id of overview.downloading) progress[id] ??= { done: 0, total: 0, state: 'downloading' };
  return overview;
}
export const current = () => overview;

// ---------------------------------------------------------------------------
// Window
// ---------------------------------------------------------------------------

export function isOpen() { return !$('settings').hidden; }

export async function open(which = tab, section = null) {
  tab = which;
  $('settings').hidden = false;
  await refresh().catch((e) => hooks.status(String(e)));
  render();
  $('settings-body').scrollTop = 0;
  if (section) $('settings-body').querySelector(`[data-section="${section}"]`)?.scrollIntoView({ block: 'start' });
}

export function close() {
  saveInstructions?.();
  $('settings').hidden = true;
}
let saveInstructions = null;

function render() {
  if (tab !== 'project') { saveInstructions?.(); saveInstructions = null; }
  const nav = $('settings-nav');
  const tabs = [['ai', t('AI model')], ['look', t('Appearance')], ['project', t('Project')], ['about', t('About')]];
  nav.replaceChildren(...tabs.map(([id, label]) =>
    el('button', { 'aria-current': String(tab === id), onclick: () => { tab = id; render(); $('settings-body').scrollTop = 0; } }, label)));
  const body = $('settings-body');
  if (tab === 'ai') body.replaceChildren(...aiTab());
  else if (tab === 'look') body.replaceChildren(...lookTab());
  else if (tab === 'about') body.replaceChildren(...aboutTab());
  else renderProjectTab(body);
}

// ----- AI model ------------------------------------------------------------

function aiTab() {
  if (!overview) return [el('p', { class: 'muted' }, t('Loading…'))];
  const o = overview;
  const out = [];
  if (lastError) { out.push(el('p', { class: 'error' }, lastError)); lastError = null; }

  // Engine
  const ep = progress.engine;
  out.push(el('section', { class: 'set-section' },
    el('h3', {}, t('AI engine')),
    o.engine
      ? el('div', { class: 'set-row' },
          el('span', { class: 'ok-dot' }),
          el('div', { class: 'grow' }, el('strong', {}, t('Patoboard AI engine')), el('div', { class: 'muted small', title: o.engine.path }, SOURCE[o.engine.source] ?? o.engine.source, o.engine_running ? t(' · running') : t(' · starts with your first question'))))
      : el('div', { class: 'set-row' },
          el('div', { class: 'grow' }, el('strong', {}, t('Not installed')),
            el('div', { class: 'muted small' }, t('Patoboard needs its AI engine to run models. It is a small download (about 18 MB).'))),
          ep?.state === 'downloading'
            ? progressBar('engine', ep)
            : el('button', { class: 'primary small', onclick: downloadEngine }, ep?.state === 'error' ? t('Try again') : t('Download'))),
    ep?.error ? el('p', { class: 'error small' }, ep.error) : null));

  // Your models
  out.push(el('section', { class: 'set-section' },
    el('h3', {}, t('Your models')),
    o.models.length
      ? el('div', { class: 'set-list' }, ...o.models.map(modelRow))
      : el('p', { class: 'muted' }, t('No model yet. Use one already on your computer, or download one below.'))));

  // The image model: describes pictures for a main model that can't see.
  const seeing = o.models.filter((m) => m.vision && m.exists);
  if (seeing.length) {
    const pick = el('select', { 'aria-label': t('Model for images') },
      el('option', { value: '' }, t('Automatic')),
      ...seeing.map((m) => el('option', { value: m.id }, prettyModel(m.name))),
      el('option', { value: 'off' }, t('Off')));
    pick.value = o.vision_choice ?? '';
    pick.addEventListener('change', () => act(() => invoke('model_set_vision', { choice: pick.value || null })));
    out.push(el('section', { class: 'set-section' },
      el('div', { class: 'set-row' },
        el('div', { class: 'grow' }, el('strong', {}, t('Model for images')),
          el('div', { class: 'muted small' }, t('When you ask about a picture or a selection, this model looks at it and describes it; your main model then does the thinking and editing. Adds a few seconds while the models swap.'))),
        pick)));
  }

  if (o.found.length) {
    out.push(el('section', { class: 'set-section' },
      el('h3', {}, t('Found on your computer')),
      el('p', { class: 'muted small' }, t('Models other apps already downloaded. Patoboard uses them where they are: no download, no copy.')),
      el('div', { class: 'set-list' }, ...o.found.map((f) =>
        el('div', { class: 'set-row' },
          el('div', { class: 'grow' }, el('strong', {}, prettyModel(f.name)), el('div', { class: 'muted small', title: f.path }, `${SOURCE[f.source] ?? f.source} · ${size(f.size)}`)),
          el('button', { class: 'ghost-btn small', onclick: () => useFound(f) }, t('Use')))))));
  }

  // Catalog
  out.push(el('section', { class: 'set-section' },
    el('h3', {}, t('Download from Hugging Face')),
    el('p', { class: 'muted small' }, t('Tested Qwen models. This computer has {gb} GB of memory. Downloads resume if interrupted and are checked before use.', { gb: o.ram_gb })),
    el('div', { class: 'catalog' }, ...o.catalog.map(catalogCard))));

  // Other
  const link = el('input', { class: 'text-input', placeholder: 'https://huggingface.co/…/model.gguf', 'aria-label': t('Hugging Face link') });
  const others = Object.entries(progress).filter(([id]) => id !== 'engine' && !o.catalog.some((c) => c.id === id) && progress[id].state !== 'done');
  out.push(el('section', { class: 'set-section' },
    el('h3', {}, t('Other models')),
    el('div', { class: 'set-row' }, link,
      el('button', { class: 'ghost-btn small', onclick: () => downloadLink(link.value) }, t('Download'))),
    ...others.map(([id, p]) => el('div', { class: 'set-row' },
      el('div', { class: 'grow' }, el('strong', {}, id), p.error ? el('div', { class: 'error small' }, p.error) : null),
      p.state === 'downloading' ? progressBar(id, p) : null,
      p.state === 'downloading' ? el('button', { class: 'ghost-btn small', onclick: () => invoke('model_pause', { id }) }, t('Pause')) : null,
      p.state !== 'downloading' && p.link ? el('button', { class: 'primary small', onclick: () => downloadLink(p.link) }, t('Resume')) : null)),
    el('button', { class: 'ghost-btn small', onclick: chooseFile }, t('Choose a .gguf file on this computer…'))));

  // Answers
  const s = hooks.settings();
  const think = el('input', { type: 'checkbox', id: 'set-think' });
  think.checked = !!s.ai_thinking;
  think.addEventListener('change', () => { s.ai_thinking = think.checked; hooks.saveSettings(); });
  const web = el('input', { type: 'checkbox', id: 'set-web' });
  web.checked = !!s.ai_web;
  web.addEventListener('change', () => { s.ai_web = web.checked; hooks.saveSettings(); render(); });
  const compact = el('input', { type: 'checkbox', id: 'set-compact' });
  compact.checked = s.ai_autocompact !== false;
  compact.addEventListener('change', () => { s.ai_autocompact = compact.checked; hooks.saveSettings(); });
  const ctx = el('select', { id: 'set-ctx' }, ...[8192, 16384, 32768].map((n) =>
    el('option', { value: String(n) }, n === 8192 ? t('{n}K tokens (default)', { n: n / 1024 }) : t('{n}K tokens', { n: n / 1024 }))));
  // Drawing needs at least 8K: the tool instructions alone take about 3,600 tokens.
  ctx.value = String(Math.max(8192, s.ai_context || 8192));
  ctx.addEventListener('change', () => { s.ai_context = Number(ctx.value); hooks.saveSettings(); });
  // A two- or three-way choice that saves right away.
  const choice = (key, options, fallback, label) => el('div', { class: 'segmented', role: 'radiogroup', 'aria-label': label },
    ...options.map(([v, text]) => el('button', { role: 'radio', 'aria-checked': String((s[key] || fallback) === v),
      onclick: () => { s[key] = v; hooks.saveSettings(); render(); } }, text)));
  // An on/off switch that saves right away (`on` when the setting is missing: true unless said).
  const toggle = (key, on = true, after = () => {}) => {
    const box = el('input', { type: 'checkbox' });
    box.checked = s[key] === undefined ? on : !!s[key];
    box.addEventListener('change', () => { s[key] = box.checked; hooks.saveSettings(); after(); });
    return box;
  };
  const length = choice('ai_length', [['short', t('Short')], ['normal', t('Normal')], ['detailed', t('Detailed')]], 'normal', t('Answer length'));
  const answerLang = el('select', { 'aria-label': t('Answer language') }, ...[['auto', t('Same as the question')], ['en', 'English'], ['ar', 'العربية'], ['es', 'Español'], ['fr', 'Français']]
    .map(([v, text]) => el('option', { value: v }, text)));
  answerLang.value = s.ai_answer_lang || 'auto';
  answerLang.addEventListener('change', () => { s.ai_answer_lang = answerLang.value; hooks.saveSettings(); });
  // One switch per source, under "Look facts up" (only used when that is on).
  const source = (key, name, what) => el('label', { class: 'set-row check sub' + (s.ai_web ? '' : ' off') }, toggle(key),
    el('div', { class: 'grow' }, el('strong', {}, name), el('div', { class: 'muted small' }, t(what))));
  const speeds = [['normal', t('Normal')], ['fast', t('Fast')], ['instant', t('Instant')]];
  const speed = el('div', { class: 'segmented', role: 'radiogroup', 'aria-label': t('Edit speed') }, ...speeds.map(([v, label]) =>
    el('button', { role: 'radio', 'aria-checked': String((s.ai_speed || 'normal') === v),
      onclick: () => { s.ai_speed = v; hooks.saveSettings(); render(); } }, label)));
  out.push(el('section', { class: 'set-section' },
    el('h3', {}, t('Answers')),
    el('div', { class: 'set-row' },
      el('div', { class: 'grow' }, el('strong', {}, t('Answer length')),
        el('div', { class: 'muted small' }, t('Short answers get to the point; detailed ones explain each step with examples.'))),
      length),
    el('div', { class: 'set-row' },
      el('div', { class: 'grow' }, el('strong', {}, t('Answer language')),
        el('div', { class: 'muted small' }, t('The language of answers and of the labels the AI writes on the board.'))),
      answerLang),
    el('div', { class: 'set-row' },
      el('div', { class: 'grow' }, el('strong', {}, t('Board edits')),
        el('div', { class: 'muted small' }, t('How the AI’s changes appear: its cursor moving and typing, faster, or all at once.'))),
      speed),
    el('label', { class: 'set-row check' }, toggle('ai_confirm_edits', false),
      el('div', { class: 'grow' }, el('strong', {}, t('Ask me before the AI changes the board')),
        el('div', { class: 'muted small' }, t('The AI shows the changes it plans; nothing changes until you click Apply.')))),
    el('label', { class: 'set-row check' }, web,
      el('div', { class: 'grow' }, el('strong', {}, t('Look facts up in trusted sources')),
        el('div', { class: 'muted small' }, t('When a question needs real-world facts, the AI searches Wikipedia (in English and in the question’s language) and Wikidata. Health questions also search PubMed, and research questions peer-reviewed journals (OpenAlex). It cites them as [1], [2], listed under Assets → References. Only the search words leave your computer. Links you paste in the chat are always read.')))),
    source('src_wikipedia', 'Wikipedia', 'Encyclopedia articles, in English and in the question’s language'),
    source('src_wikidata', 'Wikidata', 'Facts about people, places, things and events: dates, numbers and how they are linked'),
    source('src_pubmed', 'PubMed', 'Medical journal articles (US National Library of Medicine)'),
    source('src_openalex', 'OpenAlex', 'Peer-reviewed journal articles'),
    el('label', { class: 'set-row check' }, think,
      el('div', { class: 'grow' }, el('strong', {}, t('Think before answering')),
        el('div', { class: 'muted small' }, t('Qwen3 models can reason first. Slower, sometimes better for hard questions.')))),
    el('label', { class: 'set-row' },
      el('div', { class: 'grow' }, el('strong', {}, t('Memory')),
        el('div', { class: 'muted small' }, t('How much of the board and the conversation the model keeps in mind. More uses more of the computer’s memory.'))),
      ctx),
    el('label', { class: 'set-row check' }, compact,
      el('div', { class: 'grow' }, el('strong', {}, t('Compact long conversations')),
        el('div', { class: 'muted small' }, t('When a conversation is about to fill the model’s memory, its older part is summarised so the same conversation can go on.'))))));
  out.push(codeSection(s, toggle));
  out.push(voiceSection());
  out.push(mcpSection());
  return out;
}

/** Code files: the AI may write Python or JavaScript files and ask to run them. */
function codeSection(s, toggle) {
  const limit = el('select', { 'aria-label': t('Time limit') }, ...[15, 30, 60, 120, 300].map((n) =>
    el('option', { value: String(n) }, n < 60 ? t('{n} seconds', { n }) : t('{n} min', { n: n / 60 }))));
  limit.value = String(s.code_timeout || 30);
  limit.addEventListener('change', () => { s.code_timeout = Number(limit.value); hooks.saveSettings(); });
  const python = el('span', { class: 'muted small' + (s.python_path ? ' mono' : '') }, s.python_path || t('Found automatically'));
  return el('section', { class: 'set-section', 'data-section': 'code' },
    el('h3', {}, t('Code files')),
    el('label', { class: 'set-row check' }, toggle('code_enabled', true, render),
      el('div', { class: 'grow' }, el('strong', {}, t('Let the AI write and run code')),
        el('div', { class: 'muted small' }, t('For exact calculations and scripts: the AI saves a Python or JavaScript file in the project and puts it on the board. It runs only when you click Run.')))),
    s.code_enabled === false ? null : el('div', { class: 'set-row' },
      el('div', { class: 'grow' }, el('strong', {}, t('Time limit')),
        el('div', { class: 'muted small' }, t('A run that takes longer is stopped.'))),
      limit),
    s.code_enabled === false ? null : el('div', { class: 'set-row' },
      el('div', { class: 'grow' }, el('strong', {}, t('Python')), python),
      s.python_path ? el('button', { class: 'ghost-btn small', onclick: () => { s.python_path = ''; hooks.saveSettings(); render(); } }, t('Automatic')) : null,
      el('button', { class: 'ghost-btn small', onclick: async () => {
        const p = await pickProgram(t('Choose the Python to use')).catch(() => null);
        if (p) { s.python_path = p; hooks.saveSettings(); render(); }
      } }, t('Choose…'))));
}

/** Claude Code (and other MCP agents) can use Patoboard: off unless turned on. */
function mcpSection() {
  const sec = el('section', { class: 'set-section', 'data-section': 'mcp' });
  const draw = (st) => {
    const on = el('input', { type: 'checkbox' });
    on.checked = !!st.enabled;
    on.addEventListener('change', async () => draw(await invoke('mcp_set', { enabled: on.checked, renew: false })));
    // The token is a secret: hidden on screen (and in screenshots) until you ask to see it.
    const hidden = (st.command || '').replace(/(Bearer\s+)(\S{4})\S+(\S{4})/, '$1$2••••••••$3');
    let shown = false;
    const cmd = el('code', { class: 'mcp-cmd', dir: 'ltr' }, hidden);
    const show = el('button', { class: 'ghost-btn small', onclick: () => {
      shown = !shown;
      cmd.textContent = shown ? st.command : hidden;
      show.textContent = shown ? t('Hide token') : t('Show token');
    } }, t('Show token'));
    const copied = el('span', { class: 'muted small' });
    sec.replaceChildren(...[
      el('h3', {}, t('Claude Code')),
      el('label', { class: 'set-row check' }, on,
        el('div', { class: 'grow' }, el('strong', {}, t('Let Claude Code use Patoboard')),
          el('div', { class: 'muted small wrap' }, t('An MCP server on this computer only (127.0.0.1), protected by a secret token. Claude Code can then read your boards, see them, and edit the board you have open: you watch its cursor, and undo or History take its changes back.')))),
      st.error ? el('p', { class: 'error small' }, st.error) : null,
      st.enabled ? el('div', { class: 'mcp-box' },
        el('div', { class: 'muted small' }, st.running ? t('Running. In a terminal, run this once to connect Claude Code:') : t('Not running.')),
        cmd,
        el('div', { class: 'set-row end' }, copied, show,
          el('button', { class: 'ghost-btn small', onclick: async () => {
            if (!(await ask(t('Make a new token? Claude Code will need the new command.'), t('New token'), t('Make new token')))) return;
            draw(await invoke('mcp_set', { enabled: true, renew: true }));
          } }, t('New token')),
          el('button', { class: 'primary small', onclick: async () => {
            try { await navigator.clipboard.writeText(st.command); copied.textContent = t('Copied'); } catch { copied.textContent = t('Could not copy'); }
          } }, t('Copy command')))) : null].filter(Boolean));
  };
  invoke('mcp_status').then(draw).catch(() => {});
  return sec;
}

/** Voice input: Whisper speech models, downloaded like the AI models. */
function voiceSection() {
  const rows = (speech?.models ?? []).map((m) => {
    const key = 'speech:' + m.id;
    const p = progress[key];
    let action;
    if (m.installed) {
      action = el('div', { class: 'dl' },
        el('span', { class: 'pill ok' }, speech.active === m.id ? t('In use') : t('Installed')),
        el('button', { class: 'ghost-btn small', onclick: () => act(() => invoke('speech_remove', { id: m.id })) }, t('Remove')));
    } else if (p?.state === 'downloading' || m.downloading) {
      action = el('div', { class: 'dl' }, progressBar(key, p || { done: 0, total: 0 }),
        el('button', { class: 'ghost-btn small', onclick: () => invoke('model_pause', { id: key }) }, t('Pause')));
    } else {
      action = el('button', { class: m.id === 'whisper-turbo' ? 'primary small' : 'ghost-btn small',
        onclick: () => act(async () => { progress[key] = { done: 0, total: 0, state: 'downloading' }; await invoke('speech_download', { id: m.id }); }) },
      m.partial > 0 ? t('Resume') : t('Download'));
    }
    return el('div', { class: 'set-row' },
      el('div', { class: 'grow' }, el('strong', {}, m.name), el('div', { class: 'muted small' }, `${size(m.size)} · ${t(m.note)}`),
        p?.error ? el('div', { class: 'error small' }, p.error) : null),
      action);
  });
  return el('section', { class: 'set-section', 'data-section': 'voice' },
    el('h3', {}, t('Voice input')),
    el('p', { class: 'muted small' }, t('Speak instead of typing: the microphone button in the chat. Whisper runs on your computer and understands Arabic and English.')),
    el('div', { class: 'set-list' }, ...rows));
}

function modelRow(m) {
  const isDefault = overview.default === m.id;
  return el('div', { class: 'set-row' + (isDefault ? ' chosen' : '') },
    el('input', { type: 'radio', name: 'default-model', checked: isDefault, disabled: !m.exists,
      'aria-label': 'Use ' + m.name, onchange: () => setDefault(m.id) }),
    el('div', { class: 'grow' },
      el('strong', {}, prettyModel(m.name)),
      el('div', { class: 'muted small', title: m.path },
        // With its image part, like the download card shows it.
        `${SOURCE[m.source] ?? m.source} · ${size(m.size + (m.mmproj ? (overview.catalog.find((c) => c.id === m.catalog)?.mmproj?.[1] ?? 0) : 0))}`,
        m.exists ? '' : t(' · file missing'))),
    m.vision ? el('span', { class: 'pill accent', title: t('This model can see images') }, t('Sees images')) : null,
    isDefault ? el('span', { class: 'pill' }, t('In use')) : null,
    el('button', { class: 'ghost-btn small', onclick: () => removeModel(m) }, t('Remove')));
}

function catalogCard(c) {
  const p = progress[c.id];
  const recommended = overview.recommended === c.id;
  let action;
  if (c.installed) {
    const m = overview.models.find((x) => x.id === c.installed);
    action = el('div', { class: 'dl' },
      el('span', { class: 'pill ok' }, overview.default === c.installed ? t('Installed · in use') : t('Installed')),
      m ? el('button', { class: 'ghost-btn small', onclick: () => removeModel(m) }, t('Remove')) : null);
  } else if (p?.state === 'downloading') {
    action = el('div', { class: 'dl' }, progressBar(c.id, p),
      el('button', { class: 'ghost-btn small', onclick: () => invoke('model_pause', { id: c.id }) }, t('Pause')));
  } else if (c.partial > 0) {
    action = el('div', { class: 'dl' },
      el('span', { class: 'muted small' }, `${size(c.partial)} of ${size(c.size)}`),
      el('button', { class: 'primary small', onclick: () => downloadCatalog(c.id) }, t('Resume')),
      el('button', { class: 'ghost-btn small', onclick: () => discard(c) }, t('Discard')));
  } else {
    action = el('button', { class: recommended ? 'primary small' : 'ghost-btn small', onclick: () => downloadCatalog(c.id) }, t('Download'));
  }
  return el('div', { class: 'card' + (recommended ? ' recommended' : '') },
    el('div', { class: 'card-top' },
      el('strong', {}, c.name),
      recommended ? el('span', { class: 'pill accent' }, t('Recommended for this computer')) : null,
      c.mmproj ? el('span', { class: 'pill accent' }, t('Sees images')) : null,
      el('span', { class: 'muted small' }, size(c.size + (c.mmproj ? c.mmproj[1] : 0)))),
    el('p', { class: 'small' }, t(c.note)),
    p?.error ? el('p', { class: 'error small' }, p.error) : null,
    action);
}

function progressBar(id, p) {
  const pct = p.total ? Math.min(100, (p.done / p.total) * 100) : 0;
  return el('div', { class: 'progress', 'data-dl': id, title: `${size(p.done)} of ${size(p.total)}` },
    el('div', { class: 'bar' }, el('span', { style: `width:${pct.toFixed(1)}%` })),
    el('span', { class: 'muted small num' }, p.total ? `${Math.floor(pct)}%` : '…'));
}

async function act(task) {
  try { await task(); } catch (e) { hooks.status(String(e)); alertIn(String(e)); }
  await refresh().catch(() => {});
  if (isOpen()) render();
  if (!$('setup').hidden) renderSetup();
  hooks.modelsChanged();
}

let lastError = null;
function alertIn(msg) { lastError = msg; }

const downloadCatalog = (id) => act(async () => {
  progress[id] = { done: 0, total: 0, state: 'downloading' };
  await invoke('model_download', { catalog: id, link: null });
});
const downloadLink = (link) => act(async () => {
  if (!link.trim()) return;
  const id = await invoke('model_download', { catalog: null, link: link.trim() });
  progress[id] = { ...(progress[id] || { done: 0, total: 0 }), state: 'downloading', link: link.trim() };
});
const downloadEngine = () => act(async () => {
  progress.engine = { done: 0, total: 0, state: 'downloading' };
  await invoke('engine_download');
});
const setDefault = (id) => act(() => invoke('model_set_default', { id }));
const useFound = (f) => act(() => invoke('model_add_file', { path: f.path, name: f.name, source: f.source }));
const chooseFile = () => act(async () => {
  const path = await pickModelFile();
  if (path) await invoke('model_add_file', { path, name: null, source: 'file' });
});
async function removeModel(m) {
  let msg = m.source === 'download'
    ? t('Remove “{name}”? Its file ({size}) will be deleted from your computer.', { name: prettyModel(m.name), size: size(m.size) })
    : t('Remove “{name}” from Patoboard? The file stays where it is.', { name: prettyModel(m.name) });
  const others = overview.models.filter((x) => x.id !== m.id && x.exists);
  if (overview.default === m.id) {
    msg += ' ' + (others.length
      ? t('The AI will use {other} instead.', { other: prettyModel(others[0].name) })
      : t('The AI won’t work until you add another model.'));
  }
  if (await ask(msg, t('Remove model'), t('Remove'))) act(() => invoke('model_remove', { id: m.id }));
}
async function discard(c) {
  if (await ask(t('Delete the unfinished download of {name}?', { name: c.name }), t('Discard download'), t('Delete'))) {
    act(() => invoke('model_discard', { catalog: c.id }));
  }
}

listen('download-progress', (p) => {
  progress[p.id] = { done: p.done, total: p.total, state: p.state, error: p.error };
  if (p.state === 'downloading') {
    // Update the bars in place so typing elsewhere in the window is not disturbed.
    const bars = document.querySelectorAll(`[data-dl="${CSS.escape(p.id)}"]`);
    if (bars.length) {
      const pct = p.total ? Math.min(100, (p.done / p.total) * 100) : 0;
      for (const b of bars) {
        b.querySelector('.bar span').style.width = pct.toFixed(1) + '%';
        b.querySelector('.num').textContent = p.total ? `${Math.floor(pct)}%` : '…';
        b.title = `${size(p.done)} of ${size(p.total)}`;
      }
      return;
    }
  }
  if (p.state === 'done') hooks.status(p.id === 'engine' ? t('The AI engine is ready') : t('Model downloaded and ready'));
  if (p.state === 'error') hooks.status(p.error);
  act(async () => {});
});

// ----- Appearance ------------------------------------------------------------

function lookTab() {
  const s = hooks.settings();
  const themes = [['system', t('Follow the system')], ['light', t('Light')], ['dark', t('Dark')]];
  const langs = [['en', 'English'], ['ar', 'العربية'], ['es', 'Español'], ['fr', 'Français']];
  const lang = el('div', { class: 'segmented', role: 'radiogroup', 'aria-label': t('Language') }, ...langs.map(([v, label]) =>
    el('button', { role: 'radio', 'aria-checked': String((s.language || 'en') === v),
      onclick: () => { if ((s.language || 'en') !== v) hooks.setLanguage(v); } }, label)));
  return [
    el('section', { class: 'set-section' },
      el('h3', {}, t('Theme')),
      el('div', { class: 'segmented', role: 'radiogroup' }, ...themes.map(([v, label]) =>
        el('button', { role: 'radio', 'aria-checked': String(s.theme === v),
          onclick: () => { s.theme = v; hooks.applyTheme(); hooks.saveSettings(); render(); } }, label)))),
    el('section', { class: 'set-section' },
      el('h3', {}, t('Language')),
      lang,
      el('p', { class: 'muted small' }, t('The whole window switches language and direction; Patoboard restarts its window to apply it.'))),
    lookOptions(s),
    el('section', { class: 'set-section' },
      el('h3', {}, t('Keyboard shortcuts')),
      el('div', { class: 'set-list shortcuts' }, ...hooks.shortcuts().map(([keys, label]) =>
        el('div', { class: 'set-row' }, el('span', { class: 'grow' }, t(label)), el('kbd', {}, keys))))),
  ];
}

/** Board, interface and start-up options (Appearance tab). */
function lookOptions(s) {
  const toggle = (key, on, after = () => {}) => {
    const box = el('input', { type: 'checkbox' });
    box.checked = s[key] === undefined ? on : !!s[key];
    box.addEventListener('change', () => { s[key] = box.checked; hooks.saveSettings(); hooks.applyTheme(); after(); });
    return box;
  };
  const row = (box, title, what) => el('label', { class: 'set-row check' }, box,
    el('div', { class: 'grow' }, el('strong', {}, t(title)), el('div', { class: 'muted small' }, t(what))));
  const sizes = [['small', t('Small')], ['normal', t('Normal')], ['large', t('Large')]];
  const scale = el('div', { class: 'segmented', role: 'radiogroup', 'aria-label': t('Text size') }, ...sizes.map(([v, label]) =>
    el('button', { role: 'radio', 'aria-checked': String((s.ui_scale || 'normal') === v),
      onclick: () => { s.ui_scale = v; hooks.saveSettings(); hooks.applyTheme(); render(); } }, label)));
  return el('div', {},
    el('section', { class: 'set-section' },
      el('h3', {}, t('Board')),
      row(toggle('grid', true), 'Show the dot grid', 'The dots on the board’s paper.'),
      row(toggle('snap', true), 'Snap to the grid', 'Shapes line up as you move them; hold ⌥ to place one freely.')),
    el('section', { class: 'set-section' },
      el('h3', {}, t('Interface')),
      el('div', { class: 'set-row' },
        el('div', { class: 'grow' }, el('strong', {}, t('Text size')),
          el('div', { class: 'muted small' }, t('The size of the panels, menus and buttons.'))),
        scale),
      row(toggle('duck_motion', true), 'Duck animations', 'The duck swims while the AI works and writes; off, it stays still.')),
    el('section', { class: 'set-section' },
      el('h3', {}, t('Start-up')),
      row(toggle('reopen_last', true), 'Reopen the last project', 'Patoboard opens the project you had open when you quit.'),
      row(toggle('check_updates', true), 'Check for updates at start', 'Asks GitHub whether a newer version is out (only the request leaves your computer).')));
}

// ----- About -----------------------------------------------------------------

const REPO_URL = 'https://github.com/MDMashat/Patoboard';
const REFRESH = '<path d="M20 11a8 8 0 10-2.3 5.7"></path><path d="M20 4v7h-7"></path>';
const CHEVRON = '<path d="M9 6l6 6-6 6"></path>';
const GITHUB = '<path d="M9 19c-4 1.3-4-2-6-2.5M15 21v-3.5c0-1 .1-1.4-.5-2 2.8-.3 5.5-1.4 5.5-6a4.6 4.6 0 00-1.3-3.2 4.2 4.2 0 00-.1-3.2s-1-.3-3.4 1.3a11.6 11.6 0 00-6.2 0C6.6 2.8 5.6 3.1 5.6 3.1a4.2 4.2 0 00-.1 3.2A4.6 4.6 0 004.2 9.5c0 4.6 2.7 5.7 5.5 6-.6.6-.6 1.2-.5 2V21"></path>';
let appVersion = '';
/** Which About lists are open (kept when the page is drawn again). */
const openFolds = new Set();
let update = null; // { state: 'checking' | 'done' | 'error', info, error }

async function checkUpdate() {
  update = { state: 'checking' };
  render();
  try { update = { state: 'done', info: await invoke('check_update') }; }
  catch (e) { update = { state: 'error', error: String(e) }; }
  render();
}

/** The update line under the buttons: what the last check found. */
function updateStatus() {
  if (update?.state === 'checking') return el('p', { class: 'about-status' }, el('span', { class: 'about-spin' }), t('Checking…'));
  if (update?.state === 'error') {
    const text = /UPDATE_OFFLINE/.test(update.error) ? t('Can’t reach GitHub. Check your internet connection and try again.')
      : /UPDATE_BUSY/.test(update.error) ? t('GitHub isn’t answering right now. Try again in a few minutes.')
      : update.error;
    return el('p', { class: 'about-status warn' }, text);
  }
  if (update?.state === 'done' && update.info.newer) {
    return el('p', { class: 'about-status new' }, t('Version {v} is available. Download it, quit Patoboard and replace the app; your projects stay as they are.', { v: update.info.latest }));
  }
  if (update?.state === 'done') return el('p', { class: 'about-status ok' }, '✓ ', t('Patoboard is up to date.'));
  return null;
}

function aboutTab() {
  if (!appVersion) invoke('app_version').then((v) => { appVersion = v; render(); }).catch(() => {});
  const newer = update?.state === 'done' && update.info.newer;
  const row = (name, what, license) => el('div', { class: 'about-row' },
    el('div', { class: 'grow' }, el('strong', {}, name), el('div', { class: 'muted small wrap' }, t(what))),
    el('span', { class: 'pill' }, license));
  // A list that opens and closes, closed at first: the credits are there, not in the way.
  const fold = (title, rows) => el('details', { class: 'about-fold', open: openFolds.has(title),
      ontoggle: (e) => { if (e.target.open) openFolds.add(title); else openFolds.delete(title); } },
    el('summary', {}, el('span', { class: 'about-fold-title' }, title), el('span', { class: 'count' }, String(rows.length)), icon(CHEVRON)),
    el('div', { class: 'set-list' }, ...rows));
  return [
    el('section', { class: 'about-hero' },
      // The duck swims (it bobs, flicks its tail and blinks); still with Reduce Motion.
      el('div', { class: 'about-logo', 'aria-hidden': 'true' }, el('span', { class: 'duck about-duck' })),
      el('h2', {}, t('Patoboard')),
      el('p', { class: 'about-tagline' }, t('Your ideas, a whiteboard and an AI, all on your computer.')),
      el('span', { class: 'pill about-version' }, t('Version {v}', { v: appVersion || '…' })),
      el('div', { class: 'about-actions' },
        el('button', { class: 'ghost-btn small gh-btn', title: REPO_URL, onclick: () => invoke('open_url', { url: REPO_URL }).catch(() => {}) },
          icon(GITHUB), t('GitHub')),
        newer
          ? el('button', { class: 'primary small', onclick: () => invoke('open_url', { url: update.info.url }).catch(() => {}) }, t('Download {v}', { v: update.info.latest }))
          : el('button', { class: 'primary small about-update', disabled: update?.state === 'checking', onclick: checkUpdate }, icon(REFRESH), t('Check for updates'))),
      updateStatus()),
    el('section', { class: 'about-group' },
      fold(t('Built with'), [
        row('draw.io', 'The whiteboard editor', 'Apache-2.0'),
        row('llama.cpp', 'Runs the AI models', 'MIT'),
        row('Qwen', 'The default AI models', 'Apache-2.0'),
        row('whisper.cpp', 'Speech to text', 'MIT'),
        row('Tauri', 'The app framework', 'MIT / Apache-2.0'),
        row('ELK', 'Lays out the AI’s diagrams', 'EPL-2.0'),
        row('Material Design Icons', 'The Patoboard duck (by Pictogrammers)', 'Apache-2.0'),
        row('Atomic Chat', 'Its AI engine and models, when already on your computer', 'Apache-2.0'),
      ]),
      fold(t('Fact sources'), [
        row('Wikipedia', 'Encyclopedia articles, in English and in the question’s language', 'CC BY-SA'),
        row('Wikidata', 'Facts about people, places, things and events: dates, numbers and how they are linked', 'CC0'),
        row('PubMed', 'Medical journal articles (US National Library of Medicine)', 'NCBI'),
        row('OpenAlex', 'Peer-reviewed journal articles', 'CC0'),
      ])),
  ];
}

// ----- Project -------------------------------------------------------------

/** "1 file", "3 files". */
const files = (n) => (n === 1 ? t('1 file') : t('{n} files', { n }));

async function renderProjectTab(body) {
  const p = hooks.project();
  if (!p) { body.replaceChildren(el('p', { class: 'muted' }, t('Open a project to edit its settings.'))); return; }
  const text = await invoke('get_instructions').catch(() => '');
  const area = el('textarea', { class: 'text-area', rows: '10',
    placeholder: t('For example: This is a fintech startup. Answer briefly, in Arabic.') });
  area.value = text;
  const saved = el('span', { class: 'muted small' });
  const save = el('button', { class: 'primary small', onclick: async () => {
    try { await invoke('set_instructions', { text: area.value }); saved.textContent = t('Saved'); hooks.status(t('Project instructions saved')); }
    catch (e) { saved.textContent = String(e); }
  } }, t('Save'));
  area.addEventListener('input', () => { saved.textContent = ''; });
  // Leaving the tab or closing the window keeps what you typed.
  let kept = area.value;
  saveInstructions = async () => {
    if (area.value === kept || !area.isConnected) return;
    kept = area.value;
    await invoke('set_instructions', { text: area.value }).catch(() => {});
    hooks.status(t('Project instructions saved'));
  };
  // What the AI remembers ("Remember that…" in the chat), editable here.
  const mem = el('textarea', { class: 'text-area', rows: '6', dir: 'auto',
    placeholder: t('Nothing yet. Say “Remember that…” in the chat and the AI keeps it here.') });
  mem.value = await invoke('get_memory').catch(() => '');
  const memSaved = el('span', { class: 'muted small' });
  const memSave = el('button', { class: 'ghost-btn small', onclick: async () => {
    try { await invoke('set_memory', { text: mem.value }); memSaved.textContent = t('Saved'); }
    catch (e) { memSaved.textContent = String(e); }
  } }, t('Save'));
  mem.addEventListener('input', () => { memSaved.textContent = ''; });
  // The project at a glance.
  const d = await invoke('project_details').catch(() => null);
  const when = (ms) => (ms ? new Date(ms).toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' }) : '—');
  const KIND = { pdf: 'PDF', image: t('Images'), markdown: 'Markdown', text: t('Text'), code: t('Code'), audio: t('Audio'), video: t('Video'), other: t('Other') };
  const fact = (label, value) => el('div', { class: 'fact' }, el('span', { class: 'muted small' }, label), el('bdi', { class: 'fact-v' }, value));
  const details = !d ? null : el('section', { class: 'set-section', 'data-section': 'details' },
    el('h3', {}, t('Project details')),
    el('div', { class: 'facts' },
      fact(t('Name'), p.name),
      el('div', { class: 'fact wide' }, el('span', { class: 'muted small' }, t('Folder')),
        el('span', { class: 'path-row' }, el('bdi', { class: 'fact-v path' }, d.path),
          el('button', { class: 'ghost-btn small', onclick: () => invoke('reveal_project').catch((e) => hooks.status(String(e))) }, t('Show in Finder')))),
      fact(t('Created'), when(d.created)),
      fact(t('Last change'), when(d.last_change)),
      fact(t('Size on disk'), `${size(d.total_bytes)} · ${files(d.total_files)}`),
      fact(t('Patoboard’s data (.pboard)'), `${size(d.data_bytes)} · ${t('history {size}', { size: size(d.history_bytes) || '0 B' })}`),
      fact(t('Conversations'), d.topics === 1 ? t('{m} messages in 1 topic', { m: d.messages }) : t('{m} messages in {n} topics', { m: d.messages, n: d.topics })),
      fact(t('AI memory'), d.memory ? t('{n} facts', { n: d.memory }) : t('Empty')),
      fact(t('Instructions for the AI'), d.has_instructions ? t('Yes') : t('None'))),
    el('h4', { class: 'facts-h' }, t('Boards ({n})', { n: d.boards.length })),
    el('div', { class: 'set-list' }, ...d.boards.map((b) => el('div', { class: 'set-row' },
      el('div', { class: 'grow' }, el('strong', {}, b.title), el('div', { class: 'muted small' }, t('{s} shapes, {a} arrows · changed {when}', { s: b.shapes, a: b.arrows, when: when(b.modified) })))))),
    el('h4', { class: 'facts-h' }, t('Your files')),
    d.kinds.length
      ? el('div', { class: 'set-list' }, ...d.kinds.map((k) => el('div', { class: 'set-row' },
        el('div', { class: 'grow' }, el('strong', {}, KIND[k.kind] ?? k.kind)), el('span', { class: 'muted small' }, `${files(k.files)} · ${size(k.bytes) || '0 B'}`))))
      : el('p', { class: 'muted small' }, t('No files yet besides the boards.')));
  const danger = el('section', { class: 'set-section' },
    el('h3', {}, t('Remove or delete')),
    el('div', { class: 'set-row' },
      el('div', { class: 'grow' }, el('strong', {}, t('Remove or delete this project')),
        el('div', { class: 'muted small' }, t('Take it off the list, or move its data or the whole folder to the Trash.'))),
      el('button', { class: 'ghost-btn small danger-text', onclick: () => { close(); hooks.deleteProject(); } }, t('Remove or delete…'))));
  body.replaceChildren(details ?? '', el('section', { class: 'set-section', 'data-section': 'instructions' },
    el('h3', {}, t('Instructions for the AI in “{name}”', { name: p.name })),
    el('p', { class: 'muted small' }, t('The AI reads these before every answer in this project. They are kept in the project’s .pboard/instructions.md, and in its history.')),
    area,
    el('div', { class: 'set-row end' }, saved, save)),
  el('section', { class: 'set-section' },
    el('h3', {}, t('What the AI remembers')),
    el('p', { class: 'muted small' }, t('One fact per line. The AI uses them in every answer in this project (.pboard/memory.md).')),
    mem,
    el('div', { class: 'set-row end' }, memSaved, memSave)), danger);

}

// ---------------------------------------------------------------------------
// First-run setup: choose the AI, then the first project.
// ---------------------------------------------------------------------------

let step = 1;
let choice = null; // { kind: 'found', found } | { kind: 'catalog', id } | { kind: 'skip' }

/** The model that is already on the Mac and fits best: a general Qwen model if there is one. */
function bestFound(o) {
  const fits = o.found.filter((f) => f.size < o.ram_gb * 1e9 * 0.45);
  const score = (f) => (/qwen/i.test(f.name) ? 2 : 0) + (/coder|code/i.test(f.name) ? -1 : 0);
  return fits.sort((a, b) => score(b) - score(a) || b.size - a.size)[0] ?? null;
}

export async function maybeSetup() {
  if (hooks.settings().setup_done) return;
  const o = await refresh().catch(() => null);
  if (!o) return;
  if (o.models.length) { hooks.settings().setup_done = true; hooks.saveSettings(); return; }
  // Language first (a choice reloads the window, then setup continues with the AI).
  step = sessionStorage.getItem('patoboard-setup-lang') ? 1 : 0;
  const found = bestFound(o);
  choice = found ? { kind: 'found', found } : { kind: 'catalog', id: o.recommended };
  $('setup').hidden = false;
  renderSetup();
}

function renderSetup() {
  const o = overview;
  const box = $('setup-body');
  if (!o) return;
  const fill = (...nodes) => box.replaceChildren(...nodes.filter(Boolean));
  if (step === 0) {
    const pickLang = (v) => {
      sessionStorage.setItem('patoboard-setup-lang', '1');
      if ((hooks.settings().language || 'en') !== v) hooks.setLanguage(v);
      else { step = 1; renderSetup(); }
    };
    fill(
      el('span', { class: 'duck big-duck', 'aria-hidden': 'true' }),
      el('p', { class: 'step' }, t('Step {n} of {total}', { n: 1, total: 3 })),
      el('h1', {}, 'Choose your language · اختر لغتك · Elige tu idioma · Choisissez votre langue'),
      el('div', { class: 'options lang-options', role: 'radiogroup' },
        el('button', { class: 'option', role: 'radio', 'aria-checked': String((hooks.settings().language || 'en') === 'en'), onclick: () => pickLang('en') },
          el('span', { class: 'radio' }), el('span', { class: 'grow' }, el('strong', {}, 'English'), el('span', { class: 'muted small' }, 'Left to right'))),
        el('button', { class: 'option', role: 'radio', dir: 'rtl', 'aria-checked': String(hooks.settings().language === 'ar'), onclick: () => pickLang('ar') },
          el('span', { class: 'radio' }), el('span', { class: 'grow' }, el('strong', {}, 'العربية'), el('span', { class: 'muted small' }, 'من اليمين إلى اليسار'))),
        el('button', { class: 'option', role: 'radio', 'aria-checked': String(hooks.settings().language === 'es'), onclick: () => pickLang('es') },
          el('span', { class: 'radio' }), el('span', { class: 'grow' }, el('strong', {}, 'Español'), el('span', { class: 'muted small' }, 'De izquierda a derecha'))),
        el('button', { class: 'option', role: 'radio', 'aria-checked': String(hooks.settings().language === 'fr'), onclick: () => pickLang('fr') },
          el('span', { class: 'radio' }), el('span', { class: 'grow' }, el('strong', {}, 'Français'), el('span', { class: 'muted small' }, 'De gauche à droite')))),
      el('p', { class: 'muted small' }, t('You can change it any time in Settings → Appearance.')));
  } else if (step === 1) {
    const options = [];
    for (const f of o.found.slice(0, 3)) {
      options.push(option(choice?.kind === 'found' && choice.found.path === f.path, () => (choice = { kind: 'found', found: f }),
        t('Use {name}', { name: prettyModel(f.name) }), t('Already on your computer, {size}. No download.', { size: size(f.size) }),
        f === bestFound(o) ? t('Ready now') : null));
    }
    const rec = o.catalog.find((c) => c.id === o.recommended);
    options.push(option(choice?.kind === 'catalog', () => (choice = { kind: 'catalog', id: rec.id }),
      t('Download {name}', { name: rec.name }), t('{size} from Hugging Face. {note}', { size: size(rec.size), note: t(rec.note) }), t('Best for {gb} GB', { gb: o.ram_gb })));
    options.push(option(choice?.kind === 'skip', () => (choice = { kind: 'skip' }),
      t('Later'), t('Set up the AI any time in Settings. The board works without it.')));
    fill(
      el('span', { class: 'duck big-duck', 'aria-hidden': 'true' }),
      el('p', { class: 'step' }, t('Step {n} of {total}', { n: 2, total: 3 })),
      el('h1', {}, t('Choose the AI')),
      el('p', { class: 'muted' }, t('The AI runs entirely on your computer. Your boards and conversations stay on it.')),
      el('div', { class: 'options', role: 'radiogroup' }, ...options),
      o.engine ? null : el('p', { class: 'muted small' }, t('Patoboard’s AI engine (about 18 MB) will be downloaded too.')),
      el('div', { class: 'actions' }, el('button', { class: 'primary', onclick: setupNext }, t('Continue'))));
  } else {
    const downloading = Object.entries(progress).filter(([, p]) => p.state === 'downloading');
    fill(
      el('span', { class: 'duck big-duck', 'aria-hidden': 'true' }),
      el('p', { class: 'step' }, t('Step {n} of {total}', { n: 3, total: 3 })),
      el('h1', {}, hooks.hasProjects() ? t('You’re all set') : t('Your first project')),
      el('p', { class: 'muted' }, hooks.hasProjects()
        ? t('Ask the AI about your board in the chat on the right.')
        : t('A project is any folder on your computer, for example one on your Desktop.')),
      ...downloading.map(([id, p]) => el('div', { class: 'set-row' },
        el('span', { class: 'grow small' }, id === 'engine' ? t('AI engine') : (o.catalog.find((c) => c.id === id)?.name ?? id)),
        progressBar(id, p))),
      downloading.length ? el('p', { class: 'muted small' }, t('Downloads continue in the background. You can follow them in Settings → AI model.')) : null,
      el('div', { class: 'actions' },
        hooks.hasProjects() ? null : el('button', { class: 'primary', onclick: async () => { await finishSetup(); hooks.chooseFolder(); } }, t('Open a folder…')),
        el('button', { class: hooks.hasProjects() ? 'primary' : 'ghost-btn', onclick: finishSetup }, hooks.hasProjects() ? t('Start') : t('Later'))));
  }
}

function option(checked, pick, title, text, tag) {
  return el('button', { class: 'option', role: 'radio', 'aria-checked': String(checked), onclick: () => { pick(); renderSetup(); } },
    el('span', { class: 'radio' }),
    el('span', { class: 'grow' }, el('strong', {}, title, tag ? el('span', { class: 'pill accent' }, tag) : null), el('span', { class: 'muted small' }, text)));
}

async function setupNext() {
  const o = overview;
  try {
    if (choice.kind === 'found') {
      await invoke('model_add_file', { path: choice.found.path, name: choice.found.name, source: choice.found.source });
    } else if (choice.kind === 'catalog') {
      progress[choice.id] = { done: 0, total: 0, state: 'downloading' };
      await invoke('model_download', { catalog: choice.id, link: null });
    }
    if (choice.kind !== 'skip' && !o.engine) {
      progress.engine = { done: 0, total: 0, state: 'downloading' };
      await invoke('engine_download');
    }
  } catch (e) {
    hooks.status(String(e));
  }
  await refresh().catch(() => {});
  hooks.modelsChanged();
  step = 2;
  renderSetup();
}

async function finishSetup() {
  $('setup').hidden = true;
  hooks.settings().setup_done = true;
  await hooks.saveSettings();
}

export function wire() {
  $('settings-close').addEventListener('click', close);
  $('settings').addEventListener('mousedown', (e) => { if (e.target === $('settings')) close(); });
}
