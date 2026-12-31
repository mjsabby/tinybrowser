// Writes where Chromium puts the elements of pages: `node record.js pages/*.html`. Needs
// Playwright, and `cargo build -p tb-layout --profile fast --examples` for the font.
const { chromium } = require('playwright');
const { execFileSync } = require('child_process');
const fs = require('fs');
const path = require('path');

function rects() {
  const number = v => (Math.abs(v) < 0.005 ? 0 : v).toFixed(2);
  return [...document.querySelectorAll('*')]
    .filter(e => !e.dataset.font)
    .map(e => {
      const r = e.getBoundingClientRect();
      const shown = e.getClientRects().length && getComputedStyle(e).display !== 'contents';
      const area = shown ? [r.x, r.y, r.width, r.height] : [0, 0, 0, 0];
      return `${e.localName}${e.id ? '#' + e.id : ''} ${area.map(number).join(' ')}`;
    })
    .join('\n');
}

(async () => {
  const work = fs.mkdtempSync(path.join(require('os').tmpdir(), 'layout-'));
  execFileSync(path.join(__dirname, '../../../target/fast/examples/boxes'), ['--font', work + '/boxes.ttf']);
  const font = fs.readFileSync(work + '/boxes.ttf').toString('base64');
  fs.rmSync(work, { recursive: true });
  const browser = await chromium.launch({ args: ['--font-render-hinting=none', '--hide-scrollbars'] });
  const page = await browser.newPage({ viewport: { width: 1024, height: 768 } });
  for (const file of process.argv.slice(2)) {
    await page.goto('file://' + path.resolve(file));
    const text = `@font-face { font-family: Boxes; src: url(data:font/ttf;base64,${font}) }`;
    await page.evaluate(async text => {
      const style = document.createElement('style');
      style.dataset.font = 'boxes';
      style.textContent = text;
      document.head.append(style);
      await document.fonts.load('16px Boxes');
    }, text);
    fs.writeFileSync(file.replace(/\.html$/, '.txt'), (await page.evaluate(rects)) + '\n');
  }
  await browser.close();
})();
