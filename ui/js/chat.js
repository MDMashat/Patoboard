// The chat panel: messages, the AI's streaming answer, Stop, Regenerate, Edit and Copy.
import { invoke, listen } from './api.js';
import { $, el, icon, ICON, prettyModel } from './dom.js';
import { renderMarkdown } from './md.js';
import { chipify, chip, resolve } from './mention.js';
import { t, language } from './i18n.js';

let hooks = {
  state: () => ({}),          // the app state: { open, boardId, session }
  status() {},
  sessionsChanged() {},       // the session list needs a refresh
  flushBoard: async () => {},
  selected: () => [],
  openSettings() {},
  answered() {},
  showShapes: () => false,  // selects (and flashes) shapes by their labels on the board
  images: async () => [],   // pictures for a model that can see (the selection on the board)
  started() {},             // an answer starts (it may edit the board)
  finished: () => false,    // it ended; returns true if it changed the board
  stopBoard() {},           // Stop: also stop the cursor on the board
  canUndo: () => false,     // the last AI board change can still be undone
  undo() {},                // undo it
};
export function init(h) { hooks = { ...hooks, ...h }; }

/** The answer being written: { request, session, phase, model, reasoning, text } */
let live = null;
/** A failed answer, shown under the question: { session, code, message } */
let failure = null;
/** Index of the user message being edited. */
let editing = null;

export const busy = () => !!live;
const S = () => hooks.state();

// ---------------------------------------------------------------------------
// Asking
// ---------------------------------------------------------------------------

export async function send(text) {
  const st = S();
  if (!st.session || !text.trim() || live) return;
  failure = null;
  try {
    st.session = await invoke('add_message', { id: st.session.id, role: 'user', text, board: st.boardId });
  } catch (e) { hooks.status(String(e)); return; }
  hooks.sessionsChanged();
  render();
  await reply();
}

/** Asks the AI to answer the last question of the session shown. */
async function reply() {
  const st = S();
  if (!st.session || !st.open || !st.boardId || live) return;
  const session = st.session.id;
  failure = null;
  live = { request: 'r' + Date.now().toString(36) + Math.random().toString(36).slice(2, 6), session, phase: 'thinking', reasoning: '', text: '', steps: [], sources: [], detail: null };
  hooks.started();
  render();
  try {
    // The AI reads the board from disk, so unsaved edits are saved first.
    await hooks.flushBoard();
    const updated = await invoke('ai_reply', {
      project: st.open.project.id, session, board: st.boardId,
      selected: hooks.selected(), request: live.request, images: await hooks.images(),
    });
    if (S().session?.id === updated.id) S().session = updated;
  } catch (e) {
    const msg = String(e);
    failure = { session, code: msg === 'NO_MODEL' || msg === 'NO_ENGINE' ? msg : 'ERROR', message: msg };
  } finally {
    live = null;
    hooks.finished();
    hooks.answered();
    hooks.sessionsChanged();
    render();
  }
}

export function stop() {
  if (!live) return;
  for (const run of live.runs || []) if (run.state === 'asking') run.decide(false);
  for (const plan of live.plans || []) if (plan.state === 'asking') plan.decide(false);
  invoke('ai_stop', { request: live.request });
  hooks.stopBoard();
}

/** The board is about to apply these checked calls for the answer `request`. */
export function editsArrived(request, calls) {
  if (!live || live.request !== request) return;
  for (const c of calls) live.steps.push({ call: c.call, step: c.step, state: 'todo' });
  live.phase = 'editing';
  updateLive();
}

/** A step changed: 'doing', 'done' or 'failed'. */
export function stepState(request, call, state) {
  if (!live || live.request !== request) return;
  const s = live.steps.find((x) => x.call === call);
  if (s) { s.state = state; updateLive(); }
}

export const liveRequest = () => live?.request ?? null;

/** The AI asks to run a code file: a card with the code, Run and Don't run. Nothing runs until
 *  you click Run. Resolves with the result for the AI: what it printed, or that you said no. */
export async function askToRun(request, call) {
  if (!live || live.request !== request) return { call: call.call, ok: false, error: 'Not run: the answer was stopped.' };
  stepState(request, call.call, 'doing');
  const code = await invoke('read_text', { rel: call.path }).catch(() => '');
  const run = { call: call.call, path: call.path, code, state: 'asking', output: '', exit: null, sandboxed: false };
  live.runs = [...(live.runs || []), run];
  updateLive();
  const ok = await new Promise((resolve) => { run.decide = resolve; });
  if (!ok) {
    run.state = 'declined';
    updateLive();
    stepState(request, call.call, 'failed');
    return { call: call.call, ok: false, error: 'The user chose not to run it. Don’t run it again unless they ask.' };
  }
  run.state = 'running';
  updateLive();
  try {
    const r = await invoke('run_code_file', { rel: call.path });
    Object.assign(run, { state: 'done', output: r.output, exit: r.exit, ok: r.ok, ms: r.ms, sandboxed: r.sandboxed });
    updateLive();
    stepState(request, call.call, 'done');
    return { call: call.call, ok: true, exit: r.exit ?? -1, output: r.output || '(it printed nothing)' };
  } catch (e) {
    Object.assign(run, { state: 'done', output: String(e), exit: -1, ok: false });
    updateLive();
    stepState(request, call.call, 'failed');
    return { call: call.call, ok: false, error: String(e) };
  }
}

