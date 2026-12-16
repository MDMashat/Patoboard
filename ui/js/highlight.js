// A small syntax highlighter for code previews and code blocks in chat answers.
// It works offline and escapes everything, so file contents can never inject HTML.
// Tokens: comments, strings, numbers, keywords, types, functions, tags and attributes.

const esc = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');

const KW = {
  rust: 'as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type unsafe use where while',
  js: 'as async await break case catch class const continue debugger default delete do else export extends false finally for from function get if import in instanceof let new null of return set static super switch this throw true try typeof undefined var void while with yield interface type enum implements private protected public readonly declare namespace abstract',
  py: 'and as assert async await break class continue def del elif else except False finally for from global if import in is lambda None nonlocal not or pass raise return self True try while with yield match case',
  go: 'break case chan const continue default defer else fallthrough false for func go goto if import interface map nil package range return select struct switch true type var',
  c: 'auto break case char class const continue default delete do double else enum extern false float for friend goto if inline int long namespace new nullptr private protected public return short signed sizeof static struct switch template this throw true try typedef typename union unsigned using virtual void volatile while bool include define ifdef ifndef endif',
  java: 'abstract boolean break byte case catch char class const continue default do double else enum extends false final finally float for if implements import instanceof int interface long new null package private protected public return short static super switch this throw throws true try void while var val fun when object override data sealed is in',
  swift: 'as break case catch class continue default defer do else enum extension false fileprivate for func guard if import in init inout internal is let nil open private protocol public repeat return self Self static struct subscript super switch throw throws true try var where while async await',
  sh: 'if then else elif fi for while do done case esac in function return local export echo exit set unset source true false',
  sql: 'select from where and or not insert into values update set delete create table drop alter add index primary key foreign references join left right inner outer on group by order having limit as distinct null is in like between union all case when then else end',
  css: 'important media import from to',
  json: 'true false null',
  yaml: 'true false null yes no on off',
};

const LANG = {
  rs: 'rust', js: 'js', mjs: 'js', cjs: 'js', jsx: 'js', ts: 'js', tsx: 'js', py: 'py', go: 'go',
  c: 'c', h: 'c', cpp: 'c', cc: 'c', hpp: 'c', cs: 'java', java: 'java', kt: 'java', kts: 'java',
  swift: 'swift', sh: 'sh', bash: 'sh', zsh: 'sh', sql: 'sql', css: 'css', scss: 'css',
  json: 'json', yaml: 'yaml', yml: 'yaml', toml: 'yaml', html: 'html', htm: 'html', xml: 'html',
  svg: 'html', vue: 'html', rb: 'py', php: 'java',
  rust: 'rust', javascript: 'js', typescript: 'js', python: 'py', shell: 'sh', console: 'sh',
};
const HASH_COMMENTS = new Set(['py', 'sh', 'yaml']);

const sets = {};
const keywords = (lang) => (sets[lang] ??= new Set((KW[lang] || '').split(' ')));

/** The language for a file extension or a code-block tag, or null. */
export function languageOf(extOrTag) {
  return LANG[(extOrTag || '').toLowerCase()] || null;
}

/** Splits code into [{ cls, text }] tokens; cls is '' for plain text. */
function tokenize(code, lang) {
  if (lang === 'html') return tokenizeMarkup(code);
  const out = [];
  const kw = keywords(lang);
  const hash = HASH_COMMENTS.has(lang);
  const caseless = lang === 'sql';
  let i = 0;
  const push = (cls, text) => { if (text) out.push({ cls, text }); };
  while (i < code.length) {
    const rest = code.slice(i);
    let m;
    if ((m = (hash ? /^#[^\n]*/ : /^\/\/[^\n]*/).exec(rest)) || (!hash && (m = /^\/\*[\s\S]*?(\*\/|$)/.exec(rest)))
      || (lang === 'sql' && (m = /^--[^\n]*/.exec(rest)))) {
      push('c', m[0]);
    } else if ((m = /^(r#*"[\s\S]*?"#*|"""[\s\S]*?(?:"""|$)|'''[\s\S]*?(?:'''|$)|"(?:\\[\s\S]|[^"\\\n])*"?|`(?:\\[\s\S]|[^`\\])*`?)/.exec(rest))) {
      // A JSON key ("name":) is shown as a key, not a string.
      const isKey = lang === 'json' && /^\s*:/.test(code.slice(i + m[0].length));
      push(isKey ? 'a' : 's', m[0]);
    } else if ((m = /^'(?:\\[\s\S]|[^'\\\n])*'/.exec(rest)) && (lang !== 'rust' || /^'(\\.|[^\\])'/.test(m[0]))) {
      // Rust lifetimes ('a) are not strings.
      push('s', m[0]);
    } else if ((m = /^(0x[\da-fA-F_]+|\d[\d_]*(\.\d[\d_]*)?([eE][+-]?\d+)?)[a-zA-Z0-9]*/.exec(rest))) {
      push('n', m[0]);
    } else if ((m = /^[A-Za-z_$@][\w$]*!?/.exec(rest))) {
      const w = m[0];
      const next = code.slice(i + w.length).match(/^\s*\(/);
      if (kw.has(caseless ? w.toLowerCase() : w)) push('k', w);
      else if (w.endsWith('!') || next) push('f', w);
      else if (/^[A-Z][a-z0-9]/.test(w) && lang !== 'sql') push('t', w);
      else if (w.startsWith('@')) push('k', w);
      else push('', w);
    } else {
      push('', code[i]);
      i += 1;
      continue;
    }
    i += m[0].length;
  }
  return out;
}

function tokenizeMarkup(code) {
  const out = [];
  const re = /<!--[\s\S]*?(?:-->|$)|<\/?[A-Za-z][\w:.-]*|\/?>|"[^"]*"?|'[^']*'?|[A-Za-z_:][\w:.-]*(?=\s*=)|\s+|[^<>"'\s=]+|[\s\S]/g;
  let inTag = false;
  for (const m of code.matchAll(re)) {
    const t = m[0];
    if (t.startsWith('<!--')) out.push({ cls: 'c', text: t });
    else if (t.startsWith('<')) { inTag = true; out.push({ cls: 'k', text: t }); }
    else if (t === '>' || t === '/>') { inTag = false; out.push({ cls: 'k', text: t }); }
    else if (inTag && /^["']/.test(t)) out.push({ cls: 's', text: t });
    else if (inTag && /^[A-Za-z_:]/.test(t)) out.push({ cls: 'a', text: t });
    else out.push({ cls: '', text: t });
  }
  return out;
}

const wrap = (cls, text) => (cls ? `<span class="hl-${cls}">${esc(text)}</span>` : esc(text));

/** Highlighted HTML for a code block. */
export function highlight(code, lang) {
  if (!lang) return esc(code);
  return tokenize(code, lang).map((t) => wrap(t.cls, t.text)).join('');
}

/** Highlighted HTML, one string per line (tokens that span lines are split). */
export function highlightLines(code, lang) {
  const lines = [''];
  for (const t of lang ? tokenize(code, lang) : [{ cls: '', text: code }]) {
    const parts = t.text.split('\n');
    parts.forEach((p, n) => {
      if (n > 0) lines.push('');
      if (p) lines[lines.length - 1] += wrap(t.cls, p);
    });
  }
  return lines;
}
