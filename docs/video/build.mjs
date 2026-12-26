// Makes the film on the Overview page from recorded.json. Needs Playwright and ffmpeg.
// node video/build.mjs [folder for the frames], in docs/
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { chromium, each } from '../theme/tools/browser.mjs';
import { scenes, still } from './script.mjs';

const RATE = 30;
const here = dirname(fileURLToPath(import.meta.url));
const frames = process.argv[2] ?? mkdtempSync(join(tmpdir(), 'lock-film-'));
const film = join(here, '../public/lock-demo.mp4');
const picture = join(here, '../public/lock-demo.webp');
mkdirSync(frames, { recursive: true });

const browser = await chromium.launch({ args: ['--allow-file-access-from-files'] });
const open = async () => {
  const page = await browser.newPage({ viewport: { width: 1600, height: 900 } });
  await page.goto(pathToFileURL(join(here, 'film.html')).href);
  return { page, seconds: await page.evaluate((script) => window.start(script), scenes) };
};
const lanes = await Promise.all([open(), open(), open(), open()]);
const problems = await lanes[0].page.evaluate(() => window.cutOff());
if (problems.length) throw new Error(problems.join('\n'));
const count = Math.round(lanes[0].seconds * RATE);
await each(lanes.map((lane, index) => [lane.page, index]), async ([page, index]) => {
  for (let frame = index; frame < count; frame += lanes.length) {
    await page.evaluate((time) => window.seek(time), frame / RATE);
    await page.screenshot({ path: join(frames, `${String(frame).padStart(4, '0')}.png`) });
  }
});
await browser.close();

const ffmpeg = (...options) => execFileSync('ffmpeg', ['-y', '-loglevel', 'error', ...options], { stdio: 'inherit' });
ffmpeg('-framerate', String(RATE), '-i', join(frames, '%04d.png'), '-an', '-c:v', 'libx264', '-preset', 'slow', '-crf', '20',
  '-vf', 'scale=out_color_matrix=bt709:out_range=tv,format=yuv420p', '-colorspace', 'bt709', '-color_primaries', 'bt709', '-color_trc', 'bt709',
  '-movflags', '+faststart', '-map_metadata', '-1', film);
ffmpeg('-i', join(frames, `${String(Math.round(still * RATE)).padStart(4, '0')}.png`), '-quality', '85', picture);
console.log(`${count / RATE} s, film ${Math.round(statSync(film).size / 1024)} KB, still picture ${Math.round(statSync(picture).size / 1024)} KB, frames in ${frames}`);