/** The AI's planned board changes, shown before they are made (Settings → Answers):
 *  resolves true for Apply, false for Skip (or Stop). */
export async function askToApply(request, calls) {
  if (!live || live.request !== request) return false;
  const plan = { steps: calls.map((c) => c.step), state: 'asking' };
  live.plans = [...(live.plans || []), plan];
  updateLive();
  const ok = await new Promise((resolve) => { plan.decide = resolve; });
  plan.state = ok ? 'applied' : 'skipped';
  updateLive();
  return ok;
}

function planCard(plan) {
  return el('div', { class: 'run-card plan-card' },
    el('div', { class: 'run-head' }, el('span', { class: 'run-ic' }, '✎'),
      el('strong', {}, plan.state === 'asking' ? t('Make these changes to the board?') : plan.state === 'applied' ? t('Changes made') : t('Changes skipped'))),
    el('ol', { class: 'plan-steps' }, ...plan.steps.map((s) => el('li', { dir: 'auto' }, stepLabel(s)))),
    plan.state === 'asking' ? el('div', { class: 'run-actions' },
      el('button', { class: 'ghost-btn small', onclick: () => plan.decide(false) }, t('Skip')),
      el('button', { class: 'primary small', onclick: () => plan.decide(true) }, t('Apply'))) : null);
}

/** The card for one run: the code, then Run / Don't run, then what it printed. */
function runCard(run) {
  const head = el('div', { class: 'run-head' },
    el('span', { class: 'run-ic' }, '▶'),
    el('strong', {}, run.state === 'asking' ? t('Run {file}?', { file: run.path }) : run.path),
    run.state === 'running' ? el('span', { class: 'muted small' }, t('Running…')) : null,
    run.state === 'declined' ? el('span', { class: 'tag' }, t('Not run')) : null,
    run.state === 'done' ? el('span', { class: 'tag' + (run.ok ? '' : ' bad') }, run.exit == null ? t('Stopped') : run.ok ? t('Done in {s} s', { s: ((run.ms || 0) / 1000).toFixed(1) }) : t('Failed (exit {n})', { n: run.exit })) : null);
  const code = el('details', { class: 'run-code', open: run.state === 'asking' },
    el('summary', {}, t('The code')), el('pre', { dir: 'ltr' }, run.code || t('(the file could not be read)')));
  const parts = [head, code];
  if (run.state === 'asking') {
    const mac = document.documentElement.dataset.platform === 'mac';
    parts.push(el('p', { class: 'muted small' }, mac
      ? t('It runs in the project folder for at most {s} seconds, with no network, and can only change files inside the project.', { s: S().settings?.code_timeout || 30 })
      : t('It runs in the project folder for at most {s} seconds. Only run code you are happy to run on this computer.', { s: S().settings?.code_timeout || 30 })),
      el('div', { class: 'run-actions' },
        el('button', { class: 'ghost-btn small', onclick: () => run.decide(false) }, t('Don’t run')),
        el('button', { class: 'primary small', onclick: () => run.decide(true) }, t('Run'))));
  }
  if (run.state === 'done') parts.push(el('pre', { class: 'run-output', dir: 'ltr' }, run.output || t('(it printed nothing)')));
  return el('div', { class: 'run-card' }, ...parts);
}

async function regenerate(index) {
  const st = S();
  if (live) return;
  st.session = await invoke('truncate_session', { id: st.session.id, keep: index });
  await reply();
}

/** Whether message `i` is after the last "new topic" divider. */
function inCurrentTopic(i, all) {
  for (let k = all.length - 1; k > i; k--) if (all[k].role === 'topic') return false;
  return true;
}

/** Deletes a message: a question with its answer, or an answer alone. */
async function deleteMessage(index) {
  const st = S();
  if (live || !st.session) return;
  const all = st.session.messages;
  let count = 1;
  if (all[index]?.role === 'user') {
    while (index + count < all.length && all[index + count].role === 'assistant') count++;
  }
  st.session = await invoke('delete_messages', { id: st.session.id, start: index, count }).catch((e) => { hooks.status(String(e)); return st.session; });
  hooks.sessionsChanged();
  render();
}

async function resend(index, text) {
  const st = S();
  if (live || !text.trim() || !inCurrentTopic(index, st.session.messages)) return;
  editing = null;
  st.session = await invoke('truncate_session', { id: st.session.id, keep: index });
  await send(text);
}

