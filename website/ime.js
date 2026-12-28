// The page's own small typing engines, the keyboard on the first screen, and the two languages.
{
const $ = id => document.getElementById(id);
const esc = s => String(s).replace(/[&<>"']/g, c => `&#${c.charCodeAt(0)};`);

/* ---------- a small converter: words.js in a tree of syllables, cheapest path wins ---------- */

const tree = { next: {}, words: [] };
for (const line of (typeof WORDS === 'string' ? WORDS : '').split('\n')) {
  const [word, pinyin, cost] = line.split('\t');
  if (!cost) continue;
  let at = tree;
  for (const s of pinyin.split(' ')) at = at.next[s] ??= { next: {}, words: [] };
  at.words.push({ word, cost: cost / 10 });
}
const ENGLISH = Object.fromEntries('iPhone iPad GitHub email bug app PPT PDF Excel Word WiFi Windows Mac Office offer coffee hello OK emoji demo Python Java Google ChatGPT Claude Photoshop Type style logo VIP KTV CPU GPU USB'.split(' ').map(w => [w.toLowerCase(), w]));
const SHORT = 2.3, PART = 1;   // a bare initial, as in the engine (ln 0.1); an unfinished last syllable

// Every dictionary word that can be read from input[i...]: where it ends, what it costs, how it was spelled.
function readings(input, i) {
  const out = [], n = input.length;
  const walk = (node, at, cost, parts) => {
    if (parts.length) for (const w of node.words) out.push({ word: w.word, end: at, cost: cost + w.cost, parts });
    if (input[at] === "'") at++;
    if (at >= n) return;
    for (const s in node.next) {
      if (s[0] !== input[at]) continue;
      const go = (len, more) => walk(node.next[s], at + len, cost + more, [...parts, input.slice(at, at + len)]);
      if (input.startsWith(s, at)) { go(s.length, 0); continue; }
      const rest = input.slice(at);
      if (rest.length > 1 && s.startsWith(rest)) go(rest.length, PART);
      else if (s[1] === 'h' && input[at + 1] === 'h') go(2, SHORT);
      else if (s.length > 1) go(1, SHORT);
    }
  };
  walk(tree, i, 0, []);
  for (let j = i + 2; j <= n; j++) {
    const w = ENGLISH[input.slice(i, j)];
    if (w) out.push({ word: w, end: j, cost: 13 - (j - i), parts: [input.slice(i, j)] });
  }
  return out;
}

function convert(input) {
  const n = input.length, best = Array(n + 1).fill(null);
  best[0] = { cost: 0, text: '', parts: [] };
  let first = [];
  for (let i = 0; i < n; i++) {
    if (!best[i]) continue;
    const all = readings(input, i);
    if (!i) first = all;
    for (const r of all) {
      const cost = best[i].cost + r.cost;
      if (!best[r.end] || cost < best[r.end].cost) best[r.end] = { cost, text: best[i].text + r.word, parts: [...best[i].parts, ...r.parts] };
    }
  }
  const whole = first.filter(r => r.end === n), some = first.filter(r => r.end < n);
  if (best[n]) whole.push({ word: best[n].text, end: n, cost: best[n].cost });
  whole.sort((a, b) => a.cost - b.cost);
  some.sort((a, b) => b.end - a.end || a.cost - b.cost);
  const seen = new Set(), list = [];
  for (const r of [...whole, ...some]) if (!seen.has(r.word) && list.length < 60) { seen.add(r.word); list.push({ text: r.word, end: r.end }); }
  if (!list.length) list.push({ text: input, end: n });
  return { list, show: best[n] ? best[n].parts.join(' ') : input };
}

/* ---------- English: word counts after the last one or two words ---------- */

const num = s => parseInt(s, 36);
const EN = (typeof WORDS_EN === 'string' ? WORDS_EN : '').split('\n').map(l => l.split(' ')).map(([w, c]) => ({ w, p: num(c) / ALL_EN }));
const NUMBER = new Map(EN.map((e, i) => [e.w, i])), AFTER = new Map();
for (const l of NEXT_EN.split('\n')) { const [ctx, n, ...to] = l.split(' '); AFTER.set(ctx, { n: num(n), to: new Map(to.map(t => t.split('.').map(num))) }); }
const NAMES = new Set('tom mary john ken jim jack bob alice sami layla muiriel'.split(' '));

// The words that fit what is typed so far, likeliest first, each with its share; and the one worth showing.
function guesses(typedEn) {
  const prefix = typedEn.match(/[A-Za-z']*$/)[0], before = typedEn.slice(0, typedEn.length - prefix.length), low = prefix.toLowerCase();
  if (!prefix && !/[A-Za-z]\s$/.test(before)) return null;
  const said = (before.split(/[.!?;:"()[\]]/).pop().toLowerCase().match(/[a-z]+(?:'[a-z]+)*/g) ?? []).map(w => NAMES.has(w) ? '<name>' : w);
  const ctx = ['<s>', ...said].slice(-2).map(w => NUMBER.get(w)?.toString(36));
  const one = AFTER.get(ctx.at(-1)), two = ctx.length > 1 && ctx[0] && AFTER.get(ctx.join('.'));
  const mix = (at, i, p, k) => at ? ((at.to.get(i) ?? 0) + k * p) / (at.n + k) : p;
  const list = [];
  let all = 0;
  EN.forEach((e, i) => {
    if (i < 2 || !e.w.startsWith(low)) return;
    const p = mix(two, i, mix(one, i, e.p, 40), 12);
    all += p; list.push({ w: e.w, p });
  });
  list.sort((a, b) => b.p - a.p);
  const top = list.slice(0, 4).map(({ w, p }) => {
    const s = SHOWN_EN[w] ?? (/^i('|$)/.test(w) ? 'I' + w.slice(1) : w), rest = s.slice(prefix.length);
    return { word: prefix ? (/^[A-Z]/.test(prefix) ? prefix + rest : prefix + rest) : s, share: p / all };
  });
  const best = top[0];
  // As in the installed version: likely enough, and Tab must save at least one key.
  return { prefix, before, top, best: best && best.share >= .2 && best.word.length >= prefix.length + 2 ? best.word : null };
}

/* ---------- the keyboard ---------- */

// [what it is, width, legend, what it does here]
const ROWS = [
  ['`|1|`|', ...'1234567890-='.split('').map(k => `${k}|1|${k}|`), 'Backspace|2|⌫|'],
  ['Tab|1.5|Tab|tab', ...'qwertyuiop[]'.split('').map(k => `${k}|1|${k.toUpperCase()}|`), '\\|1.5|\\|'],
  ['Caps|1.75|Caps|', ...'asdfghjkl;\''.split('').map(k => `${k}|1|${k.toUpperCase()}|`), 'Enter|2.25|Enter|'],
  ['Shift|2.25|Shift|shift', ...'zxcvbnm,./'.split('').map(k => `${k}|1|${k.toUpperCase()}|`), 'Shift|2.75|Shift|'],
  ['Ctrl|1.25|Ctrl|', 'Win|1.25|Win|', 'Alt|1.25|Alt|talk', ' |6.25||space', 'Alt2|1.25|Alt|', 'Fn|1.25|Fn|', 'Menu|1.25|Menu|', 'Ctrl|1.25|Ctrl|'],
];
const DOES = { en: { tab: 'finish it', shift: 'English / 中文', space: 'take the first word', talk: 'speak' }, zh: { tab: '补全', shift: '中 / 英', space: '选第一个', talk: '说话' } };
$('keys').innerHTML = ROWS.map(r => `<div>${r.map(k => {
  const [id, w, legend, does] = k.split('|');
  return `<span data-k="${esc(id)}" style="flex-grow:${w}"${does || id === '`' ? ' class="named"' : ''}>${esc(legend)}${does ? `<small data-does="${does}"></small>` : ''}</span>`;
}).join('')}</div>`).join('');
const keyOf = k => [...document.querySelectorAll('.keys span')].find(e => e.dataset.k === (k.length === 1 ? k.toLowerCase() : k));
const down = (k, on = true) => keyOf(k)?.classList.toggle('down', on);
const tap = k => { down(k); setTimeout(() => down(k, false), 130); };

/* ---------- the line above it: plays by itself until someone types ---------- */

const still = matchMedia('(prefers-reduced-motion:reduce)').matches;
const stage = $('stage'), bar = $('bar'), plate = $('plate');
const LINES = ['See you tomorrow morning', 'Thank you very much for your help', 'I am looking forward to seeing you again'];
// [text before it, keys, how they are read, candidates]: what the installed engine lists, 2026-12-28.
const SHOW = [
  ['', 'jtwsqkdy', 'j t w s q k d y', '今天晚上去看电影 今天我是去看电影 今天晚上去看第一 今天晚上请看电影 今天晚上'],
  ['夏天我们一起去', 'youyong', 'you yong', '游泳 有用 游勇 又用 尤勇 有 又 由 友'],
  ['代码放', 'zaigithubshang', 'zai github shang', '在GitHub上 在高 在跟 在给 在干 在岗 在搞 在馆 再过'],
  ['', 'jintianwanshangchishenme', 'jin tian wan shang chi shen me', '今天晚上吃什么 今天晚上吃甚么 今天晚上持什么 近天晚上吃什么 今天晚上'],
];
// The same for the other samples on the page, so that typing them here gives what the page says.
const KNOWN = [...SHOW, ['这个办法很', 'youyong', 'you yong', '有用 游泳 又用 游勇 尤勇 有 又 由 友'],
  ['', 'xiawukaihui', 'xia wu kai hui', '下午开会 下午 下无 下雾 狎侮'], ['', 'xiawkaih', 'xia w kai h', '下午开会 下午开户 下午开黑 下午开花 西安万科'], ['', 'xwkh', 'x w k h', '下午开会 询问客户 新闻客户 小微客户 新闻客户端']];
const SENT = ['这个办法很有用，我们周五再聊。', 'This approach is really useful—let’s talk again on Friday.'];
const SAID = ['明天', '明天下午', '明天下午三点见', '明天下午三点见，记得', '明天下午三点见，记得带上电脑'];
const SAY = {
  en: { idle: 'Click here and type', en: 'Tab takes the guess, Shift switches to Chinese', zh: 'Space takes the first word, Shift switches to English', send: 'Tab sends it to the service you set up', talk: 'Held down while speaking', busy: 'Translating…', set: 'After installing, Tab translates this with your own service', foreign: 'Your own input method is on. Switch it to English first.' },
  zh: { idle: '点一下，直接打字试试', en: '按 Tab 用它猜的词，按 Shift 打中文', zh: '空格选第一个，按 Shift 打英文', send: '按 Tab，发到你自己填的接口', talk: '按住说话', busy: '正在翻译…', set: '装好以后，按 Tab 会用你自己的接口翻译这一行', foreign: '系统输入法开着，先切到英文再打。' },
};
let lang = 'en', mode = 'en', live = false, tell = '';
let typed = 'See you tom', done = '', word = '', given = null, hi = 0, from = 0, shown = 0;
const quote = {};

const now = () => {
  if (!word) return null;
  const s = given || KNOWN.find(k => k[1] === word && done.endsWith(k[0]));
  return s ? { show: s[2], list: s[3].split(' ').map(t => ({ text: t, end: word.length })) } : convert(word);
};
// Under the start of the word being typed, inside the stage.
function put(box) {
  const r = stage.getBoundingClientRect(), w = $('word').getClientRects(), c = document.querySelector('#line i').getBoundingClientRect();
  const at = w.length && $('word').textContent ? w[w.length - 1] : c, side = parseFloat(getComputedStyle(stage).paddingLeft);
  box.style.left = Math.max(side, Math.min(at.left - r.left - 14, r.width - side - box.offsetWidth)) + 'px';
  box.style.top = at.bottom - r.top + 10 + 'px';
}
function draw() {
  const en = mode === 'en', g = en ? guesses(typed) : null, c = en ? null : now();
  $('line').lang = en || done === SENT[1] ? 'en' : 'zh-CN';
  $('done').textContent = en ? g ? g.before : typed : done;
  $('word').textContent = en ? g ? g.prefix : '' : c ? c.show : '';
  $('word').classList.toggle('py', !en);
  $('tell').textContent = SAY[lang][tell || (live ? mode : 'idle')];
  plate.hidden = !g?.best;
  if (g?.best) { plate.firstElementChild.innerHTML = `<span>${esc(g.best.slice(0, g.prefix.length))}</span>${esc(g.best.slice(g.prefix.length))}`; put(plate); }
  bar.hidden = !c;
  if (!c) return g;
  const items = c.list.slice(from, from + 9), room = stage.clientWidth - 2 * parseFloat(getComputedStyle(stage).paddingLeft);
  const show = () => bar.innerHTML = items.map((t, i) => `<button type="button" tabindex="-1" data-i="${from + i}"${from + i === hi ? ' class="on"' : ''}><small>${i + 1}</small>${esc(t.text)}</button>`).join('');
  bar.style.left = 0; show();
  while (items.length > 1 && bar.offsetWidth > room) { items.pop(); bar.lastElementChild.remove(); }
  shown = items.length;
  if (hi >= from + shown) { hi = from + shown - 1; show(); }
  put(bar);
}
function choose(at) {
  const c = now()?.list[at];
  if (!c) return;
  done += c.text; word = word.slice(c.end).replace(/^'/, ''); given = null; hi = from = 0;
}
const take = g => { typed = g.before + g.best; };

// Each demo plays under a number; when another starts, the number changes and the old one ends.
let run = 0, seen = true;
const STOP = {};
const wait = async (ms, id) => {
  do { await new Promise(ok => setTimeout(ok, ms)); if (id !== run) throw STOP; ms = 300; } while (!seen || document.hidden);
};
const wipe = () => { typed = done = word = ''; given = null; hi = from = 0; tell = ''; };
const DEMO = {
  async en(id, n) {
    const want = LINES[n % LINES.length];
    if (n || typed !== 'See you tom') { wipe(); draw(); }
    await wait(700, id);
    while (typed !== want) {
      const g = draw(), to = g?.best && g.before + g.best;
      if (to && want.startsWith(to) && !/[A-Za-z']/.test(want[to.length] ?? '')) {
        await wait(750, id); down('Tab'); plate.classList.add('hit'); await wait(260, id); down('Tab', false); plate.classList.remove('hit'); take(g);
        draw(); await wait(380, id); continue;
      }
      await wait(130 + (typed.length * 37) % 70, id);
      typed = want.slice(0, typed.length + 1); tap(typed.at(-1) === ' ' ? ' ' : typed.at(-1));
    }
    draw(); await wait(1700, id);
  },
  async zh(id, n) {
    const s = SHOW[n % SHOW.length];
    wipe(); done = s[0]; draw(); await wait(500, id);
    if (!n) { tap('Shift'); await wait(500, id); }
    for (let i = 1; i <= s[1].length; i++) { word = s[1].slice(0, i); given = i === s[1].length ? s : null; tap(word.at(-1)); draw(); await wait(120 + (i * 37) % 70, id); }
    await wait(1300, id); tap(' '); choose(0); draw(); await wait(1500, id);
  },
  async send(id) {
    wipe(); done = SENT[0]; draw(); await wait(1500, id);
    tap('Tab'); tell = 'busy'; draw(); await wait(1000, id);
    done = SENT[1]; tell = ''; draw(); await wait(300, id); tap('Enter'); await wait(2800, id);
  },
  async talk(id) {
    wipe(); draw(); await wait(500, id);
    down('Alt'); down('`'); tell = 'talk'; draw(); await wait(700, id);
    for (const s of SAID) { done = s; draw(); await wait(520, id); }
    await wait(500, id); lift(); tell = ''; draw(); await wait(2200, id);
  },
};
const lift = () => document.querySelectorAll('.keys .down').forEach(e => e.classList.remove('down'));
function look(to) {
  mode = to;
  for (const b of $('modes').children) b.setAttribute('aria-pressed', b.dataset.mode === to);
}
async function play(first, only) {
  const id = ++run, order = Object.keys(DEMO);
  lift(); plate.classList.remove('hit'); live = false;
  if (still) { look(first); wipe(); ({ en: () => typed = 'See you tom', zh: () => { [done, word] = SHOW[0]; given = SHOW[0]; }, send: () => done = SENT[1], talk: () => done = SAID.at(-1) })[first](); return draw(); }
  try {
    for (let at = order.indexOf(first); ; at = (at + 1) % order.length) {
      look(order[at]);
      for (let n = 0; only || n < 2 && (n < 1 || order[at] === 'en' || order[at] === 'zh'); n++) await DEMO[order[at]](id, n);
    }
  } catch (e) { if (e !== STOP) throw e; }
}
$('modes').onclick = e => { const b = e.target.closest('button'); if (b) play(b.dataset.mode, true); };

/* ---------- someone types, on their keyboard or on ours ---------- */

function takeOver() {
  if (live) return;
  run++; lift(); plate.classList.remove('hit');
  look(mode === 'en' ? 'en' : 'zh'); wipe(); live = true; draw();
}
const toggle = () => { const en = mode === 'en', was = en ? typed : done + word; look(en ? 'zh' : 'en'); wipe(); if (en) done = was; else typed = was && was + (/[A-Za-z]$/.test(was) ? ' ' : ''); draw(); };
const MARKS = { ',': '，', '.': '。', '<': '《', '>': '》', '?': '？', ';': '；', ':': '：', '\\': '、', '!': '！', '$': '¥', '(': '（', ')': '）', '[': '【', ']': '】' };
const PAIRS = { "'": '‘’', '"': '“”' };
const mark = c => PAIRS[c] ? PAIRS[c][(quote[c] = !quote[c]) ? 0 : 1] : MARKS[c] ?? c;
// Returns true when the key was ours.
function press(key) {
  tell = '';
  if (mode === 'en') {
    const g = guesses(typed);
    if (key === 'Tab') { if (!g?.best) return false; take(g); }
    else if (key === 'Backspace') typed = typed.slice(0, -1);
    else if (key === 'Enter') typed = '';
    else if (key.length === 1) { if (key !== ' ' || typed) typed += key; }
    else return false;
    if (typed.length > 64) typed = typed.slice(typed.indexOf(' ', 12) + 1 || 12);
    return true;
  }
  if (/^[a-z]$/.test(key)) { if (word.length < 30) word += key; hi = from = 0; return true; }
  if (word) {
    const end = now().list.length;
    if (key === ' ') choose(hi);
    else if (/^[1-9]$/.test(key)) { if (+key <= shown) choose(from + +key - 1); }
    else if (key === 'ArrowRight') { if (hi + 1 < end) { hi++; if (hi >= from + shown) from = hi; } }
    else if (key === 'ArrowLeft') { if (hi) { hi--; if (hi < from) from = Math.max(0, hi - 4); } }
    else if (key === 'Backspace') { word = word.slice(0, -1); hi = from = 0; }
    else if (key === 'Enter') { done += word; word = ''; }
    else if (key === 'Escape') word = '';
    else if (key === "'") word += key;
    else if (/^[!-~]$/.test(key)) { while (word) choose(hi); done += mark(key); }
    else return false;
  }
  else if (key === 'Tab') { if (!done) return false; if (done === SENT[0]) done = SENT[1]; else tell = 'set'; }
  else if (key === 'Backspace') done = [...done].slice(0, -1).join('');
  else if (key === 'Enter') done = '';
  else if (/^[ -~]$/.test(key)) done += mark(key);
  else return false;
  done = [...done].slice(-60).join('');
  return true;
}
let alone = false;
stage.addEventListener('pointerdown', e => { if (!e.target.closest('button') && matchMedia('(hover:hover)').matches) takeOver(); });
stage.addEventListener('keydown', e => {
  alone = e.key === 'Shift';
  if (e.key === 'Shift') return down('Shift');
  if (e.ctrlKey || e.metaKey || e.altKey || (e.key === 'Tab' && (e.shiftKey || !live))) return;
  if (e.isComposing || e.keyCode === 229) { tell = 'foreign'; draw(); return; }
  if (e.key.length > 1 && !live) return;
  takeOver();
  if (press(e.key)) { e.preventDefault(); tap(e.key); draw(); }
});
stage.addEventListener('keyup', e => { if (e.key === 'Shift') { down('Shift', false); if (alone) { takeOver(); toggle(); } alone = false; } });
bar.onclick = e => { const b = e.target.closest('button'); if (b) { const was = live; choose(+b.dataset.i); draw(); if (was) stage.focus({ preventScroll: true }); } };
$('keys').onpointerdown = e => {
  const k = e.target.closest('span')?.dataset.k;
  if (!k) return;
  e.preventDefault(); tap(k);
  if (k === '`' || k === 'Alt') return play('talk', true);
  takeOver();
  if (matchMedia('(hover:hover)').matches) stage.focus({ preventScroll: true });
  if (k === 'Shift') toggle(); else if (press(k)) draw();
};
new IntersectionObserver(([e]) => { seen = e.isIntersecting; }).observe(document.querySelector('.board'));

$('ways').innerHTML = [['xia', 'wu', 'kai', 'hui'], ['xia', 'w', 'kai', 'h'], ['x', 'w', 'k', 'h']].map(w =>
  `<li><span class="caps">${w.map(s => [...s].map((c, i) => `<b${i ? '' : ' class="first"'}>${c}</b>`).join('')).join('')}</span><span class="n" data-n="${w.join('').length}"></span></li>`).join('');

/* ---------- the voice stroke, drawn as in Ink of crates/ui/src/lib.rs ---------- */

{
  const COUNT = 26, W = 41, H = 21, X = 6, path = $('ink').querySelector('path');
  const smooth = x => (x = Math.min(1, Math.max(0, x)), x * x * (3 - 2 * x));
  const loud = k => Math.min(1, Math.max(0, .42 + Math.sin(k * .83) * .34 + Math.sin(k * .31 + 1) * .3 + Math.sin(k * .09 + 2) * .2));
  const stroke = t => {
    const over = [], under = [], first = Math.floor(t), step = W / (COUNT - 1);
    for (let i = 0; i < COUNT + 2; i++) {
      const back = (COUNT + 1 - i + t - first) * step;
      if (back > W) continue;
      const k = first + i, l = (loud(k - 1) + loud(k) + loud(k + 1)) / 3, ends = smooth((W - back) / (W * .4)) * smooth(back / (step * 5));
      const half = H * .035 + l ** 1.4 * H * .42 * ends, sway = (Math.sin(k * .61) + .5 * Math.sin(k * .37 + 1)) * l * H * .11 * ends;
      over.push(`${(X + W - back).toFixed(1)} ${(12 + sway - half * 1.08).toFixed(1)}`);
      under.unshift(`${(X + W - back).toFixed(1)} ${(12 + sway + half * .92).toFixed(1)}`);
    }
    path.setAttribute('d', `M${over.join('L')}L${under.join('L')}Z`);
  };
  stroke(20);
  let on = false;
  const run = t => { if (on) { stroke(t / 45); requestAnimationFrame(run); } };
  if (!still) new IntersectionObserver(([e]) => { const was = on; on = e.isIntersecting; if (on && !was) requestAnimationFrame(run); }).observe($('ink'));
}

/* ---------- English first; the choice is remembered ---------- */

const texts = [...document.querySelectorAll('[data-zh]')].map(e => [e, e.innerHTML, e.dataset.zh]);
const labels = [...document.querySelectorAll('[data-zh-label]')].map(e => [e, e.getAttribute('aria-label'), e.dataset.zhLabel]);
const title = document.title;
function speak(to) {
  lang = to;
  const zh = to === 'zh';
  document.documentElement.lang = zh ? 'zh-CN' : 'en';
  document.title = zh ? 'macime：Windows 上的中英文输入法' : title;
  for (const [e, a, b] of texts) e.innerHTML = zh ? b : a;
  for (const [e, a, b] of labels) e.setAttribute('aria-label', zh ? b : a);
  for (const e of document.querySelectorAll('[data-does]')) e.textContent = DOES[lang][e.dataset.does];
  for (const e of document.querySelectorAll('[data-n]')) e.textContent = zh ? `${e.dataset.n} 键` : `${e.dataset.n} keys`;
  $('lang').textContent = zh ? 'English' : '中文';
  $('lang').lang = zh ? 'en' : 'zh-CN';
  draw();
}
$('lang').onclick = () => { speak(lang === 'zh' ? 'en' : 'zh'); try { localStorage.setItem('lang', lang); } catch {} };
let kept; try { kept = localStorage.getItem('lang'); } catch {}
speak(kept === 'zh' ? 'zh' : 'en');
addEventListener('resize', draw);
document.fonts?.ready.then(draw);
play('en');
}