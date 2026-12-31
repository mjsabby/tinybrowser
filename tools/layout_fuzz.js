// Compares random pages with Chromium: `node tools/layout_fuzz.js mode count [seed]`, where the
// mode is one of block, inline, flex, grid, table, abs and mixed. Pages that differ are made as
// small as possible and printed. Needs Playwright with its Chromium, and
//   cargo build -p tb-layout --profile fast --examples
// SHOW=n prints n pages, RATIO=1 also uses `aspect-ratio`, and KEEP=file adds the pages that are
// the same to a file for `crates/layout/tests/random.txt`.
const { chromium } = require('playwright');
const fs = require('fs');
const { execFileSync } = require('child_process');
const BIN = require('path').join(__dirname, '../target/fast/examples/boxes');
const WORK = fs.mkdtempSync(require('path').join(require('os').tmpdir(), 'layout-fuzz-'));
const [mode, count, seed0] = [process.argv[2] || 'mixed', +(process.argv[3] || 200), +(process.argv[4] || 1)];
const SHOW = +(process.env.SHOW || 6);
let state = seed0 * 7919 + 13;
const rnd = () => {
  state = (state + 0x6d2b79f5) | 0;
  let t = Math.imul(state ^ (state >>> 15), 1 | state);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};
const int = n => Math.floor(rnd() * n),
  pick = l => l[int(l.length)],
  chance = p => rnd() < p;
const len = ['0', '5px', '10px', '20px', '33px', '50px', '100px', '2em'],
  pct = ['10%', '25%', '50%', '100%'];