async function copy(text) {
  try { await navigator.clipboard.writeText(text); hooks.status(t('Copied')); }
  catch { hooks.status(t('Could not copy')); }
}

listen('ai-status', (p) => {
  if (!live || p.request !== live.request) return;
  live.phase = p.state;
  live.model = p.model;
  live.detail = p.detail ?? null;
  live.site = p.site ?? null;
  updateLive();
});
listen('ai-source', (p) => {
  if (!live || p.request !== live.request || live.sources.includes(p.rel)) return;
  live.sources.push(p.rel);
  updateLive();
});
listen('ai-delta', (p) => {
  if (!live || p.request !== live.request) return;
  live.reasoning = p.reasoning || '';
  live.text = p.text || '';
  if (live.text) live.phase = 'writing';
  updateLive();
});

// ---------------------------------------------------------------------------
// Showing
// ---------------------------------------------------------------------------

const STARTERS = () => [t('Summarize this board'), t('What is missing in this flow?'), t('What should I do next?')];

export function render() {
  const st = S();
  const s = st.session;
  const list = $('messages');
  const input = $('chat-input');
  const last = s?.messages.at(-1);
  $('new-topic').disabled = !last || last.role === 'topic' || !!live;
  renderMeter();
  input.disabled = !s;
  renderComposer();

  if (!s) {
    list.replaceChildren(el('div', { class: 'note' }, t('Open a project to start.')));
    return;
  }
  const out = s.messages.map((m, i) => turn(m, i, s.messages));
  // Auto-compact: the AI sees a summary of the messages above this line.
  if (s.compacted > 0 && s.compact && s.compacted <= s.messages.length) {
    out.splice(s.compacted, 0, el('details', { class: 'compact-divider' },
      el('summary', { title: t('The AI sees a summary of the messages above, to save memory') },
        el('span', {}, t('Earlier messages summarised'))),
      el('div', { class: 'compact-text', dir: 'auto' }, s.compact)));
  }
  const mine = (x) => x && x.session === s.id;
  if (mine(live)) out.push(liveTurn());
  else if (mine(failure)) out.push(failureCard());
  else if (s.messages.length && s.messages.at(-1).role === 'user' && !live) {
    out.push(el('div', { class: 'note' }, t('This question has no answer yet. '),
      el('button', { class: 'link-btn', onclick: reply }, t('Answer it'))));
  }
  if (!s.messages.length || s.messages.at(-1).role === 'topic') {
    out.push(el('div', { class: 'chat-hello' }, el('span', { class: 'duck big' }), el('strong', {}, t('What should we work on?'))));
    out.push(el('div', { class: 'starters' }, el('span', {}, t('Try asking')),
      ...STARTERS().map((q) => el('button', { class: 'starter', disabled: !!live, onclick: () => send(q) }, q))));
  }
  const atBottom = list.scrollHeight - list.scrollTop - list.clientHeight < 40;
  list.replaceChildren(...out);
  if (atBottom || mine(live) || !list.dataset.session || list.dataset.session !== s.id) list.scrollTop = list.scrollHeight;
  list.dataset.session = s.id;
}

function renderComposer() {
  const st = S();
  const input = $('chat-input');
  const btn = $('send');
  const streaming = live && live.session === st.session?.id;
  btn.classList.toggle('stop', !!streaming);
  btn.replaceChildren(icon(streaming ? ICON.stop : ICON.send));
  btn.setAttribute('aria-label', streaming ? t('Stop the answer') : t('Send'));
  btn.title = streaming ? t('Stop (Esc)') : t('Send (↵)');
  btn.disabled = !st.session || (!streaming && (!!live || !input.value.trim()));
}
export { renderComposer };

function actions(...buttons) {
  return el('div', { class: 'msg-actions' }, ...buttons.filter(Boolean));
}
function action(label, path, onclick) {
  return el('button', { class: 'icon-btn small', title: label, 'aria-label': label, onclick }, icon(path));
}

