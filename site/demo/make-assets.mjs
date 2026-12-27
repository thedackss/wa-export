// Draws the pictures and PDFs of the demo chat. Needs playwright-core and ffmpeg.
//   PLAYWRIGHT=/path/to/playwright-core CHROME=/path/to/chrome node demo/make-assets.mjs
import { execFileSync } from 'node:child_process';
import { createRequire } from 'node:module';
import { rmSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { chats } from './chat.mjs';

const { chromium } = createRequire(import.meta.url)(process.env.PLAYWRIGHT ?? 'playwright-core');
const here = (path) => fileURLToPath(new URL(path, import.meta.url));
const browser = await chromium.launch({ executablePath: process.env.CHROME });
const page = await browser.newPage({ viewport: { width: 1300, height: 1300 } });

await page.goto('file://' + here('pictures.html'));
for (const id of ['valley', 'house']) {
  await page.locator('#' + id).screenshot({ path: here(`assets/${id}.jpg`), type: 'jpeg', quality: 82 });
}
await page.locator('#sticker').screenshot({ path: here('assets/sticker.png'), omitBackground: true });
execFileSync('ffmpeg', ['-v', 'error', '-y', '-i', here('assets/sticker.png'), '-c:v', 'libwebp', '-frames:v', '1', '-quality', '85', here('assets/sticker.webp')]);
rmSync(here('assets/sticker.png'));

for (const [lang, { pdf }] of Object.entries(chats)) {
  const rows = pdf.days.map(([day, plan]) => `<h2>${day}</h2><p>${plan}</p>`).join('');
  await page.setContent(`<style>body{font:15px/1.6 Georgia,serif;margin:60px;color:#222}h1{font-size:30px;border-bottom:3px solid #3ecb86;padding-bottom:12px}h2{font-size:17px;margin:26px 0 2px}p{margin:0}</style><h1>${pdf.title}</h1>${rows}`);
  await page.pdf({ path: here(`assets/itinerary.${lang}.pdf`), format: 'A5' });
}
await browser.close();
