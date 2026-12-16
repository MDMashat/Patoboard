// Voice input: records from the microphone, turns the sound into 16 kHz mono samples (what
// Whisper reads) and asks Rust to write it out. Nothing leaves the Mac.
import { invoke } from './api.js';
import { el, icon } from './dom.js';
import { t } from './i18n.js';

const MIC = '<rect x="9" y="3" width="6" height="11" rx="3"></rect><path d="M5 11a7 7 0 0014 0M12 18v3"></path>';
const STOP = '<rect x="7" y="7" width="10" height="10" rx="2"></rect>';

/** Starts recording. Resolves to { stop(): Promise<base64 PCM>, cancel() }. */
async function record() {
  const stream = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true } });
  const ctx = new AudioContext();
  const source = ctx.createMediaStreamSource(stream);
  // ScriptProcessor is old but works everywhere (WebKit included) and is enough for speech.
  const proc = ctx.createScriptProcessor(4096, 1, 1);
  const chunks = [];
  proc.onaudioprocess = (e) => chunks.push(new Float32Array(e.inputBuffer.getChannelData(0)));
  source.connect(proc);
  proc.connect(ctx.destination);
  const finish = () => { proc.disconnect(); source.disconnect(); stream.getTracks().forEach((tr) => tr.stop()); ctx.close(); };
  return {
    cancel: finish,
    async stop() {
      finish();
      const length = chunks.reduce((n, c) => n + c.length, 0);
      if (!length) return '';
      const all = new Float32Array(length);
      let at = 0;
      for (const c of chunks) { all.set(c, at); at += c.length; }
      // Resampled to 16 kHz by the browser's own audio engine.
      const outLen = Math.ceil(length * 16000 / ctx.sampleRate);
      const off = new OfflineAudioContext(1, outLen, 16000);
      const buf = off.createBuffer(1, length, ctx.sampleRate);
      buf.copyToChannel(all, 0);
      const src = off.createBufferSource();
      src.buffer = buf;
      src.connect(off.destination);
      src.start();
      const rendered = (await off.startRendering()).getChannelData(0);
      const pcm = new Int16Array(rendered.length);
      for (let i = 0; i < rendered.length; i++) pcm[i] = Math.max(-1, Math.min(1, rendered[i])) * 0x7fff;
      const bytes = new Uint8Array(pcm.buffer);
      let bin = '';
      for (let i = 0; i < bytes.length; i += 0x8000) bin += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
      return btoa(bin);
    },
  };
}

/** A microphone button that types what you say into `input`.
 *  `onMissing()` is called when no speech model is downloaded yet. */
export function micButton(input, { onMissing = () => {}, status = () => {} } = {}) {
  let rec = null;
  let timer = null;
  let started = 0;
  const label = el('span', { class: 'mic-time' });
  const btn = el('button', { type: 'button', class: 'mic', title: t('Speak (Arabic or English)'), 'aria-label': t('Voice input') }, icon(MIC), label);

  const setState = (s) => {
    btn.dataset.state = s;
    btn.replaceChildren(icon(s === 'recording' ? STOP : MIC), label);
    btn.title = s === 'recording' ? t('Stop and write it out') : s === 'busy' ? t('Writing out what you said…') : t('Speak (Arabic or English)');
    btn.disabled = s === 'busy';
    if (s !== 'recording') { clearInterval(timer); label.textContent = ''; }
  };

  const insert = (text) => {
    if (!text) return;
    const a = input.selectionStart ?? input.value.length, b = input.selectionEnd ?? a;
    const before = input.value.slice(0, a), after = input.value.slice(b);
    const glue = before && !/\s$/.test(before) ? ' ' : '';
    input.value = before + glue + text + after;
    const caret = (before + glue + text).length;
    input.setSelectionRange(caret, caret);
    input.dispatchEvent(new Event('input'));
    input.focus();
  };

  btn.addEventListener('click', async () => {
    if (btn.dataset.state === 'recording') {
      setState('busy');
      try {
        const pcm = await rec.stop();
        rec = null;
        const text = await invoke('transcribe', { pcm, language: null });
        insert(text);
        if (!text) status(t('Nothing was heard'));
      } catch (err) {
        if (String(err) === 'NO_SPEECH_MODEL') onMissing();
        else status(String(err));
      } finally { setState('idle'); }
      return;
    }
    // Checked first, so you don't talk for nothing.
    const sp = await invoke('speech_overview').catch(() => null);
    if (sp && !sp.active) { onMissing(); return; }
    try {
      rec = await record();
    } catch (err) {
      status(t('The microphone is not available: {why}', { why: err.message || String(err) }));
      return;
    }
    started = Date.now();
    setState('recording');
    timer = setInterval(() => {
      const s = Math.floor((Date.now() - started) / 1000);
      label.textContent = `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
      if (s >= 120) btn.click(); // two minutes at most per recording
    }, 250);
  });
  setState('idle');
  return btn;
}
