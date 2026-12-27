// Exports the invented chat with the real app, so the demo is what people will get.
//   node demo/make-demo.mjs /path/to/wa-export
// Voice notes are transcribed for real: faster-whisper has to be installed for the app.
import { execFileSync } from 'node:child_process';
import { copyFileSync, cpSync, mkdirSync, mkdtempSync, readdirSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { fileURLToPath } from 'node:url';
import { chats } from './chat.mjs';

const app = resolve(process.argv[2]);
const here = (path) => fileURLToPath(new URL(path, import.meta.url));
const GROUP = '120363000000000001@g.us';

for (const [lang, chat] of Object.entries(chats)) {
  const work = mkdtempSync(join(tmpdir(), 'wa-export-demo-'));
  const run = (...args) => execFileSync(app, ['--data-dir', join(work, 'data'), '-o', join(work, 'exports'), '--offline', ...args], { env: { ...process.env, WA_EXPORT_LANG: lang } });
  run('chats'); // creates the database
  const db = new DatabaseSync(join(work, 'data', 'store.sqlite'));
  db.prepare('INSERT INTO chats (jid, name, is_group, last_message_ts) VALUES (?, ?, 1, 1)').run(GROUP, chat.title);
  const insert = db.prepare(`INSERT INTO messages (chat_jid, msg_id, sender_jid, push_name, from_me, timestamp, kind,
    text, caption, has_media, media_mime, media_filename, media_seconds, quoted_msg_id, quoted_sender_jid, quoted_text, raw_proto)
    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, x'')`);

  const media = join(work, 'media');
  mkdirSync(media);
  const people = [...new Set(chat.messages.map((m) => m.from).filter(Boolean))];
  const jid = (name) => (name ? `${people.indexOf(name) + 1}@lid` : null);
  chat.messages.forEach((m, i) => {
    const file = m.photo ? [m.photo, 'image', 'image/jpeg', 'jpg']
      : m.voice ? [`${m.voice}.${lang}.ogg`, 'voice', 'audio/ogg; codecs=opus', 'ogg']
      : m.sticker ? ['sticker.webp', 'sticker', 'image/webp', 'webp']
      : m.pdf ? [`itinerary.${lang}.pdf`, 'document', 'application/pdf', 'pdf'] : null;
    const seconds = Math.floor(new Date(m.t).getTime() / 1000), id = `DEMO${String(i).padStart(6, '0')}`;
    let duration = null;
    if (file) {
      const source = here(`assets/${file[0]}`);
      if (m.voice) duration = Math.round(Number(execFileSync('ffprobe', ['-v', 'error', '-show_entries', 'format=duration', '-of', 'csv=p=0', source])));
      // The name the app gives to a file it downloads
      const stamp = new Date(seconds * 1000).toISOString().replace(/[-:]/g, '').replace('T', '-').slice(0, 15);
      const name = m.pdf ? `${id}_${chat.pdf.file.replace(/\.pdf$/, '').replace(/ /g, '_')}` : `${file[1]}_${id}`;
      copyFileSync(source, join(media, `${stamp}_${name}.${file[3]}`));
    }
    const quoted = m.reply === undefined ? null : chat.messages[m.reply];
    insert.run(GROUP, id, jid(m.from), m.from, m.from ? 0 : 1, seconds, file?.[1] ?? 'text',
      file ? null : m.text, file ? m.text ?? null : null, file ? 1 : 0, file?.[2] ?? null, m.pdf ? chat.pdf.file : null, duration,
      quoted ? `DEMO${String(m.reply).padStart(6, '0')}` : null, quoted ? jid(quoted.from) : null, quoted?.text ?? null);
  });
  // Quoted people are looked up as contacts
  for (const name of people) db.prepare('INSERT INTO contacts (jid, notify) VALUES (?, ?)').run(jid(name), name);
  db.close();

  run('export', chat.title, '--no-media');
  const folder = join(work, 'exports', readdirSync(join(work, 'exports'))[0]);
  cpSync(media, join(folder, 'media'), { recursive: true });
  const report = run('export', chat.title, '--transcribe', 'local', '--local-model', 'small', '--language', lang).toString();
  if (/WARNING/.test(report)) throw new Error(report);

  const target = here(`../public/demo/${lang}`);
  rmSync(target, { recursive: true, force: true });
  mkdirSync(target, { recursive: true });
  copyFileSync(join(folder, 'index.html'), join(target, 'index.html'));
  cpSync(join(folder, 'media'), join(target, 'media'), { recursive: true });
  console.log(lang, report.match(/Totals: *(.*)/)[1], Math.round(readdirSync(join(target, 'media')).reduce((sum, f) => sum + statSync(join(target, 'media', f)).size, 0) / 1024) + ' KB of files');
  rmSync(work, { recursive: true });
}