const size = [...len, ...pct, 'auto', 'min-content', 'max-content', 'fit-content', '150px', '200px', '300px'];
const words = ['a', 'bb', 'ccc', 'dddd', 'eeeee', 'ffffffff'];
const text = n => Array.from({ length: 1 + int(n) }, () => pick(words)).join(' ');
const align = ['normal', 'stretch', 'flex-start', 'flex-end', 'center', 'start', 'end', 'baseline'];
const dist = [
  'normal',
  'flex-start',
  'flex-end',
  'center',
  'start',
  'end',
  'space-between',
  'space-around',
  'space-evenly',
  'stretch',
];
function boxStyle(s, k) {
  if (chance(0.35 * k)) s.width = pick(size);
  if (chance(0.3 * k)) s.height = pick(size);
  if (chance(0.12 * k)) s['min-width'] = pick(size.filter(x => x != 'auto'));
  if (chance(0.12 * k)) s['max-width'] = pick(size.filter(x => x != 'auto'));
  if (chance(0.12 * k)) s['min-height'] = pick(size.filter(x => x != 'auto' && !/content/.test(x)));
  if (chance(0.12 * k)) s['max-height'] = pick(size.filter(x => x != 'auto' && !/content/.test(x)));
  if (chance(0.3 * k))
    s.margin = Array.from({ length: 1 + int(4) }, () => pick([...len, '-5px', '-10px', 'auto', '10%'])).join(' ');
  if (chance(0.25 * k))
    s.padding = Array.from({ length: 1 + int(2) }, () => pick(['0', '3px', '7px', '10px', '5%'])).join(' ');
  if (chance(0.25 * k)) s.border = pick(['1px', '3px', '6px']) + ' solid';
  if (chance(0.15 * k)) s['box-sizing'] = 'border-box';
  if (chance(0.08 * k)) s.overflow = pick(['hidden', 'auto', 'scroll', 'clip']);
  if (chance(0.06 * k)) {
    if (process.env.RATIO) s['aspect-ratio'] = pick(['1/1', '2/1', '1/2']);
    for (const x of ['min-width', 'max-width', 'min-height', 'max-height']) if (/content/.test(s[x])) delete s[x];
  }
  if (chance(0.06 * k)) {
    s.position = 'relative';
    s[pick(['left', 'top', 'right', 'bottom'])] = pick(['5px', '-7px', '10%']);
  }
}
function textStyle(s) {
  if (chance(0.12)) s['font-size'] = pick(['10px', '24px', '30px']);
  if (chance(0.12)) s['line-height'] = pick(['1', '1.5', '30px', 'normal', '2']);
  if (chance(0.1)) s['text-align'] = pick(['left', 'right', 'center', 'justify', 'start', 'end']);
  if (chance(0.05)) s['white-space'] = pick(['nowrap', 'pre-wrap', 'pre-line', 'pre', 'normal']);
  if (chance(0.05)) s['text-indent'] = pick(['10px', '10%', '-5px']);
  if (chance(0.04)) s['overflow-wrap'] = pick(['anywhere', 'break-word']);
  if (chance(0.04)) s['word-break'] = 'break-all';
  if (chance(0.04)) s.direction = pick(['rtl', 'ltr']);
  if (chance(0.03)) s['letter-spacing'] = pick(['2px', '1px']);
}
let img = 0;
function inline(depth, m) {
  const r = rnd();
  if (r < 0.5 || depth <= 0) return text(6);
  const s = {};
  textStyle(s);
  delete s['text-indent'];
  delete s.direction;
  if (r < 0.75) {
    if (chance(0.3)) s.padding = pick(['3px', '2px 7px', '0 10px']);
    if (chance(0.2)) s.border = pick(['1px', '3px']) + ' solid';
    if (chance(0.2)) s.margin = pick(['0 5px', '10px', '3px']);
    if (chance(0.3))
      s['vertical-align'] = pick([
        'top',
        'bottom',
        'middle',
        'sub',
        'super',
        'text-top',
        'text-bottom',
        '5px',
        '-50%',
        'baseline',
      ]);
    if (chance(0.08)) {
      s.position = 'relative';
      s.left = '5px';
      s.top = '3px';
    }
    const kids = Array.from({ length: int(4) }, () => inline(depth - 1, m));
    const plain = l =>
      l.forEach(k => {
        if (k.style && (s['vertical-align'] || /top|bottom/.test(k.style['vertical-align'])))
          delete k.style['vertical-align'];
        if (k.tag == 'span' && !k.style.display) plain(k.kids);
      });
    plain(kids);
    if (!kids.length && (s.padding || s.margin || s.border)) kids.push('a');
    if (m.blockin && chance(0.08)) kids.push(block(depth - 1, m));
    return { tag: 'span', style: s, kids };
  }
  if (r < 0.85) return { tag: 'br', style: {}, kids: [] };
  if (r < 0.9) {
    boxStyle(s, 0.5);
    delete s.display;
    if (s.width && /content/.test(s.width)) delete s.width;
    return { tag: 'canvas', attr: ` width="${pick([20, 50, 90])}" height="${pick([10, 40, 60])}"`, style: s, kids: [] };
  }
  boxStyle(s, 0.7);
  s.display = pick(m.inner || ['inline-block', 'inline-block', 'inline-flex', 'inline-grid']);
  if (chance(0.4)) s['vertical-align'] = pick(['top', 'bottom', 'middle', 'text-top', '5px', 'baseline']);
  return { tag: 'span', style: s, kids: chance(0.7) ? [text(3)] : children(depth - 1, m) };
}
function children(depth, m) {
  if (depth <= 0 || chance(m.lines)) return Array.from({ length: 1 + int(4) }, () => inline(Math.min(depth, 2), m));
  return Array.from({ length: 1 + int(4) }, () => (chance(0.06) ? inline(1, m) : block(depth - 1, m)));
}
function flexItem(s) {
  if (chance(0.4))
    s.flex = pick([
      '1',
      '2',
      '1 1 auto',
      '0 0 auto',
      '1 1 100px',
      '0 1 50px',
      '0 0 25%',
      '1 0 0px',
      'none',
      '0.3',
      '0.5 1 auto',
    ]);
  if (chance(0.15)) s['align-self'] = pick(align);
  if (chance(0.08)) s.order = pick(['1', '-1', '2']);
}
function gridItem(s, m) {
  if (chance(0.25)) s['grid-column'] = pick(['1', '2', 'span 2', '1 / 3', '2 / -1', '1 / -1', 'span 3', '3', '-2']);
  if (chance(0.2)) s['grid-row'] = pick(['1', '2', 'span 2', '1 / 3', '2 / 4', '3']);
  if (chance(0.12)) s['justify-self'] = pick(align.filter(x => x != 'baseline'));
  if (chance(0.12)) s['align-self'] = pick(align);
  if (chance(0.06)) s.order = pick(['1', '-1']);
}
const track = () =>
  pick([
    'auto',
    '1fr',
    '2fr',
    '50px',
    '100px',
    '20%',
    'min-content',
    'max-content',
    'minmax(50px, 1fr)',
    'minmax(0, 1fr)',
    'minmax(30px, 100px)',
    'fit-content(80px)',
    'minmax(auto, 60px)',
    'minmax(min-content, 1fr)',
    '0.5fr',
    'minmax(20px, auto)',
  ]);
