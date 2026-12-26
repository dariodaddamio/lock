// Takes pictures of a built site.
// node shots.mjs <built folder> <picture folder> <long page> <search words>
import { mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { chromium, each, large } from './browser.mjs';
import { serve } from './serve.mjs';

const [built = 'dist', folder = 'shots', long = '/', words = 'cost'] = process.argv.slice(2);
mkdirSync(folder, { recursive: true });
const site = await serve(built);
const browsers = { 100: await chromium.launch(), 200: await chromium.launch(large) };
const jobs = [];
for (const [width, height] of [[1440, 900], [768, 1024], [390, 844]])
  for (const theme of ['light', 'dark']) {
    for (const part of ['start', 'long', 'search', ...(width === 390 ? ['menu'] : [])]) jobs.push({ width, height, theme, part, text: 100 });
    if (width !== 768) jobs.push({ width, height, theme, part: 'long', text: 200 });
  }
await each(jobs, async ({ width, height, theme, part, text }) => {
  const page = await browsers[text].newPage({ viewport: { width, height }, colorScheme: theme, deviceScaleFactor: 2 });
  await page.goto(site.address + (part === 'long' ? long : '/'));
  await page.evaluate(() => document.fonts.ready);
  const name = join(folder, `${part}-${width}-${theme}${text === 200 ? '-text200' : ''}`);
  if (part === 'search') {
    await page.keyboard.press('/');
    await page.keyboard.type(words);
    await page.waitForSelector('.finder li a');
    await page.waitForTimeout(300);
  }
  if (part === 'menu') await page.click('.pages-toggle');
  await page.screenshot({ path: `${name}.png` });
  if (part === 'start' || part === 'long') await page.screenshot({ path: `${name}-full.png`, fullPage: true });
  await page.close();
});
await Promise.all(Object.values(browsers).map((browser) => browser.close()));
site.close();
console.log(`${jobs.length} views in ${folder}`);