function turn(m, i, all) {
  if (m.role === 'topic') {
    return el('div', { class: 'topic-divider', role: 'separator', title: t('The AI starts fresh from here') }, el('span', {}, m.text || t('New topic')));
  }
  if (m.role === 'user') {
    if (editing === i) {
      const area = el('textarea', { class: 'edit-area', rows: '3' });
      area.value = m.text;
      queueMicrotask(() => { area.focus(); area.setSelectionRange(area.value.length, area.value.length); });
      area.addEventListener('keydown', (e) => {
        if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) { e.preventDefault(); resend(i, area.value); }
        if (e.key === 'Escape') { e.stopPropagation(); editing = null; render(); }
      });
      return el('div', { class: 'turn user editing' }, area,
        el('div', { class: 'edit-actions' },
          el('button', { class: 'ghost-btn small', onclick: () => { editing = null; render(); } }, t('Cancel')),
          el('button', { class: 'primary small', onclick: () => resend(i, area.value) }, t('Send'))),
        el('p', { class: 'muted small' }, t('Sending replaces this question and everything after it.')));
    }
    return el('div', { class: 'turn user' },
      chipify(el('div', { class: 'msg user', dir: 'auto' }, m.text)),
      actions(
        action(t('Copy'), ICON.copy, () => copy(m.text)),
        // Only in the current topic: sending again removes what came after, and older topics stay.
        live || !inCurrentTopic(i, all) ? null : action(t('Edit and send again'), ICON.edit, () => { editing = i; render(); }),
        live ? null : action(all[i + 1]?.role === 'assistant' ? t('Delete the question and its answer') : t('Delete message'), ICON.trash, () => deleteMessage(i))));
  }
  const isLast = i === all.length - 1;
  const body = el('div', { class: 'msg assistant md-chat', dir: 'auto' });
  // A bare "Done." says nothing: one line says what changed instead.
  const bare = m.edits?.length && /^\s*(all )?(done|finished|ok|okay|تم|تمّ|انتهيت|تم ذلك)[.!،]*\s*$/i.test(m.text);
  body.innerHTML = renderMarkdown(bare ? whatChanged(m.edits) : m.text);
  chipify(body);
  const card = m.edits?.length
    ? editsCard(m.edits.map((step) => ({ step, state: 'done' })), { undo: isLast && !live && hooks.canUndo() })
    : null;
  return el('div', { class: 'turn assistant' },
    aiName(m.model),
    card,
    body,
    sourcesRow(m.sources),
    el('div', { class: 'msg-foot' },
      m.stopped ? el('span', { class: 'tag' }, t('Stopped')) : null,
      actions(
        action(t('Copy'), ICON.copy, () => copy(m.text)),
        isLast && !live ? action(t('Write a new answer'), ICON.retry, () => regenerate(i)) : null,
        live ? null : action(t('Delete the answer'), ICON.trash, () => deleteMessage(i)))));
}

function aiName(model) {
  return el('div', { class: 'ai-name' },
    el('span', { class: 'av' }, el('span', { class: 'duck' })),
    el('bdi', {}, prettyModel(model)));
}

/** "Added 3 shapes, connected 2 and renamed 1." from the steps of an answer. */
function whatChanged(steps) {
  const n = { add: 0, connect: 0, rename: 0, colour: 0, move: 0, del: 0, board: 0 };
  for (const s of steps) {
    const shapes = /^Draw a diagram of (\d+) shapes/.exec(s) || /^Draw (\d+) (?:connected )?steps/.exec(s) || /from Wikidata \((\d+) people\)$/.exec(s);
    if (shapes) n.add += Number(shapes[1]);
    else if (s.startsWith('Add ')) n.add++;
    else if (s.startsWith('Connect ')) n.connect++;
    else if (s.startsWith('Rename ')) n.rename++;
    else if (s.startsWith('Colour ')) n.colour++;
    else if (s.startsWith('Move ')) n.move++;
    else if (s.startsWith('Delete ')) n.del++;
    else if (s.startsWith('Open ')) n.board++;
  }
  const parts = [
    n.add && t(n.add === 1 ? 'added 1 shape' : 'added {n} shapes', { n: n.add }),
    n.connect && t(n.connect === 1 ? 'connected 1 arrow' : 'connected {n} arrows', { n: n.connect }),
    n.rename && t('renamed {n}', { n: n.rename }),
    n.colour && t('recoloured {n}', { n: n.colour }),
    n.move && t('moved {n}', { n: n.move }),
    n.del && t('deleted {n}', { n: n.del }),
    n.board && t('opened {n} as a new board', { n: n.board }),
  ].filter(Boolean);
  if (!parts.length) return t('Changed the board.');
  const text = parts.join(t(', '));
  return text.charAt(0).toUpperCase() + text.slice(1) + '.';
}

const POS_AR = { below: 'أسفل', above: 'أعلى', 'left of': 'يسار', 'right of': 'يمين', 'next to': 'بجانب' };
const COLOR_AR = { yellow: 'بالأصفر', orange: 'بالبرتقالي', red: 'بالأحمر', pink: 'بالوردي', purple: 'بالبنفسجي', blue: 'بالأزرق', green: 'بالأخضر', gray: 'بالرمادي', white: 'بالأبيض' };
/** A step label in the app's language (Rust writes them in English). */
const KIND_AR_NOUN = { 'freehand drawing': 'الرسم الحر', circle: 'الدائرة', ellipse: 'الشكل البيضاوي', 'decision diamond': 'معيّن القرار', 'sticky note': 'الملاحظة اللاصقة', rectangle: 'المستطيل', 'rounded rectangle': 'المستطيل', triangle: 'المثلث', hexagon: 'السداسي', cylinder: 'الأسطوانة', cloud: 'السحابة', person: 'الشخص', image: 'الصورة', text: 'النص' };
const KIND_AR = { rectangle: 'مستطيلًا', rounded: 'مستطيلًا مدوّرًا', ellipse: 'شكلًا بيضاويًا', circle: 'دائرة', decision: 'معيّن قرار', sticky: 'ملاحظة لاصقة',
  text: 'نصًا', triangle: 'مثلثًا', hexagon: 'سداسيًا', cylinder: 'أسطوانة', cloud: 'سحابة', parallelogram: 'متوازي أضلاع', document: 'مستندًا', person: 'شخصًا',
  subprocess: 'عملية فرعية', manual_input: 'إدخالًا يدويًا', delay: 'انتظارًا', data_store: 'مخزن بيانات', multi_document: 'عدة مستندات', card: 'بطاقة',
  folder: 'مجلدًا', cube: 'مكعبًا', callout: 'فقاعة تعليق', step: 'مرحلة', block_arrow: 'سهمًا كبيرًا', trapezoid: 'شبه منحرف', star: 'نجمة' };
