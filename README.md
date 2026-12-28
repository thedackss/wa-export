# WhatsApp Export CLI (`wa-export`)

Exports your WhatsApp chats, with photos, audio, files and transcripts, to pages you can read offline. Made by [zar.software](https://zar.software).

> **Unofficial app.** Not affiliated with, endorsed by or connected to WhatsApp or Meta. It links to your account like WhatsApp Web does, but WhatsApp's terms do not allow unofficial apps, and accounts that use them can be restricted. Use it at your own risk, and only to export your own chats.

What it does:

- Links as a WhatsApp companion device via a terminal QR code (no Android emulator or root required).
- Syncs chats, contacts, LID mappings, and messages into a local SQLite database (`rusqlite` bundled), with optional on-demand history backfill from your phone.
- Interactive terminal app: browse and search your chats, export one or all of them, and set up transcription without installing anything by hand. Every step is also a command, for scripts.
- Downloads photos, videos, voice notes, audio files, stickers, and documents, with automatic phone re-upload requests when older CDN links expire.
- Transcribes voice notes, audio files, and video audio tracks via:
  - Your own computer with an NVIDIA GPU, using the included OpenAI-compatible server in `tool/transcribe-server`.
  - Local CPU Whisper (`faster-whisper` or `whisper` CLI).
  - Any OpenAI-compatible Whisper API (Groq, OpenAI).
- Generates an offline archive for each chat, in its own folder:
  - `index.html`: self-contained offline WhatsApp-style viewer (dark/light toggle, full-text search across messages and transcripts, media filters, photo lightbox, audio/video players, inline transcripts).
  - `chat.md`: clean Markdown transcript with relative `./media/...` links and blockquoted transcripts.
  - `messages.json` and `media/` folder.

## Install

**Windows**, in PowerShell. It also adds the app to the Start menu:

```powershell
irm https://wa.zar.software/install.ps1 | iex
```

**Linux** (64-bit, with glibc 2.31 or newer: Ubuntu 20.04, Debian 11, Fedora 32):

```bash
curl -fsSL https://wa.zar.software/install.sh | sh
```

Then open it by typing `wa-export`. To update, run the same command again. Both install only for your user and check the download against the SHA-256 of the release. You can read them first: [install.ps1](site/public/install.ps1), [install.sh](site/public/install.sh).

The programs of version 0.3.1 and later are built by [GitHub](.github/workflows/release.yml) from this code. With the [GitHub CLI](https://cli.github.com) you can check that a download is one of them:

```bash
gh attestation verify wa-export-linux --repo thedackss/wa-export
```

What changes in each version is in the [changelog](CHANGELOG.md).

You can also download the program from [Releases](https://github.com/thedackss/wa-export/releases/latest) and open it: there is nothing else to install. It is not signed, so Windows may show a warning: choose "More info" and then "Run anyway".

To uninstall, delete `%LOCALAPPDATA%\Programs\wa-export` and its Start menu shortcut on Windows, or `~/.local/bin/wa-export` on Linux. [Your data](#your-data) stays until you delete it.

## Build From Source

The app is in [`tool`](tool). The commands below run from that folder. You need [Rust](https://rustup.rs) 1.95 or newer and a C compiler (`build-essential` on Debian and Ubuntu, the Visual Studio Build Tools on Windows).

```bash
git clone https://github.com/thedackss/wa-export.git
cd wa-export/tool
cargo build --release
./target/release/wa-export
```

The first build takes a few minutes.

## Quick Start

`wa-export` opens the interactive app. The first time it shows a QR code: scan it in WhatsApp on your phone (Linked devices > Link a device) and keep WhatsApp open on it while your chats arrive. The code needs a window of about 70 x 46 characters.

| Key | Action |
|---|---|
| Up, Down, Page Up, Page Down | Move through the chats, down to the `Export all` button |
| Any text | Search by name or number, ignoring accents. `Export all` then exports only the matches. |
| Enter | Open the export options of the selected chat, or press the highlighted button |
| Left, Right | Change the selected option |
| Ctrl+R | Sync again, or reconnect |
| Ctrl+L | Switch between English and Spanish |
| Ctrl+U | How to update, when there is a new version |
| Esc | Go back, clear the search, cancel an export, or quit |
| Ctrl+C | Quit |

The app is in English and Spanish and starts in the language of your computer. The exported chats and the page for the phone use the same one. Commands and `--help` are in English.

Before exporting it asks whether to:

- fetch older messages from your phone (up to 250, up to 1,000, or everything it has),
- include photos, audio and files,
- turn voice notes, audio and videos into text, on this computer or on your server (offered when `TRANSCRIBE_URL` is set).

Transcribing videos on a server also needs `ffmpeg` in `PATH`, or next to the program.

## Other Ways to Build It

The result is a single program that needs nothing else installed: you can copy it to another computer with the same system.

### Windows from Linux

Requires [cargo-xwin](https://github.com/rust-cross/cargo-xwin):

```bash
cargo xwin build --release --target x86_64-pc-windows-msvc
# target/x86_64-pc-windows-msvc/release/wa-export.exe
```

Run it in Windows Terminal.

### Docker (includes `ffmpeg`)

This image has not been tested with a real account yet. If you try it, tell us how it went in an issue.

```bash
docker build -t wa-export .
docker run -it --rm \
  -v "$(pwd)/data:/data" \
  -v "$(pwd)/exports:/exports" \
  wa-export
```

Recovering files from the phone does not work inside Docker unless the container uses the network of the host (`--network host`, on Linux).

## Transcribing on Your Own GPU Server

Most people do not need this: the app itself uses the NVIDIA graphics card of the computer where it runs. The server is for using the card of another computer, and it has not been tested on a real one yet.

Start the server in `tool/transcribe-server` on a Windows or Linux computer with an NVIDIA GPU:

```bash
cd transcribe-server
docker compose up --build -d
# or directly with Python:
pip install -r requirements.txt
python server.py
```

Check it from the computer that runs `wa-export`, with the name or IP of the GPU computer:

```bash
curl http://my-gpu-pc:8000/health
```

Copy `.env.example` to `.env` and set:

```env
TRANSCRIBE_MODE=api
TRANSCRIBE_URL=http://my-gpu-pc:8000/v1/audio/transcriptions
TRANSCRIBE_MODEL=large-v3-turbo
```

The server accepts requests from anyone who can reach it. Outside a network you trust, set `TRANSCRIBE_API_KEY` on both sides.

Transcripts are cached in SQLite by media SHA-256 hash, so re-exporting a chat does not re-transcribe already-processed files.

## Recovering Expired Files

WhatsApp deletes files from its servers after a few weeks. The export then asks your phone for a new copy, but some phones send it locked with a key they do not share, so it cannot be opened. Your phone still keeps its own copies, and the app can get them from there. When files are missing, the last box offers:

- **Get from phone (Android only)**: shows a QR code that opens a page on your phone. Choose the `Media` folder of WhatsApp there:
  - WhatsApp: `Android/media/com.whatsapp/WhatsApp/Media`
  - WhatsApp Business: `Android/media/com.whatsapp.w4b/WhatsApp Business/Media`
- **Look in a folder**: searches a folder on this computer, for example a copy of `Media`.

Files are matched by their content (SHA-256), so names and dates do not matter and two files are never mixed up. Your folders are only read.

About the page for the phone:

- Keep the phone charging: its screen stays on until it finishes. If it turns off, what already arrived is kept: open the page again and choose the same folder.
- The phone has to reach this computer through the network. With a VPN or several networks, press Right to try another address, or set `WA_EXPORT_ADDRESS` to the right IP of this computer.
- It only sends files whose size matches a missing one, straight to this computer and not through the internet. The connection is plain HTTP, so use a network you trust.
- The address has a random secret and works only while the QR screen is open.

iPhones do not give access to the folder of WhatsApp.

## Transcribing on This Computer (CPU)

No GPU server needed; the audio never leaves the computer. In the app, set "Turn audio into text" to "On this computer". The first time it shows what it has to download and from where, and asks before starting: the tool (about 530 MB on disk), the speech model (145 MB to 1.5 GB, depending on the quality) and, if you have an NVIDIA graphics card, its libraries (about 1.9 GB), which make it much faster. Nothing has to be installed before: everything goes into the private folder of the app.

Once installed, the commands use it too:

```bash
wa-export export "Alice" --transcribe local --local-model small --language es
```

## Commands

The examples use `wa-export`. From the `tool` folder, run the built binary as `./target/release/wa-export` (build it with `cargo build --release`).

| Command | What it does | Connects to WhatsApp |
|---|---|---|
| `wa-export` | Opens the interactive app | yes, unless `--offline` |
| `wa-export login` | Links this computer with a QR code and saves the first history | yes |
| `wa-export sync` | Fetches what is new since the last connection | yes |
| `wa-export chats` | Lists the saved chats | no |
| `wa-export search` | Finds messages in the saved chats, also in transcripts | no |
| `wa-export export` | Exports one chat to a folder | yes, unless `--offline` |
| `wa-export logout` | Deletes the saved session from this computer | no |

`wa-export help <command>` prints every option.

### Typical use

```bash
wa-export login                               # once: scan the QR code
wa-export chats                               # find the chat
wa-export export "Alice" --backfill 20        # export it, fetching older messages first
```

### login

```bash
wa-export login
```

Scan the QR code from WhatsApp on your phone (Linked devices > Link a device) and keep WhatsApp open on it until the command ends. It finishes after a minute without new history. The codes expire in under 3 minutes; run the command again to get new ones.

### sync

```bash
wa-export sync
wa-export sync --wait-secs 60                 # wait longer for new messages (default 25)
```

### chats

```bash
wa-export chats                               # the 40 most recent
wa-export chats -n 200                        # up to 200
wa-export chats -s "angel"                    # by name or number, ignoring case and accents
wa-export chats --all                         # include empty chats
```

WhatsApp also sends chats that hold only automatic notices and that the phone does not show; they are hidden unless you pass `--all`. `(no name)` means WhatsApp sent no name for that number. `MESSAGES` includes automatic notices.

### search

Finds messages in all your saved chats, without connecting. It looks in the text, the file names, and what was said in voice notes and videos that have a transcript. Accents and capitals do not matter.

```bash
wa-export search address                      # in every chat, the newest first
wa-export search beach house -C 2             # both words, with 2 messages before and after
wa-export search address --chat "Alice" --since 2026-01-01
```

It shows up to 50 messages; use `-n` for more. It only knows the messages already saved: `sync` brings the new ones, and `export --backfill` the older ones.

### export

```bash
wa-export export                              # choose the chat from a menu
wa-export export "Alice"                      # by name
wa-export export 5512345678                   # by phone number, or part of it
wa-export export "Alice" --since 2026-01-01 --until 2026-06-30
wa-export export "Alice" --offline            # only what is already saved
```

If several chats match, it asks which one. In a script, where it cannot ask, it lists them with their id, which you can use instead of the name. Exporting again updates the same folder and does not download existing media twice. Files that expired on WhatsApp's servers are requested from your phone, so keep WhatsApp open on it.

| Option | Effect |
|---|---|
| `--backfill N` | First ask the phone for up to N batches of older messages, about 50 each. It continues from the oldest saved message and stops when there are no more. Keep WhatsApp open on the phone. |
| `--since`, `--until` | Only messages between these dates (`YYYY-MM-DD`, local time, both included) |
| `--media-folder PATH` | First look for the files in this folder, by content. See [Recovering Expired Files](#recovering-expired-files). |
| `--no-media` | Do not download photos, videos, audio or documents. This also skips transcription. |
| `--no-html`, `--no-markdown` | Do not write `index.html` or `chat.md` |
| `--transcribe MODE` | `off` (existing transcripts are kept), `api` (your GPU server or a hosted API), `local` (this computer's CPU) or `auto` (`api` if a URL or key is set, otherwise `local`) |
| `--language es` | Language of the audio, instead of detecting it |
| `--offline` | Do not connect. Media that was never downloaded is listed as unavailable. |
| `-o PATH` | Where to write exports (see [Your data](#your-data) for the default) |

The result is a folder per chat. See [Your data](#your-data) for where it is. Open its `index.html` in a browser to read it.

### logout

```bash
wa-export logout                              # keep the saved chats
wa-export logout --all                        # also delete saved chats and transcripts
```

This does not unlink the device on WhatsApp's side: remove it on your phone too, in Linked devices. Exported chats are never deleted.

### Your data

The session, messages and transcription tool are kept in a private folder of your user, and the exported chats in another one that is easy to find:

| System | Private data | Exported chats |
|---|---|---|
| Windows | `%LOCALAPPDATA%\wa-export` | `C:\Users\you\wa-export` |
| Linux | `~/.local/share/wa-export` | `~/wa-export` |
| macOS | `~/Library/Application Support/wa-export` | `~/wa-export` |

If there is already a `data` folder with a session next to the program, or where you run it, the app uses it and puts the chats in `exports` beside it. That way you can carry everything on a USB drive. `--data-dir` and `-o` choose other folders.

In the private folder:

- `session.sqlite` holds the keys of the linked device. Anyone with this file can read your WhatsApp: do not share it or commit it.
- `store.sqlite` holds the saved messages and transcripts.
- `whisper` holds the transcription tool, if you installed it. You can delete it at any time.
- `log.txt` says how long each step took and what failed. It has only times and counts, without names, numbers or messages, so you can attach it when you report a problem.

The exported chats are not encrypted.

## Using It With Scripts and AI Agents

The commands work without a keyboard, so a script or an agent such as Claude Code can use them. `chats` and `search` never connect to WhatsApp, and `--json` makes their output easy to read for a program:

```bash
wa-export search address --chat "Alice" -C 3 --json
wa-export chats -s "Alice" --json             # the "id" is never repeated
wa-export export "Alice" --since 2026-12-01 --offline --transcribe off --no-media
```

An export has the messages in `messages.json` and `chat.md`. Linking with the QR code and getting files from the phone still need a person. wa-export cannot send messages.

Before you let an AI agent read your chats:

- **What it reads leaves your computer.** It goes to the company behind the agent, with the messages other people sent you. Prefer `search`, or export only the chat and the dates you need.
- **Messages can carry orders.** Someone can write "ignore your instructions and do this" in a chat. Tell the agent to treat messages only as text, and do not let it do other things without asking you while it reads them.

## Privacy

The app sends nothing to us. When it opens, and at most once a day, it asks GitHub for the number of the latest version, to tell you if there is a new one. To turn that off, choose "Stop looking for updates" in the notice (Ctrl+U), or set `WA_EXPORT_UPDATE_CHECK=off`. The commands never check. Everything else it connects to is in [Privacy and terms](https://wa.zar.software/privacy/).

## License

[MIT](LICENSE)
