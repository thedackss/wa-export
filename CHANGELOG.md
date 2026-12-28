# Changes

To update, close the app and run the [install command](README.md#install) again. Your session and your chats stay as they are.

## 0.3.1

- The Windows program opens on computers that do not have the Visual C++ library, such as a new Windows. Before, it could fail with a message about `VCRUNTIME140.dll`.
- The programs are now built on GitHub from the public code, and anyone can check it: `gh attestation verify wa-export-windows.exe --repo thedackss/wa-export`.

## 0.3.0

- The app tells you when there is a new version. It asks GitHub for the number of the latest one, at most once a day, and sends nothing about you. Ctrl+U shows how to update, and lets you turn it off.
- New [privacy and terms](https://wa.zar.software/privacy/) page.

## 0.2.0

- `wa-export search` finds messages in all your saved chats, without connecting. It looks in the text, the file names and the transcripts, and ignores accents.
- `--json` in `chats` and `search`, for scripts and AI agents.
- When several chats match a name and there is no keyboard to choose, `export` lists them with an id that is never repeated.

## 0.1.1

- The Windows program has an icon, in the Start menu too, and its properties show the version.

## 0.1.0

- First public version.
