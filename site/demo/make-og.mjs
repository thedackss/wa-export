// Makes the images for shared links from the built site. Usage, with `pnpm preview --port 4399` running:
//   PLAYWRIGHT=... CHROME=... node demo/make-og.mjs http://localhost:4399
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';

const { chromium } = createRequire(import.meta.url)(process.env.PLAYWRIGHT ?? 'playwright-core');
const browser = await chromium.launch({ executablePath: process.env.CHROME });
for (const [lang, path] of [['en', '/'], ['es', '/es/']]) {
  const page = await browser.newPage({ viewport: { width: 1200, height: 630 }, colorScheme: 'light' });
  await page.goto(process.argv[2] + path);
  await page.addStyleTag({ content: `
    nav, .top .zar, .intro, .actions, .terms, .demo figcaption, .demo p, main > section:not(.hero), footer { display: none !important; }
    .top { position: absolute; left: 72px; top: 52px; width: auto; padding: 0; font-size: 24px; } .brand img { width: 44px; height: 44px; }
    .wrap.hero { width: 1056px; height: 630px; padding: 0; grid-template-columns: 1fr 380px; gap: 56px; align-items: center; }
    h1 { font-size: 66px; } .pitch { padding-top: 50px; }
    .pitch::after { content: "wa.zar.software"; display: block; margin-top: 30px; font: 600 24px var(--mono); color: var(--soft); }
    .demo { align-self: start; margin-top: 56px; } body { height: 630px; overflow: hidden; }` });
  await page.waitForTimeout(900);
  await page.screenshot({ path: fileURLToPath(new URL(`../public/og-${lang}.png`, import.meta.url)) });
}
await browser.close();