export function stepLabel(step) {
  if (language() !== 'ar') return step;
  const q = (s) => s.replace(/“/g, '«').replace(/”/g, '»').replace(/^a shape$/, 'شكل').replace(/^the (.+)$/, (m, k) => KIND_AR_NOUN[k] ?? m);
  const rules = [
    [/^Add “(.+)” (below|above|left of|right of|next to) (.+)$/, (m) => `أضف «${m[1]}» ${POS_AR[m[2]]} ${q(m[3])}`],
    [/^Add “(.+)”$/, (m) => `أضف «${m[1]}»`],
    [/^Connect (.+) → (.+)$/, (m) => `اربط ${q(m[1])} بـ ${q(m[2])}`],
    [/^Rename (.+) to “(.*)”$/, (m) => `أعد تسمية ${q(m[1])} إلى «${m[2]}»`],
    [/^Insert “(.+)” after (.+)$/, (m) => `أدرج «${m[1]}» بعد ${q(m[2])}`],
    [/^Make (.+) a (.+)$/, (m) => `اجعل ${q(m[1])} ${KIND_AR[m[2]] ?? KIND_AR[{ 'rounded box': 'rounded', box: 'rectangle', 'sticky note': 'sticky', 'decision diamond': 'decision' }[m[2]]] ?? m[2]}`],
    [/^Colour (.+) (\w+)$/, (m) => `لوّن ${q(m[1])} ${COLOR_AR[m[2]] ?? m[2]}`],
    [/^Move (.+) (below|above|left of|right of) (.+)$/, (m) => `انقل ${q(m[1])} ${POS_AR[m[2]]} ${q(m[3])}`],
    [/^Draw the family tree of “(.+)” from Wikidata \((\d+) people\)$/, (m) => `ارسم شجرة عائلة «${m[1]}» من ويكي بيانات (${m[2]} شخصًا)`],
    [/^Draw a diagram of (\d+) shapes and (\d+) arrows$/, (m) => `ارسم مخططًا من ${m[1]} أشكال و${m[2]} أسهم`],
    [/^Draw (\d+) steps from (.+)$/, (m) => `ارسم ${m[1]} خطوات من ${m[2]}`],
    [/^Draw (\d+) connected steps$/, (m) => `ارسم ${m[1]} خطوات متصلة`],
    [/^Open (.+) as its own board$/, (m) => `افتح ${q(m[1])} كلوحة مستقلة`],
    [/^Restyle the whole board$/, () => 'غيّر نمط اللوحة كلها'],
    [/^Restyle all shapes$/, () => 'غيّر نمط كل الأشكال'],
    [/^Restyle all arrows$/, () => 'غيّر نمط كل الأسهم'],
    [/^Restyle (.+)$/, (m) => `غيّر نمط ${m[1].split(', ').map(q).join('، ')}`],
    [/^Delete the arrow$/, () => 'احذف السهم'],
    [/^Delete (.+)$/, (m) => `احذف ${q(m[1])}`],
  ];
  for (const [re, f] of rules) { const m = re.exec(step); if (m) return f(m); }
  return step;
}

/** The shape names a step mentions (“…”), to find them on the board. */
const namesIn = (step) => [...step.matchAll(/“([^”]+)”/g)].map((m) => m[1]);

