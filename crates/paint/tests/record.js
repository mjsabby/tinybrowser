// Takes pictures of pages with Chromium: `node record.js pages/*.html`. Needs Playwright,
// and `cargo build -p tb-layout --profile fast --examples` for the font.
const { chromium } = require('playwright');
const { execFileSync } = require('child_process');
const fs = require('fs');
const path = require('path');

(async () => {
  const work = fs.mkdtempSync(path.join(require('os').tmpdir(), 'paint-'));
  execFileSync(path.join(__dirname, '../../../target/fast/examples/boxes'), ['--font', work + '/boxes.ttf']);
  const font = fs.readFileSync(work + '/boxes.ttf').toString('base64');
  fs.rmSync(work, { recursive: true });
  const args = ['--font-render-hinting=none', '--disable-lcd-text', '--hide-scrollbars', '--force-color-profile=srgb'];
  const browser = await chromium.launch({ args });
  const page = await browser.newPage({ viewport: { width: 1024, height: 768 } });
  for (const file of process.argv.slice(2)) {
    await page.goto('file://' + path.resolve(file));
    const text = `@font-face { font-family: Boxes; src: url(data:font/ttf;base64,${font}) }`;
    await page.evaluate(async text => {
      const style = document.createElement('style');
      style.textContent = text;
      document.head.append(style);
      await document.fonts.load('16px Boxes');
      for (const e of document.querySelectorAll('[data-scroll]')) {
        const [x, y] = e.dataset.scroll.split(' ');
        (e === document.documentElement ? window : e).scrollTo(+x, +y);
      }
    }, text);
    await page.screenshot({ path: file.replace(/\.html$/, '.png') });
  }
  await browser.close();
})();
