// Checks a built site: links, old addresses, contrast, page width and the keyboard.
// node check.mjs <built folder> [old addresses.json] [search words]
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { chromium, each, large } from './browser.mjs';
import { serve } from './serve.mjs';

const [built = 'dist', oldFile, words = 'cost'] = process.argv.slice(2);
const site = await serve(built);
const problems = [];
const done = {};
const bad = (where, what) => problems.push(`${where}: ${what}`);

const files = readdirSync(built, { recursive: true }).map((file) => file.replaceAll('\\', '/')).filter((file) => file.endsWith('.html'));
const html = new Map(files.map((file) => [`/${file.replace(/index\.html$/, '')}`, readFileSync(join(built, file), 'utf8')]));
const isMoved = (text) => text.includes('<title>This page has moved</title>');
const pages = [...html].filter(([path, text]) => !isMoved(text) && !path.endsWith('.html')).map(([path]) => path);
const ids = new Map([...html].map(([path, text]) => [path, new Set([...text.matchAll(/\sid="([^"]+)"/g)].map((match) => match[1]))]));

let links = 0;
for (const [path, text] of html) {
  const seen = new Set();
  for (const [, id] of text.matchAll(/\sid="([^"]+)"/g)) {
    if (seen.has(id)) bad(path, `the id ${id} is used twice`);
    seen.add(id);
  }
  for (const [, address] of text.matchAll(/\s(?:href|src)="([^"]+)"/g)) {
    if (/^(https?:|mailto:|data:)/.test(address)) continue;
    links += 1;
    const target = new URL(address.replaceAll('&amp;', '&'), `http://x${path}`);
    const known = html.has(target.pathname);
    if (!known && (await fetch(site.address + target.pathname)).status !== 200) bad(path, `dead link ${address}`);
    else if (known && target.hash && !ids.get(target.pathname).has(decodeURIComponent(target.hash.slice(1)))) bad(path, `no section ${address}`);
  }
}
done['internal links'] = links;

const browser = await chromium.launch();
const bigText = await chromium.launch(large);

if (oldFile) {
  const old = JSON.parse(readFileSync(oldFile, 'utf8'));
  await each(old, async (address) => {
    const context = await browser.newContext();
    const page = await context.newPage();
    const answer = await page.goto(site.address + address);
    if (answer.status() !== 200) bad(address, `answers ${answer.status()}`);
    await page.waitForFunction(() => document.title !== 'This page has moved', null, { timeout: 5000 }).catch(() => bad(address, 'does not go on'));
    await page.waitForTimeout(200);
    await page.waitForLoadState();
    const state = await page.evaluate(() => ({ hash: location.hash, found: !location.hash || Boolean(document.getElementById(decodeURIComponent(location.hash.slice(1)))) }));
    if (!state.found) bad(address, `ends at a missing section ${state.hash}`);
    await context.close();
  });
  done['old addresses'] = old.length;
}

/** Runs in the page. Compares each piece of text with the colour behind it. */
function measure() {
  const canvas = Object.assign(document.createElement('canvas'), { width: 1, height: 1 }).getContext('2d', { willReadFrequently: true });
  const read = (colour) => {
    canvas.clearRect(0, 0, 1, 1);
    canvas.fillStyle = colour;
    canvas.fillRect(0, 0, 1, 1);
    return [...canvas.getImageData(0, 0, 1, 1).data];
  };
  const light = ([r, g, b]) => {
    const [x, y, z] = [r, g, b].map((v) => (v / 255 <= 0.04045 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4));
    return 0.2126 * x + 0.7152 * y + 0.0722 * z;
  };
  const behind = (element) => {
    for (let e = element; e; e = e.parentElement) {
      const colour = read(getComputedStyle(e).backgroundColor);
      if (colour[3] === 255) return colour;
    }
    return [255, 255, 255];
  };
  const found = [];
  let texts = 0;
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const element = node.parentElement;
    if (!node.data.trim() || !element?.checkVisibility({ visibilityProperty: true }) || element.closest('script, style, noscript')) continue;
    const style = getComputedStyle(element);
    const [a, b] = [light(read(style.color)), light(behind(element))];
    const ratio = (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
    const size = Number.parseFloat(style.fontSize);
    const need = size >= 24 || (size >= 18.66 && Number(style.fontWeight) >= 700) ? 3 : 4.5;
    texts += 1;
    if (ratio < need) found.push(`contrast ${ratio.toFixed(2)}: ${node.data.trim().slice(0, 40)}`);
  }
  const wide = document.documentElement.scrollWidth - innerWidth;
  if (wide > 0) found.push(`the page is ${wide}px too wide`);
  for (const element of document.querySelectorAll('main :is(h1, h2, h3, p, li, strong, span, figcaption), .bar *, .pages a')) {
    const box = element.getBoundingClientRect();
    if (!box.width || element.closest('table, pre, .skip') || !element.checkVisibility()) continue;
    if (box.right > innerWidth + 1 || box.left < -1) found.push(`outside the window: ${element.textContent.trim().slice(0, 40)}`);
  }
  for (const box of document.querySelectorAll('.flow__box')) if (box.scrollWidth > box.clientWidth + 1) found.push(`cut in a diagram: ${box.textContent.trim().slice(0, 40)}`);
  return { found, texts };
}

let views = 0;
let texts = 0;
const looks = pages.flatMap((path) =>
  [[1440, 100], [768, 100], [390, 100], [1440, 200], [390, 200]].flatMap(([width, text]) => ['light', 'dark'].map((theme) => ({ path, width, text, theme }))),
);
await each(looks, async ({ path, width, text, theme }) => {
  const page = await (text === 200 ? bigText : browser).newPage({ viewport: { width, height: 900 }, colorScheme: theme });
  page.on('pageerror', (error) => bad(path, error.message));
  await page.goto(site.address + path);
  const result = await page.evaluate(measure);
  views += 1;
  texts += result.texts;
  for (const what of new Set(result.found)) bad(`${path} ${width}px ${theme} text ${text}%`, what);
  await page.close();
});
done.views = views;
done['texts measured for contrast'] = texts;

const press = async (page, key, times = 1) => {
  for (let i = 0; i < times; i += 1) await page.keyboard.press(key);
};
const focus = (page) => page.evaluate(() => document.activeElement?.closest('.pages, .contents, .folded, .finder, .bar')?.className.split(' ')[0] ?? '');
await each(pages, async (path) => {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  await page.goto(site.address + path);
  const wanted = await page.evaluate(() => ['.pages', '.contents', '.bar'].flatMap((area) => [...document.querySelectorAll(`${area} :is(a, button)`)]).filter((e) => e.checkVisibility()).length);
  const reached = new Set();
  let unseen = 0;
  const limit = (await page.locator('a, button, summary, [tabindex]').count()) + 5;
  for (let i = 0; i < limit; i += 1) {
    await press(page, 'Tab');
    const now = await page.evaluate(() => {
      const e = document.activeElement;
      if (!e || e === document.body) return null;
      const area = e.closest('.pages, .contents, .bar');
      const box = e.getBoundingClientRect();
      const visible = getComputedStyle(e).outlineStyle !== 'none' && box.bottom > 0 && box.top < innerHeight;
      return { key: area ? `${area.className} ${e.textContent.trim()} ${e.getAttribute('aria-label')} ${e.getAttribute('href')}` : '', visible };
    });
    if (!now) break;
    if (now.key) reached.add(now.key);
    if (!now.visible) unseen += 1;
  }
  if (reached.size < wanted) bad(path, `Tab reaches ${reached.size} of ${wanted} controls in menu, outline and bar`);
  if (unseen) bad(path, `${unseen} focused controls have no visible mark`);
  await page.close();
});
done['pages walked with Tab'] = pages.length;

for (const width of [1440, 390]) {
  const page = await browser.newPage({ viewport: { width, height: 844 } });
  const where = `keyboard at ${width}px`;
  await page.goto(site.address + pages.find((path) => path !== '/'));
  await press(page, 'Tab');
  if ((await page.evaluate(() => document.activeElement?.className)) !== 'skip') bad(where, 'the first stop is not the skip link');
  await press(page, '/');
  if ((await focus(page)) !== 'finder') bad(where, '/ does not open the search');
  await page.keyboard.type(words);
  await page.waitForSelector('.finder li a', { timeout: 5000 }).catch(() => bad(where, `no result for ${words}`));
  await press(page, 'ArrowDown');
  const goal = await page.evaluate(() => document.activeElement?.getAttribute('href'));
  if (!goal) bad(where, 'the arrow does not reach a result');
  for (const theme of ['light', 'dark']) {
    await page.evaluate((next) => (document.documentElement.dataset.theme = next), theme);
    for (const what of (await page.evaluate(measure)).found) bad(`${where}, search open, ${theme}`, what);
  }
  await press(page, 'Escape');
  await page.waitForTimeout(100);
  if ((await focus(page)) !== 'bar') bad(where, 'Escape does not return to the search button');
  await press(page, 'Control+k');
  await page.waitForSelector('.finder li a');
  await press(page, 'ArrowDown');
  await Promise.all([page.waitForURL((url) => url.pathname === new URL(goal, site.address).pathname), press(page, 'Enter')]).catch(() => bad(where, 'Enter does not open a result'));
  await page.waitForLoadState();
  if (width === 390) {
    await page.goto(site.address + pages.find((path) => path !== '/'));
    await page.focus('.pages-toggle');
    await press(page, 'Enter');
    if ((await focus(page)) !== 'pages') bad(where, 'the menu does not take the focus');
    for (let i = 0; i < 60; i += 1) {
      await press(page, 'Tab');
      const at = await focus(page);
      if (at && at !== 'pages') bad(where, `Tab leaves the open menu to ${at}`);
    }
    await press(page, 'Escape');
    if (!(await page.evaluate(() => document.activeElement?.classList.contains('pages-toggle')))) bad(where, 'Escape does not return to the menu button');
    await page.focus('.folded summary');
    await press(page, 'Enter');
    await press(page, 'Tab');
    if ((await focus(page)) !== 'folded') bad(where, 'the outline cannot be reached');
  }
  await page.close();
}

await browser.close();
await bigText.close();
site.close();
for (const [what, count] of Object.entries(done)) console.log(`${count} ${what}`);
for (const line of [...new Set(problems)].slice(0, 80)) console.log(`PROBLEM ${line}`);
console.log(problems.length ? `${problems.length} problems` : 'No problems');
process.exitCode = problems.length ? 1 : 0;
