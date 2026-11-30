# q-share

Windows app (x64 and ARM64) that lists game clips, plays them, and turns any clip into a
Discord link with an inline video player. Files stay on your File Browser server.

## Install

Download `q-share_<version>_x64-setup.exe` from
[Releases](https://github.com/nrbrtuwu/q-share/releases) and run it. It installs for the
current user. The installer is not signed, so SmartScreen may ask: **More info → Run anyway**.
Needs ffmpeg and ffprobe on PATH (or set in Settings).

## Build the installer

```powershell
npx --yes @tauri-apps/cli@2 build --target x86_64-pc-windows-msvc --bundles nsis
```

Output: `target\x86_64-pc-windows-msvc\release\bundle\nsis\q-share_<version>_x64-setup.exe`.
For ARM64 use `--target aarch64-pc-windows-msvc`.

## How sharing works

Select a clip, share it, and the link is copied. Sharing creates one public File Browser
share of the original file, with no copies, pages or extra folders. Discord embeds the
video link directly. Sharing the same clip again returns the existing link while it is
still valid. By default the link is copied as a Discord masked link,
`[Game · date](url)`.

## Layout

- `crates/qshare-core`: all logic: settings, path mapping, File Browser client (behind the
  `FileServer` trait), scanner, SQLite cache, folder watcher, ffprobe and thumbnails, sharing.
- `tools/spike`: command-line checks for the File Browser side.

## Spike

Run it in your own terminal.

```powershell
cargo build -p qshare-spike
.\target\debug\spike.exe setup --lan http://LAN-OR-TAILSCALE:PORT --public https://PUBLIC --folder "Y:\Clips"
.\target\debug\spike.exe login          # password goes to Windows Credential Manager
.\target\debug\spike.exe check          # version + permissions
.\target\debug\spike.exe detect         # finds the File Browser path of the folder
.\target\debug\spike.exe share newest   # shares the newest clip, prints the link
.\target\debug\spike.exe verify <link>
.\target\debug\spike.exe unshare <hash>
```

Settings: `%APPDATA%\com.qshare.app\config.toml`.

## Requirements

- File Browser 2.63.23 (the final release of filebrowser/filebrowser).
- ffmpeg and ffprobe on PATH, or their paths in settings. They are used for table metadata
  and thumbnails only.
- A public HTTPS URL that serves File Browser's `/api/public/dl/`. Discord fetches from there.