/** The "Board edits" card: each step done, in progress, next, or failed. */
function editsCard(steps, { liveCard = false, undo = false } = {}) {
  const done = steps.filter((s) => s.state === 'done').length;
  const doing = steps.findIndex((s) => s.state === 'doing');
  const mark = { done: ICON.check, failed: ICON.close };
  return el('div', { class: 'edits-card' + (liveCard ? ' live' : '') },
    el('div', { class: 'edits-head' },
      liveCard ? el('span', { class: 'live-dot' }) : null,
      el('span', { class: 'grow-text' }, t('Board edits')),
      el('span', { class: 'muted small' }, liveCard && doing >= 0 ? t('Step {n} of {total}', { n: doing + 1, total: steps.length }) : t('{n} done', { n: done }))),
    el('ol', { class: 'steps' }, ...steps.map((s) => {
      const names = s.state === 'done' ? namesIn(s.step) : [];
      // A done step that names shapes selects them on the board.
      return el('li', { class: 'step ' + s.state + (names.length ? ' pickable' : ''),
        title: names.length ? t('Show on the board') : null,
        onclick: names.length ? () => { if (!hooks.showShapes(names)) hooks.status(t('Those shapes are not on this board')); } : null },
      el('span', { class: 'st' }, mark[s.state] ? icon(mark[s.state]) : null),
      el('bdi', {}, stepLabel(s.step)));
    })),
    undo ? el('div', { class: 'edits-foot' },
      el('button', { class: 'btn-soft', onclick: () => { hooks.undo(); render(); } }, icon('<path d="M9 14L4 9l5-5"></path><path d="M4 9h10a6 6 0 010 12h-3"></path>'), t('Undo AI changes'))) : null);
}

