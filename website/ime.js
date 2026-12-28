// The page's own small pinyin editor, the sidebar and the two languages.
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
  best[0] = { cost: 0, text: '', parts: [], way: [] };
  let first = [];
  const from = [];
  for (let i = 0; i < n; i++) {
    if (!best[i]) continue;
    const all = readings(input, i);
    if (!i) first = all;
    from[i] = all;
    for (const r of all) {
      const cost = best[i].cost + r.cost;
      if (!best[r.end] || cost < best[r.end].cost) best[r.end] = { cost, text: best[i].text + r.word, parts: [...best[i].parts, ...r.parts], way: [...best[i].way, { i, end: r.end, word: r.word }] };
    }
  }
  const whole = first.filter(r => r.end === n), some = first.filter(r => r.end < n);
  if (best[n]) whole.push({ word: best[n].text, end: n, cost: best[n].cost });
  whole.sort((a, b) => a.cost - b.cost);
  some.sort((a, b) => b.end - a.end || a.cost - b.cost);
  const seen = new Set(), list = [];
  for (const r of [...whole, ...some]) if (!seen.has(r.word) && list.length < 60) { seen.add(r.word); list.push({ text: r.word, end: r.end }); }
  if (!list.length) list.push({ text: input, end: n });
  return { list, show: best[n] ? best[n].parts.join(' ') : input, way: best[n]?.way ?? [], others: () => others(from, best, n) };
}

// The other words on good ways through all the keys, best first.
function others(from, best, n) {
  const rest = Array(n + 1).fill(Infinity), found = new Map();
  rest[n] = 0;
  for (let i = n - 1; i >= 0; i--) for (const r of from[i] ?? []) rest[i] = Math.min(rest[i], r.cost + rest[r.end]);
  for (let i = 0; i < n; i++) for (const r of from[i] ?? []) {
    const cost = best[i].cost + r.cost + rest[r.end], id = `${i} ${r.end} ${r.word}`;
    if (cost < (found.get(id)?.cost ?? Infinity)) found.set(id, { i, end: r.end, word: r.word, cost });
  }
  return [...found.values()].sort((a, b) => a.cost - b.cost).slice(0, 60);
}

/* ---------- the line at the top: plays by itself until someone types ---------- */

const still = matchMedia('(prefers-reduced-motion:reduce)').matches;
const box = $('try'), bar = $('bar');
// [text before it, keys, candidates as the engine lists them]
const SHOW = [
  ['', 'jintianwanshangchishenme', 'jin tian wan shang chi shen me', '今天晚上吃什么 今天晚上 今天玩 今天 金田'],
  ['夏天我们一起去', 'youyong', 'you yong', '游泳 有用 又用 游勇 有'],
  ['', 'zhoumqubj', 'zhou m qu b j', '周末去北京 周末去 周末 周密 皱眉'],
  ['这个办法很', 'youyong', 'you yong', '有用 游泳 又用 游勇 有'],
  ['代码放', 'zaigithubshang', 'zai github shang', '在GitHub上 在高 在给 在跟 在干'],
];
// The samples shown on the page give the engine's own list here too.
const KNOWN = [...SHOW, ['', 'mingtianjian', 'ming tian jian', '明天见 明天 命题 明体 明'], ['', 'mtj', 'm t j', '明天见 每天就 没听见 每天见 没条件']];
const SAY = {
  en: { entry: 'Click and type English. Each key narrows the guess, and Tab takes the blue one.', entouch: 'Each key narrows the guess, and Tab takes the blue one.', enlive: 'Tab takes the guess. Enter starts a new line.', count: (k, n) => `${k} keys for ${n} characters`, try: 'Click and type pinyin. Each column is a key, blue is the reading it takes.', touch: 'Each column is a key, blue is the reading it takes.', live: 'Space takes the first word, numbers take the others.', foreign: 'Your own input method is on. Switch it to English first.', copied: 'Copied', selected: 'Selected', copy: 'Copy' },
  zh: { entry: '点一下，直接打英文试试。每打一个键，猜测就收窄一点，按 Tab 用蓝色那个。', entouch: '每打一个键，猜测就收窄一点，按 Tab 用蓝色那个。', enlive: '按 Tab 用它猜的词，回车换新的一行。', count: (k, n) => `${n} 个字符，按了 ${k} 下`, try: '点一下，直接打拼音试试。每一列是一个按键，蓝色是选中的读法。', touch: '每一列是一个按键，蓝色是选中的读法。', live: '空格选第一个，数字键选别的。', foreign: '系统输入法开着，先切到英文再打。', copied: '已复制', selected: '已选中', copy: '复制' },
};
let lang = 'en';
let text = SHOW[0][0], typed = SHOW[0][1], given = SHOW[0], hi = 0, from = 0, shown = 0, live = false, quote = {}, hint = '';

