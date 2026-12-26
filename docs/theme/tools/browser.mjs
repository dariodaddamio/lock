// Finds a Playwright that has its browser, in the site or on the machine. The site does not depend on it.
import { execFileSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { createRequire } from 'node:module';
import { join } from 'node:path';

function find() {
  const places = [
    () => createRequire(join(process.cwd(), 'package.json'))('playwright'),
    () => createRequire(import.meta.url)('playwright'),
    () => createRequire(join(execFileSync('npm', ['root', '-g'], { encoding: 'utf8', shell: process.platform === 'win32' }).trim(), 'x.js'))('playwright'),
  ];
  for (const place of places) {
    try {
      const found = place();
      if (existsSync(found.chromium.executablePath())) return found;
    } catch {}
  }
  throw new Error('This tool needs Playwright with its browser: npx playwright install chromium');
}

export const { chromium } = find();

/** A browser whose default text is twice as large, like the text setting of a browser. */
export const large = { args: ['--blink-settings=defaultFontSize=32,defaultFixedFontSize=26'] };

/** Runs `work` for each item, a few at a time. */
export async function each(items, work, lanes = 4) {
  const waiting = [...items];
  await Promise.all(
    Array.from({ length: lanes }, async () => {
      for (let item = waiting.shift(); item !== undefined; item = waiting.shift()) await work(item);
    }),
  );
}