/** "Used: spec.pdf · pricing.md": the files an answer is based on. */
function sourcesRow(rels) {
  if (!rels?.length) return null;
  return el('div', { class: 'sources' }, el('span', { class: 'muted small' }, t('Used')),
    ...rels.map((rel) => {
      if (/^https?:\/\//.test(rel)) return webChip(rel, refNumber(rel), references(S().session).find((r) => r.url === rel));
      if (rel.startsWith('memory:')) {
        return el('button', { type: 'button', class: 'file-chip memory-chip', title: t('Saved in the project’s memory (Settings → Project)'),
          onclick: () => hooks.openSettings('project') },
        el('span', { class: 'kind k-memory' }, '✓'), el('bdi', {}, t('Remembered: {fact}', { fact: rel.slice(7) })));
      }
      const f = resolve(rel);
      return f ? chip(f) : el('span', { class: 'tag' }, rel);
    }));
}

/** A web page the answer used: its site and title; a click opens it in the browser. */
function webChip(url, n, ref) {
  let host = url, title = '';
  try {
    const u = new URL(url);
    host = u.hostname.replace(/^www\./, '');
    title = decodeURIComponent(u.pathname.split('/').pop() || '').replace(/_/g, ' ');
  } catch { /* shown as it is */ }
  const wiki = /wikipedia\.org$/.test(host);
  const article = ref?.kind === 'article';
  const wikidata = ref?.kind === 'wikidata' || /wikidata\.org$/.test(host);
  if ((article || wikidata) && ref?.title) title = ref.title;
  return el('button', { type: 'button', class: 'file-chip web-chip' + (ref?.removed ? ' removed' : ''), title: ref?.removed ? t('Deleted from this board’s references') : url,
    onclick: () => invoke('open_url', { url }).catch(() => {}) },
    el('span', { class: 'kind k-web' }, wiki ? 'W' : wikidata ? 'D' : article ? '§' : '↗'),
    n ? el('span', { class: 'ref-n' }, `[${n}]`) : null,
    el('bdi', {}, title && (wiki || article || wikidata) ? title : host));
}

/** The web pages and links a conversation used, in the order first used: [1] is the first.
 *  The AI numbers its citations the same way (ai.rs `references`). */
export function references(session) {
  const out = (session?.refs ?? []).map((r) => ({ ...r }));
  for (const m of session?.messages ?? []) {
    for (const src of m.sources ?? []) {
      if (/^https?:\/\//.test(src) && !out.some((r) => r.url === src)) out.push({ url: src, at: m.at, kind: 'web' });
    }
  }
  return out;
}
function refNumber(url) {
  const i = references(S().session).findIndex((r) => r.url === url);
  return i < 0 ? 0 : i + 1;
}

// ---------------------------------------------------------------------------
// How much of the model's memory the conversation uses
// ---------------------------------------------------------------------------

const PART_NAMES = () => ({
  Instructions: t('Instructions'), Board: t('Board'), Files: t('Files'), Wikipedia: t('Sources looked up'), Memory: t('Memory'),
  'Summary of earlier messages': t('Summary of earlier messages'), Conversation: t('Conversation'), Question: t('Question'),
  'Board edits and tool results': t('Board edits and tool results'),
});
const fmt = (n) => n >= 10000 ? `${(n / 1000).toFixed(n >= 100000 ? 0 : 1)}K` : n.toLocaleString();

/** The last answer that says what it used, in what the AI sees now (after the last topic). */
function lastUsage(s) {
  if (!s) return null;
  for (let i = s.messages.length - 1; i >= 0; i--) {
    const m = s.messages[i];
    if (m.role === 'topic') return null;
    if (m.usage) return m.usage;
  }
  return null;
}

function renderMeter() {
  const btn = $('ctx-meter');
  if (!btn) return;
  const s = S().session;
  const u = lastUsage(s);
  btn.hidden = !u;
  if (!u) return;
  const used = u.prompt + u.completion;
  const pct = Math.min(100, Math.round((used / u.ctx) * 100));
  btn.style.setProperty('--p', pct);
  btn.classList.toggle('warn', pct >= 70);
  btn.classList.toggle('full', pct >= 90);
  const label = t('{pct}% of the model’s memory used ({used} of {ctx} tokens)', { pct, used: fmt(used), ctx: fmt(u.ctx) });
  btn.title = label;
  btn.setAttribute('aria-label', label);
  btn.querySelector('.ctx-pct').textContent = `${pct}%`;
}

function meterPopover() {
  const old = document.getElementById('ctx-pop');
  if (old) { old.remove(); return; }
  const s = S().session;
  const u = lastUsage(s);
  if (!u) return;
  const used = u.prompt + u.completion;
  const names = PART_NAMES();
  const parts = [...u.parts.filter((p) => p.tokens > 0), { name: 'Answer', tokens: u.completion }];
  names.Answer = t('The answer');
  const max = Math.max(...parts.map((p) => p.tokens), 1);
  const all = (s?.messages ?? []).reduce((sum, m) => sum + (m.usage?.total ?? 0), 0);
  const answers = (s?.messages ?? []).filter((m) => m.usage).length;
  const pop = el('div', { class: 'ctx-pop glass', id: 'ctx-pop', role: 'dialog', 'aria-label': t('Tokens') },
    el('div', { class: 'ctx-pop-head' },
      el('strong', {}, t('Model memory')),
      el('span', { class: 'muted small' }, t('{used} of {ctx} tokens', { used: fmt(used), ctx: fmt(u.ctx) }))),
    el('div', { class: 'ctx-bar' }, el('span', { style: `width:${Math.min(100, (used / u.ctx) * 100)}%` })),
    el('div', { class: 'muted small' }, t('What the last answer used:')),
    el('div', { class: 'ctx-parts' }, ...parts.map((p) => el('div', { class: 'ctx-part' },
      el('span', { class: 'ctx-name' }, names[p.name] ?? p.name),
      el('span', { class: 'ctx-track' }, el('span', { style: `width:${(p.tokens / max) * 100}%` })),
      el('span', { class: 'ctx-n' }, fmt(p.tokens))))),
    el('div', { class: 'muted small ctx-foot' },
      t('This answer processed {n} tokens in all (each step re-reads the prompt).', { n: fmt(u.total || used) }), el('br'),
      t('This board’s conversation: {n} tokens over {a} answers.', { n: fmt(all), a: answers })));
  document.body.append(pop);
  const r = $('ctx-meter').getBoundingClientRect();
  const w = pop.offsetWidth;
  pop.style.left = `${Math.max(8, Math.min(window.innerWidth - w - 8, r.right - w))}px`;
  pop.style.top = `${Math.max(8, r.top - pop.offsetHeight - 8)}px`;
  const close = (e) => {
    if (e.type === 'keydown' && e.key !== 'Escape') return;
    if (e.type === 'pointerdown' && (pop.contains(e.target) || $('ctx-meter').contains(e.target))) return;
    pop.remove();
    document.removeEventListener('pointerdown', close, true);
    document.removeEventListener('keydown', close, true);
  };
  document.addEventListener('pointerdown', close, true);
  document.addEventListener('keydown', close, true);
}
$('ctx-meter')?.addEventListener('click', meterPopover);

function liveTurn() {
  const node = el('div', { class: 'turn assistant live', id: 'live-turn' });
  fillLive(node);
  return node;
}

/** Whether a line is written right to left: its first letter is Arabic (or Hebrew). */
function writesRtl(text) {
  const m = /[\p{L}]/u.exec(text || '');
  return !!m && /[\u0590-\u08FF\uFB1D-\uFDFF\uFE70-\uFEFF]/.test(m[0]);
}

function fillLive(node) {
  const parts = [aiName(live.model)];
  if (live.steps.length) parts.push(editsCard(live.steps, { liveCard: true }));
  for (const plan of live.plans || []) parts.push(planCard(plan));
  for (const run of live.runs || []) parts.push(runCard(run));
  const doing = { reading: 'Reading', searching: 'Searching the project’s files', web: 'Searching sources' }[live.phase];
  if (doing && !live.text) {
    parts.push(el('div', { class: 'thinking' }, el('span', { class: 'duck bob' }),
      live.phase === 'web' ? t('Searching {site} for “{q}”…', { site: live.site ?? 'Wikipedia', q: live.detail ?? '' })
        : live.phase === 'reading' ? t('Reading {name}…', { name: live.detail ?? t('a file') }) : live.detail ? t('Searching the project’s files for “{q}”…', { q: live.detail }) : t('Searching the project’s files…')));
  }
  if (live.phase === 'looking') {
    parts.push(el('div', { class: 'thinking' }, el('span', { class: 'duck bob' }),
      t('{model} is looking at the picture…', { model: live.model ? prettyModel(live.model) : t('The image model') })));
  } else if (live.phase === 'compacting') {
    parts.push(el('div', { class: 'thinking' }, el('span', { class: 'duck bob' }),
      t('This conversation is long: summarising its older part so it can go on…')));
  } else if (live.phase === 'planning' && !live.text) {
    parts.push(el('div', { class: 'thinking' }, el('span', { class: 'duck bob' }), t('Planning the diagram…')));
  } else if (live.phase === 'loading') {
    parts.push(el('div', { class: 'thinking' }, el('span', { class: 'duck bob' }),
      t('Loading {model}… the first answer takes a few seconds', { model: live.model ? prettyModel(live.model) : t('the model') })));
  } else if (live.phase === 'editing' && live.steps.some((s) => s.state !== 'done' && s.state !== 'failed')) {
    // The card shows what is happening.
  } else if (!live.text && !doing) {
    parts.push(el('div', { class: 'thinking' }, el('span', { class: 'duck bob' }),
      live.steps.length ? t('Checking the board…') : live.reasoning ? t('Thinking…') : t('Reading the board…')));
  }
  if (live.reasoning) {
    const d = el('details', { class: 'reasoning', open: !live.text },
      el('summary', {}, live.text ? t('Thought it through') : t('Thinking…')),
      el('div', { class: 'reasoning-text', dir: 'auto' }, live.reasoning));
    parts.push(d);
  }
  if (live.text) {
    const body = el('div', { class: 'msg assistant md-chat', dir: 'auto' });
    body.innerHTML = renderMarkdown(live.text);
    chipify(body);
    // The caret goes at the end of the last line, inside its paragraph or list item.
    let tail = body;
    // Only into blocks (paragraph, list, item): inside bold or a link it would sit mid-line.
    const BLOCKS = ['P', 'UL', 'OL', 'LI', 'BLOCKQUOTE', 'DIV', 'H1', 'H2', 'H3', 'H4', 'H5', 'H6', 'TABLE', 'TBODY', 'TR', 'TD', 'TH'];
    while (tail.lastElementChild && BLOCKS.includes(tail.lastElementChild.tagName)) tail = tail.lastElementChild;
    // The duck writes: it swims along at the end of the text, facing the way the message is
    // written (the message box takes its direction from its first letter, dir="auto"). The duck
    // image faces left, as in Arabic; left-to-right text turns it round.
    tail.append(el('span', { class: 'duck caret-duck' + (writesRtl(body.textContent) ? '' : ' ltr'), 'aria-hidden': 'true' }));
    parts.push(body);
  }
  if (live.sources.length) parts.push(sourcesRow(live.sources));
  node.replaceChildren(...parts);
}

function updateLive() {
  const node = $('live-turn');
  if (!node) { render(); return; }
  const list = $('messages');
  const atBottom = list.scrollHeight - list.scrollTop - list.clientHeight < 60;
  // Keep a reasoning block the user opened or closed as they left it.
  const det = node.querySelector('details');
  const userToggled = det && det.dataset.touched;
  fillLive(node);
  if (userToggled) {
    const d = node.querySelector('details');
    if (d) { d.open = det.open; d.dataset.touched = '1'; }
  }
  // Only a click counts as yours (setting `open` in code also fires "toggle").
  node.querySelector('details summary')?.addEventListener('click', (e) => { e.currentTarget.parentElement.dataset.touched = '1'; }, { once: true });
  renderComposer();
  if (atBottom) list.scrollTop = list.scrollHeight;
}

function failureCard() {
  const f = failure;
  if (f.code === 'NO_MODEL') {
    return el('div', { class: 'ai-card' },
      el('strong', {}, t('Choose an AI model')),
      el('p', {}, t('Your question is saved. Pick a model in Settings, and the AI will answer it.')),
      el('div', { class: 'row-btns' },
        el('button', { class: 'primary small', onclick: () => hooks.openSettings('ai') }, t('Set up the AI')),
        el('button', { class: 'ghost-btn small', onclick: reply }, t('Try again'))));
  }
  if (f.code === 'NO_ENGINE') {
    return el('div', { class: 'ai-card' },
      el('strong', {}, t('The AI engine is missing')),
      el('p', {}, t('Patoboard needs llama.cpp to run models. It is a small download.')),
      el('div', { class: 'row-btns' },
        el('button', { class: 'primary small', onclick: () => hooks.openSettings('ai') }, t('Get it in Settings')),
        el('button', { class: 'ghost-btn small', onclick: reply }, t('Try again'))));
  }
  return el('div', { class: 'ai-card error' },
    el('strong', {}, t('The AI could not answer')),
    el('p', {}, f.message),
    el('div', { class: 'row-btns' }, el('button', { class: 'primary small', onclick: reply }, t('Try again'))));
}

/** Called when the session shown changes. */
export function sessionChanged() {
  editing = null;
}