function gridStyle(s) {
  const n = 1 + int(4);
  if (chance(0.8))
    s['grid-template-columns'] = chance(0.2)
      ? `repeat(${pick(['auto-fill', 'auto-fit'])}, ${pick(['60px', 'minmax(80px, 1fr)', 'minmax(50px, auto)', '30%'])})`
      : Array.from({ length: n }, track).join(' ');
  if (chance(0.35)) s['grid-template-rows'] = Array.from({ length: 1 + int(3) }, track).join(' ');
  if (chance(0.15)) s['grid-auto-rows'] = track();
  if (chance(0.12)) s['grid-auto-columns'] = track();
  if (chance(0.15)) s['grid-auto-flow'] = pick(['column', 'dense', 'column dense']);
  if (chance(0.3)) s.gap = pick(['5px', '10px', '5px 10px', '5%']);
  if (chance(0.2)) s['justify-content'] = pick(dist);
  if (chance(0.2)) s['align-content'] = pick(dist);
  if (chance(0.2)) s['justify-items'] = pick(align.filter(x => x != 'baseline'));
  if (chance(0.2)) s['align-items'] = pick(align);
}
function flexStyle(s) {
  if (chance(0.35)) s['flex-direction'] = pick(['column', 'row-reverse', 'column-reverse', 'column', 'row']);
  if (chance(0.35)) s['flex-wrap'] = pick(['wrap', 'wrap', 'wrap-reverse']);
  if (chance(0.3)) s['justify-content'] = pick(dist);
  if (chance(0.3)) s['align-items'] = pick(align);
  if (chance(0.2)) s['align-content'] = pick(dist);
  if (chance(0.25)) s.gap = pick(['5px', '10px', '5px 10px', '5%']);
}
function table(depth, m) {
  const s = {};
  if (chance(0.3)) s['border-collapse'] = 'collapse';
  if (chance(0.3)) s.width = pick(['200px', '100%', '400px', '50px']);
  if (chance(0.15)) s.height = pick(['100px', '200px']);
  if (chance(0.12)) s['table-layout'] = 'fixed';
  if (chance(0.2)) s['border-spacing'] = pick(['0', '5px', '3px 8px']);
  if (chance(0.3)) s.border = pick(['1px', '4px']) + ' solid';
  if (chance(0.1)) s.margin = pick(['auto', '10px']);
  if (chance(0.1)) s.padding = '5px';
  const cols = 1 + int(4),
    rows = 1 + int(4),
    kids = [];
  if (chance(0.1))
    kids.push({ tag: 'caption', style: chance(0.3) ? { 'caption-side': 'bottom' } : {}, kids: [text(4)] });
  const tr = tag => ({
    tag: 'tr',
    style: chance(0.12) ? { height: pick(['40px', '10px', '60px']) } : {},
    kids: Array.from({ length: s['border-collapse'] || chance(0.8) ? cols : 1 + int(cols) }, () => {
      const c = {};
      if (chance(0.15)) c.width = pick(['50px', '20%', '100px', '10px', '50%']);
      if (chance(0.12)) c.height = pick(['30px', '50px']);
      if (chance(0.2)) c['vertical-align'] = pick(['top', 'middle', 'bottom', 'baseline']);
      if (chance(0.25)) c.border = pick(['1px', '3px', '6px']) + ' ' + pick(['solid', 'dashed']);
      if (chance(0.2)) c.padding = pick(['0', '5px', '2px 10px']);
      if (chance(0.05)) c['white-space'] = 'nowrap';
      textStyle(c);
      if (chance(0.05)) c['min-width'] = '60px';
      if (chance(0.05)) c['max-width'] = '40px';
      delete c.direction;
      const attr =
        (chance(0.12) ? ` colspan="${2 + int(2)}"` : '') +
        (!s['border-collapse'] && chance(0.12) ? ` rowspan="${2 + int(2)}"` : '');
      return { tag, attr, style: c, kids: chance(0.75) ? [text(4)] : children(Math.min(1, depth - 1), m) };
    }),
  });
  const body = Array.from({ length: rows }, () => tr('td'));
  if (chance(0.3)) kids.push({ tag: 'thead', style: {}, kids: [tr('th')] });
  kids.push({ tag: 'tbody', style: {}, kids: body });
  if (chance(0.1)) kids.push({ tag: 'tfoot', style: {}, kids: [tr('td')] });
  return { tag: 'table', style: s, kids };
}
function block(depth, m) {
  const kind = depth < 0 ? 'leaf' : pick(m.kinds);
  if (kind == 'table') return table(depth, m);
  const s = {};
  boxStyle(s, 1);
  textStyle(s);
  let kids;
  if (kind == 'flex' || kind == 'grid') {
    s.display = kind;
    (kind == 'flex' ? flexStyle : gridStyle)(s);
    kids = Array.from({ length: 1 + int(5) }, () => (chance(0.08) ? text(3) : block(depth - 1, m)));
    const column = kind == 'flex' && /column/.test(s['flex-direction']);
    if (column) {
      if (s['align-items'] == 'baseline') delete s['align-items'];
      if (s['flex-wrap']) for (const x of ['width', 'min-width', 'max-width']) if (/content/.test(s[x])) delete s[x];
    }
    for (const k of kids) if (k.style) (kind == 'flex' ? flexItem : gridItem)(k.style, m);
    if (column) for (const k of kids) if (k.style && k.style['align-self'] == 'baseline') delete k.style['align-self'];
  } else if (kind == 'abs') {
    s.position = 'absolute';
    delete s.overflow;
    for (const e of ['left', 'right', 'top', 'bottom'])
      if (chance(0.4)) s[e] = pick(['0', '10px', '20%', '-5px', '50px']);
    if (chance(0.15)) s['justify-self'] = pick(['center', 'start', 'end']);
    if (chance(0.15)) s['align-self'] = pick(['center', 'start', 'end']);
    kids = chance(0.6) ? [text(4)] : children(depth - 1, m);
  } else if (kind == 'leaf') kids = [text(3)];
  else {
    if (kind == 'rel') {
      s.position = 'relative';
    }
    if (chance(0.08)) s.display = 'flow-root';
    kids = chance(0.1) ? [] : children(depth, m);
  }
  return { tag: 'div', style: s, kids };
}
const MODES = {
  block: { kinds: ['block'], lines: 0.3 },
  inline: { kinds: ['block'], lines: 0.9, blockin: true, inner: ['inline-block'] },
  flex: { kinds: ['flex', 'block'], lines: 0.5 },
  grid: { kinds: ['grid', 'block'], lines: 0.5 },
  table: { kinds: ['table'], lines: 0.7 },
  abs: { kinds: ['rel', 'abs', 'block', 'abs'], lines: 0.4 },
  mixed: { kinds: ['block', 'flex', 'grid', 'table', 'rel', 'abs', 'block', 'block'], lines: 0.4, blockin: true },
};
const attrs = n => {
  const s = Object.entries(n.style)
    .map(([k, v]) => `${k}:${v}`)
    .join(';');
  return (n.attr || '') + (s ? ` style="${s}"` : '');
};
const print = n =>
  typeof n == 'string'
    ? n
    : n.tag == 'br' || n.tag == 'img'
      ? `<${n.tag}${attrs(n)}>`
      : `<${n.tag}${attrs(n)}>${n.kids.map(print).join('')}</${n.tag}>`;
