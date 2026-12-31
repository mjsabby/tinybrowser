// Does what input/name.txt says with input/name.html in Chromium and writes input/name.ref:
//   node crates/engine/tests/record.js [name…]     (needs Playwright)
const { chromium } = require('playwright');
const fs = require('fs');
process.chdir(__dirname + '/input');
const all = fs.readdirSync('.').filter((f) => f.endsWith('.txt')).map((f) => f.slice(0, -4));
const names = process.argv.length > 2 ? process.argv.slice(2) : all;
(async () => {
  const b = await chromium.launch({ args: ['--font-render-hinting=none', '--disable-lcd-text', '--hide-scrollbars', '--force-color-profile=srgb'] });
  await Promise.all(names.map(async (name) => {
    const isTouch = /touch/.test(name);
    const c = await b.newContext({ viewport: { width: 800, height: 600 }, hasTouch: isTouch });
    const p = await c.newPage();
    const out = [];
    p.on('console', (m) => out.push(m.text()));
    p.on('pageerror', (e) => out.push('error: ' + e.message));
    p.on('dialog', (d) => { out.push('dialog: ' + d.message()); d.dismiss(); });
    const files = [];
    p.on('filechooser', (f) => { out.push('chooser ' + f.isMultiple()); files.push(f); });
    await p.goto('file://' + process.cwd() + '/' + name + '.html');
    const cdp = isTouch ? await c.newCDPSession(p) : null;
    const fingers = new Map();
    const place = async (a) => {
      if (!/^[#.a-z]/i.test(a[0] ?? '')) return [+a[0], +a[1]];
      const r = await p.evaluate((s) => { const r = document.querySelector(s).getBoundingClientRect(); return [r.x, r.y, r.width, r.height]; }, a[0]);
      return a.length > 1 ? [r[0] + +a[1], r[1] + +a[2]] : [Math.floor(r[0] + r[2] / 2), Math.floor(r[1] + r[3] / 2)];
    };
    for (const line of fs.readFileSync(name + '.txt', 'utf8').split('\n')) {
      const [what, ...a] = line.trim().split(' ');
      if (!what || what === '//') continue;
      await p.evaluate((l) => console.log('> ' + l), line.trim());
      const m = p.mouse, k = p.keyboard;
      if (what === 'move') await m.move(...await place(a));
      else if (what === 'down') await m.down({ button: a[0] ?? 'left' });
      else if (what === 'up') await m.up({ button: a[0] ?? 'left' });
      else if (what === 'click') { await m.move(...await place(a)); await m.down(); await m.up(); }
      else if (what === 'double') { await m.move(...await place(a)); await m.down(); await m.up(); await m.down({ clickCount: 2 }); await m.up({ clickCount: 2 }); }
      else if (what === 'triple') { await m.move(...await place(a)); for (const clickCount of [1, 2, 3]) { await m.down({ clickCount }); await m.up({ clickCount }); } }
      else if (what === 'wheel') await m.wheel(+a[0], +a[1]);
      else if (what === 'key') await k.press(a[0]);
      else if (what === 'hold') await k.down(a[0]);
      else if (what === 'release') await k.up(a[0]);
      else if (what === 'type') await k.type(line.trim().slice(5));
      else if (what === 'wait') await p.waitForTimeout(+a[0]);
      else if (what === 'eval') await p.evaluate(line.trim().slice(5));
      else if (what === 'touch') {
        const id = +a[0], kind = a[1];
        if (kind !== 'up') { const [x, y] = await place(a.slice(2)); fingers.set(id, { x, y, id }); }
        else fingers.delete(id);
        await cdp.send('Input.dispatchTouchEvent', { type: { down: 'touchStart', move: 'touchMove', up: fingers.size ? 'touchMove' : 'touchEnd' }[kind], touchPoints: [...fingers.values()] });
      } else throw new Error(what);
      await p.waitForTimeout(what === 'wheel' ? 400 : 40);
    }
    fs.writeFileSync(name + '.ref', out.join('\n') + '\n');
    await c.close();
  }));
  await b.close();
})();