const now = () => {
  if (!typed) return null;
  const s = given || KNOWN.find(k => k[1] === typed && (k[1] !== 'youyong' || text.endsWith(k[0])));
  if (!s) return convert(typed);
  const full = s[3].split(' ')[0].length;
  return { show: s[2], list: s[3].split(' ').filter(t => given || t.length === full).map(t => ({ text: t, end: typed.length })) };
};
function draw() {
  const c = now();
  $('text').textContent = text;
  $('typed').textContent = c ? c.show : '';
  bar.hidden = !c;
  $('hint').textContent = SAY[lang][hint || (live ? 'live' : matchMedia('(hover:hover)').matches ? 'try' : 'touch')];
  keys(c);
  if (!c) return;
  const items = c.list.slice(from, from + 9), room = box.clientWidth - 32;
  const put = () => bar.innerHTML = items.map((t, i) => `<button type="button" tabindex="-1" data-i="${from + i}"${from + i === hi ? ' class="on"' : ''}><small>${i + 1}</small>${esc(t.text)}</button>`).join('');
  bar.style.left = 0; put();
  while (items.length > 1 && bar.offsetWidth > room) { items.pop(); bar.lastElementChild.remove(); }
  shown = items.length;
  if (hi >= from + shown) { hi = from + shown - 1; put(); }
  const x = $('typed').getClientRects()[0].left - box.getBoundingClientRect().left - 12;
  bar.style.left = Math.max(16, Math.min(x, box.clientWidth - 16 - bar.offsetWidth)) + 'px';
}
// Under the line: the keys, the words taken (blue), and what else they could have been.
function keys(c) {
  const at = $('keys');
  at.classList.toggle('old', !c);
  if (!c) { if (live && !text) at.innerHTML = ''; return; }
  const n = typed.length, w = at.clientWidth, cell = Math.min(44, Math.floor(w / Math.max(16, n + 1)));
  box.style.setProperty('--c', cell + 'px');
  const own = convert(typed), top = c.list[0].text;
  let way = own.way;
  if (c.list[0].end === n && way.map(s => s.word).join('') !== top) way = [{ i: 0, end: n, word: top }];
  const rows = [[], [], []], shown = [];
  for (const s of own.others()) {
    if (way.some(x => x.i === s.i && x.end === s.end && x.word === s.word)) continue;
    const row = rows.findIndex(r => r.every(x => x.end <= s.i || x.i >= s.end));
    if (row >= 0) { rows[row].push(s); shown.push([s, row + 1]); }
  }
  const put = (s, row, on) => `<span${on ? ' class="on"' : ''} style="left:${s.i * cell + 2}px;width:${(s.end - s.i) * cell - 3}px;top:${32 + row * 37}px">${esc(s.word)}</span>`;
  at.innerHTML = [...typed].map((k, i) => `<b style="left:${i * cell}px">${esc(k)}</b>`).join('') + way.map(s => put(s, 0, true)).join('') + shown.map(([s, r]) => put(s, r)).join('');
}
function choose(at) {
  const c = now()?.list[at];
  if (!c) return;
  text += c.text; typed = typed.slice(c.end).replace(/^'/, ''); given = null; hi = from = 0;
}

const MARKS = { ',': '，', '.': '。', '<': '《', '>': '》', '?': '？', ';': '；', ':': '：', '\\': '、', '!': '！', '$': '¥', '(': '（', ')': '）', '[': '【', ']': '】' };
const PAIRS = { "'": '‘’', '"': '“”' };
const mark = c => PAIRS[c] ? PAIRS[c][(quote[c] = !quote[c]) ? 0 : 1] : MARKS[c] ?? c;
// Returns true when the key was ours.
function press(key) {
  if (/^[a-z]$/.test(key)) { if (typed.length < 30) typed += key; hi = from = 0; return true; }
  if (typed) {
    const end = now().list.length;
    if (key === ' ') choose(hi);
    else if (/^[1-9]$/.test(key)) { if (+key <= shown) choose(from + +key - 1); }
    else if (key === 'ArrowRight') { if (hi + 1 < end) { hi++; if (hi >= from + shown) from = hi; } }
    else if (key === 'ArrowLeft') { if (hi) { hi--; if (hi < from) from = Math.max(0, hi - 4); } }
    else if (key === 'Backspace') { typed = typed.slice(0, -1); hi = from = 0; }
    else if (key === 'Enter') { text += typed; typed = ''; }
    else if (key === 'Escape') typed = '';
    else if (key === "'") typed += key;
    else if (/^[!-~]$/.test(key)) { while (typed) choose(hi); text += mark(key); }
    else return false;
    return true;
  }
  if (key === 'Backspace') { text = [...text].slice(0, -1).join(''); return true; }
  if (/^[ -~]$/.test(key)) { text += mark(key); return true; }
  return false;
}
const LONGEST = 40;
function takeOver() {
  if (live) return;
  live = true; clearTimeout(timer);
  text = typed = ''; given = null; hi = from = 0; draw();
}
box.addEventListener('pointerdown', e => { if (!e.target.closest('button') && matchMedia('(hover:hover)').matches) takeOver(); });
box.addEventListener('keydown', e => {
  if (e.ctrlKey || e.metaKey || e.altKey || e.key === 'Tab') return;
  if (e.isComposing || e.keyCode === 229) { hint = 'foreign'; draw(); return; }
  if (e.key.length > 1 && !live) return;
  takeOver();
  if (press(e.key)) { hint = ''; text = [...text].slice(-LONGEST).join(''); e.preventDefault(); click(e.key); draw(); }
});
bar.onclick = e => {
  const b = e.target.closest('button');
  if (!b) return;
  const wasLive = live;
  clearTimeout(timer); choose(+b.dataset.i); click(' '); draw();
  if (wasLive) box.focus({ preventScroll: true }); else timer = setTimeout(next, 1600);
};

let timer, at = 0;
const after = (ms, go) => { timer = setTimeout(go, ms); };
const seen = e => { const r = e.getBoundingClientRect(); return r.bottom > 0 && r.top < innerHeight; };
function next() {
  if (!seen(box)) return after(500, next);
  at = (at + 1) % SHOW.length;
  const s = SHOW[at];
  text = s[0]; typed = ''; given = null; hi = from = 0; draw();
  let n = 0;
  after(700, function step() {
    typed = s[1].slice(0, ++n);
    given = n === s[1].length ? s : null;
    draw();
    n < s[1].length ? after(110 + (n * 37) % 70, step) : after(1500, () => { choose(0); draw(); after(1700, next); });
  });
}
if (!still) after(1800, function first() { if (!seen(box)) return after(500, first); choose(0); draw(); after(1700, next); });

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

const LINES = ['See you tomorrow morning', 'Thank you very much for your help', 'Do you have any questions about the meeting', 'I am looking forward to seeing you again'];
const pad = $('en'), plate = $('plate'), LONG = 64;
let typedEn = 'See you tom', keyed = 11, made = 11, enlive = false, enhint = '';
function drawEn() {
  const g = guesses(typedEn);
  $('endone').textContent = g ? g.before : typedEn;
  $('enword').textContent = g ? g.prefix : '';
  $('count').textContent = made ? SAY[lang].count(keyed, made) : '';
  $('enhint').textContent = SAY[lang][enhint || (enlive ? 'enlive' : matchMedia('(hover:hover)').matches ? 'entry' : 'entouch')];
  plate.hidden = !g?.best;
  $('guess').classList.toggle('old', !g);
  if (!g) { if (enlive && !typedEn) $('guess').innerHTML = ''; return g; }
  const parts = w => `<span class="dim">${esc(w.slice(0, g.prefix.length))}</span>${esc(w.slice(g.prefix.length))}`;
  $('guess').innerHTML = g.top.map((t, i) => {
    const pc = Math.round(t.share * 100);
    return `<p class="${!i && g.best ? 'on' : ''}${pc > 85 ? ' in' : ''}"><span>${parts(t.word)}</span><b style="width:${Math.max(.4, t.share * 100)}%"><small>${pc < 1 ? '&lt;1' : pc > 99 ? '&gt;99' : pc}%</small></b></p>`;
  }).join('');
  if (g.best) {
    plate.firstElementChild.innerHTML = parts(g.best);
    const caret = pad.querySelector('.say i').getBoundingClientRect(), word = $('enword').getClientRects(), left = pad.getBoundingClientRect().left;
    const x = (g.prefix && word.length ? word[word.length - 1].left : caret.left) - left - 11;
    plate.style.left = Math.max(12, Math.min(x, pad.clientWidth - 12 - plate.offsetWidth)) + 'px';
  }
  return g;
}
function take(g) { const n = g.best.length - g.prefix.length; typedEn = g.before + g.best; keyed++; made += n; }
let entimer, turn = 0;
const later = (ms, go) => { entimer = setTimeout(go, ms); };
// Types a sentence with whatever this page guesses, and takes the guess whenever it is right.
function play() {
  if (!seen(pad)) return later(500, play);
  const want = LINES[turn % LINES.length], g = drawEn();
  if (typedEn === want) return later(2600, () => { turn++; typedEn = ''; keyed = made = 0; plate.hidden = true; $('endone').textContent = $('enword').textContent = $('count').textContent = ''; $('guess').classList.add('old'); later(500, play); });
  const to = g?.best && g.before + g.best;
  if (to && want.startsWith(to) && !/[A-Za-z']/.test(want[to.length] ?? '')) return later(700, () => { plate.classList.add('hit'); later(260, () => { plate.classList.remove('hit'); take(g); drawEn(); later(420, play); }); });
  later(150 + (typedEn.length * 37) % 80, () => { typedEn = want.slice(0, typedEn.length + 1); keyed++; made++; play(); });
}
if (!still) later(1500, play);

function takeOverEn() {
  if (enlive) return;
  enlive = true; clearTimeout(entimer); plate.classList.remove('hit');
  typedEn = ''; keyed = made = 0; drawEn();
}
pad.addEventListener('pointerdown', () => { if (matchMedia('(hover:hover)').matches) takeOverEn(); });
pad.addEventListener('keydown', e => {
  if (e.ctrlKey || e.metaKey || e.altKey) return;
  if (e.isComposing || e.keyCode === 229) { enhint = 'foreign'; drawEn(); return; }
  const g = enlive && guesses(typedEn);
  if (e.key === 'Tab') { if (e.shiftKey || !g?.best) return; take(g); }
  else if (e.key.length === 1) { if (e.key === ' ' && !typedEn) return e.preventDefault(); takeOverEn(); typedEn += e.key; keyed++; made++; }
  else if (enlive && e.key === 'Backspace') { if (typedEn) { typedEn = typedEn.slice(0, -1); keyed++; made--; } }
  else if (enlive && e.key === 'Enter') { typedEn = ''; keyed = made = 0; }
  else return;
  if (typedEn.length > LONG) typedEn = typedEn.slice(typedEn.indexOf(' ', 12) + 1 || 12);
  enhint = ''; e.preventDefault(); click(e.key); drawEn();
});

/* ---------- sidebar ---------- */

// A pen stroke: at rest it is an arrow beside the current section; when that changes the pen runs on
// from the old arrow, swings out past the labels and lands as the new one, its tail following.
const TAIL = 17, RUN = 420;
const nav = document.querySelector('nav'), here = $('here'), [line, head] = here.querySelectorAll('path');
const stops = [...nav.querySelectorAll('.index a')].map(a => ({ a, to: document.querySelector(a.getAttribute('href')) }));
const tip = s => ({ x: s.a.offsetLeft + s.a.offsetWidth + 10, y: s.a.offsetTop + s.a.offsetHeight / 2 + .5 });
let current = null, frame = 0, pen = null, held = 0;
function rest() {
  const { x, y } = tip(current);
  cancelAnimationFrame(frame); pen = null; here.classList.remove('fly');
  line.removeAttribute('stroke-dasharray'); line.removeAttribute('stroke-dashoffset');
  line.setAttribute('d', `M${x + TAIL} ${y + 1}Q${x + 8} ${y - 1.4} ${x} ${y}`);
  head.setAttribute('d', `M${x + 5.5} ${y - 4}Q${x + 2} ${y - 1.5} ${x} ${y}Q${x + 3} ${y + 1.300} ${x + 6} ${y + 4}`);
}
function fly(old) {
  const a = tip(old), b = tip(current), i = stops.indexOf(old), j = stops.indexOf(current);
  const out = Math.max(...stops.slice(Math.min(i, j), Math.max(i, j) + 1).map(s => tip(s).x)) + TAIL + 28;
  let begin = `M${a.x} ${a.y}Q${a.x + 8} ${a.y - 1.4} ${a.x + TAIL} ${a.y + 1}`, y = a.y, done = TAIL;
  if (pen !== null) { const p = line.getPointAtLength(pen); begin = `M${p.x} ${p.y}`; y = p.y; done = 0; }   // caught on the way
  cancelAnimationFrame(frame);
  line.setAttribute('d', `${begin}C${out} ${y} ${out} ${b.y} ${b.x + TAIL} ${b.y + 1}Q${b.x + 8} ${b.y - 1.4} ${b.x} ${b.y}`);
  head.setAttribute('d', ''); here.classList.add('fly');
  const len = line.getTotalLength(), ease = t => 1 - (1 - Math.min(1, Math.max(0, t))) ** 3;
  let t0 = null;
  const step = t => {
    t0 ??= t;
    const k = (t - t0) / RUN;
    if (k >= 1.25) return rest();
    pen = done + (len - done) * ease(k);
    const tail = Math.min(pen - .1, (len - TAIL) * ease(k - .22));
    line.setAttribute('stroke-dasharray', `${pen - Math.max(0, tail)} ${len + 9}`);
    line.setAttribute('stroke-dashoffset', -Math.max(0, tail));
    frame = requestAnimationFrame(step);
  };
  step(performance.now());
}
function go(s) {
  if (s === current) return;
  const old = current;
  current = s;
  for (const x of stops) x === s ? x.a.setAttribute('aria-current', 'true') : x.a.removeAttribute('aria-current');
  old && !still && here.checkVisibility() ? fly(old) : rest();
}
function place() {
  let s = stops[0];
  for (const x of stops) if (x.to.getBoundingClientRect().top <= innerHeight / 2) s = x;
  if (scrollY > 0 && scrollY + innerHeight >= document.documentElement.scrollHeight - 4) s = stops.at(-1);
  go(s);
}
// A clicked link is marked at once; scrolling decides again when the page has come to rest.
const hold = ms => { clearTimeout(held); held = setTimeout(() => { held = 0; place(); }, ms); };
for (const s of stops) s.a.addEventListener('click', () => { go(s); hold(500); });
addEventListener('scroll', () => held ? hold(160) : place(), { passive: true });

const set = $('set'), open = set.querySelector('.open');
const pop = on => { set.classList.toggle('on', on); open.setAttribute('aria-expanded', on); };
open.onclick = () => pop(!set.classList.contains('on'));
addEventListener('pointerdown', e => { if (!set.contains(e.target)) pop(false); });
addEventListener('keydown', e => { if (e.key === 'Escape') pop(false); });
set.addEventListener('focusout', () => pop(false));

// A soft key click, made here: a few milliseconds of filtered noise.
let audio = null, noise;
function click(key) {
  if (!audio || $('snd').getAttribute('aria-pressed') !== 'true') return;
  const src = audio.createBufferSource(), tone = audio.createBiquadFilter(), gain = audio.createGain();
  src.buffer = noise; tone.type = 'bandpass'; tone.frequency.value = key === ' ' ? 900 : 1700 + Math.random() * 500; gain.gain.value = .35;
  src.connect(tone).connect(gain).connect(audio.destination); src.start();
}
$('snd').onclick = () => {
  const on = $('snd').getAttribute('aria-pressed') !== 'true';
  $('snd').setAttribute('aria-pressed', on);
  if (on && !audio) {
    audio = new AudioContext();
    noise = audio.createBuffer(1, audio.sampleRate * .03, audio.sampleRate);
    const d = noise.getChannelData(0);
    for (let i = 0; i < d.length; i++) d[i] = (Math.random() * 2 - 1) * (1 - i / d.length) ** 4;
  }
  click(' ');
};

/* ---------- copy buttons ---------- */

for (const b of document.querySelectorAll('.code button')) b.onclick = () => {
  const code = b.previousElementSibling, say = t => { b.textContent = SAY[lang][t]; setTimeout(() => b.textContent = SAY[lang].copy, 1500); };
  const select = () => { getSelection().selectAllChildren(code); say('selected'); };
  try { navigator.clipboard.writeText(code.textContent).then(() => say('copied'), select); } catch { select(); }
};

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
  document.title = zh ? 'macime：打英文会猜词的中文输入法' : title;
  for (const [e, a, b] of texts) e.innerHTML = zh ? b : a;
  for (const [e, a, b] of labels) e.setAttribute('aria-label', zh ? b : a);
  $('lang').textContent = zh ? 'English' : '中文';
  $('lang').lang = zh ? 'en' : 'zh-CN';
}
$('lang').onclick = () => {
  speak(lang === 'zh' ? 'en' : 'zh');
  try { localStorage.setItem('lang', lang); } catch {}
  fit();
};
let kept; try { kept = localStorage.getItem('lang'); } catch {}
if (kept === 'zh') speak('zh');

const fit = () => { draw(); drawEn(); if (current) rest(); };
addEventListener('resize', fit);
draw(); drawEn(); place();
document.fonts?.ready.then(fit);
document.fonts?.addEventListener('loadingdone', fit);
}