const doc = kids =>
  `<!DOCTYPE html>\n<html><head><title>t</title><style>body { font: 16px Boxes; margin: 8px; width: 600px } span { background: #eee }</style></head><body>${kids.map(print).join('')}</body></html>`;
let page;
async function reference(html) {
  return page.evaluate(html => {
    const d = new DOMParser().parseFromString(html, 'text/html');
    document.body.replaceWith(d.body);
    return [...document.querySelectorAll('*')]
      .filter(e => e.localName != 'style' && e.localName != 'title' && e.localName != 'head')
      .map(e => {
        const r = e.getBoundingClientRect();
        return (
          e.localName +
          ' ' +
          (e.getClientRects().length ? [r.x, r.y, r.width, r.height].map(n => n.toFixed(2)).join(' ') : '0 0 0 0')
        );
      });
  }, html);
}
function ours(files) {
  let out;
  try {
    out = execFileSync(BIN, files, {
      maxBuffer: 1 << 28,
      stdio: ['ignore', 'pipe', 'pipe'],
      timeout: 60000,
    }).toString();
  } catch (e) {
    return null;
  }
  return out
    .split('# ')
    .slice(1)
    .map(p =>
      p
        .trim()
        .split('\n')
        .slice(1)
        .filter(l => !/^(style|title|head|meta)\b/.test(l)),
    );
}
function differ(a, b) {
  if (!a || a.length != b.length) return ['length ' + (a && a.length) + ' ' + b.length];
  const out = [];
  a.forEach((l, i) => {
    const x = l.split(' '),
      y = b[i].split(' ');
    if (x[0].startsWith('br') || x[0].startsWith('html') || (y[3] * y[4] == 0 && x[3] * x[4] == 0)) return;
    if (!x.slice(1).every((v, k) => Math.abs(v - y[k + 1]) <= 0.15)) out.push(`${l}   ref ${y.slice(1).join(' ')}`);
  });
  return out;
}
const one = async kids => {
  const html = doc(kids);
  const file = WORK + '/one.html';
  fs.writeFileSync(file, html);
  const o = ours([file]);
  return differ(o && o[0], await reference(html));
};
const clone = x => JSON.parse(JSON.stringify(x));
async function shrink(kids) {
  let tries = 0;
  for (let again = true; again;) {
    again = false;
    // every possible smaller version
    const paths = [];
    const walk = (l, p) =>
      l.forEach((n, i) => {
        paths.push([...p, i]);
        if (n.kids) walk(n.kids, [...p, i]);
      });
    walk(kids, []);
    const at = (root, p) => {
      let l = root;
      for (const i of p.slice(0, -1)) l = l[i].kids;
      return [l, p[p.length - 1]];
    };
    const options = [];
    for (const p of paths) {
      options.push(c => {
        const [l, i] = at(c, p);
        l.splice(i, 1);
      });
      const [l, i] = at(kids, p),
        n = l[i];
      if (typeof n == 'string') {
        if (n.length > 1) {
          options.push(c => {
            const [l, i] = at(c, p);
            l[i] = 'a';
          });
          if (n.includes(' '))
            options.push(c => {
              const [l, i] = at(c, p);
              l[i] = n.split(' ').slice(1).join(' ');
            });
        }
        continue;
      }
      if (n.kids.length && !['tr', 'tbody', 'table', 'thead', 'tfoot', 'td', 'th'].includes(n.tag))
        options.push(c => {
          const [l, i] = at(c, p);
          l.splice(i, 1, ...l[i].kids);
        });
      for (const k of Object.keys(n.style))
        options.push(c => {
          const [l, i] = at(c, p);
          delete l[i].style[k];
        });
      if (n.attr && n.tag != 'canvas')
        options.push(c => {
          const [l, i] = at(c, p);
          l[i].attr = '';
        });
    }
    for (const o of options) {
      if (++tries > 700) return kids;
      const c = clone(kids);
      try {
        o(c);
      } catch {
        continue;
      }
      if ((await one(c)).length) {
        kids = c;
        again = true;
        break;
      }
    }
  }
  return kids;
}
(async () => {
  const b = await chromium.launch({ args: ['--font-render-hinting=none', '--hide-scrollbars'] });
  page = await b.newPage({ viewport: { width: 1024, height: 768 } });
  execFileSync(BIN, ['--font', WORK + '/boxes.ttf']);
  const font = fs.readFileSync(WORK + '/boxes.ttf').toString('base64');
  await page.setContent(
    doc([]).replace('<style>', `<style>@font-face { font-family: Boxes; src: url(data:font/ttf;base64,${font}) } `),
  );
  await page.evaluate(async () => {
    await document.fonts.load('16px Boxes');
  });
  const cases = [],
    files = [],
    refs = [];
  for (let i = 0; i < count; i++) {
    const kids = Array.from({ length: 1 + int(3) }, () => block(1 + int(3), MODES[mode]));
    cases.push(kids);
    const f = `${WORK}/${i}.html`;
    fs.writeFileSync(f, doc(kids));
    files.push(f);
    refs.push(await reference(doc(kids)));
  }
  let all = ours(files),
    bad = [];
  if (!all) {
    all = files.map(f => (ours([f]) || [null])[0]);
    console.log('crashed:', files.filter((f, i) => !all[i]).join(' '));
  }
  all.forEach((o, i) => {
    const d = differ(o, refs[i]);
    if (d.length) bad.push([cases[i], i, d]);
    else if (process.env.KEEP)
      fs.appendFileSync(process.env.KEEP, cases[i].map(print).join('') + '\n' + refs[i].slice(1).join('\n') + '\n\n');
  });
  console.log(`${mode}: ${bad.length} of ${count} pages differ`);
  bad.sort((a, b) => JSON.stringify(a[0]).length - JSON.stringify(b[0]).length);
  for (const [kids, i] of bad.slice(0, SHOW)) {
    const k = await shrink(kids);
    console.log(`--- ${i}: ${k.map(print).join('')}`);
    (await one(k)).slice(0, 4).forEach(d => console.log('   ', d));
  }
  await b.close();
  fs.rmSync(WORK, { recursive: true });
})();
