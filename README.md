# q-share

Windows app (x64 and ARM64) that lists game clips, plays them, and turns any clip into a
Discord link with an inline video player. Files stay on your File Browser server.

Status: **step 1, spike**. No UI yet.

## Layout

- `crates/qshare-core`: all logic: settings, path mapping, File Browser client (behind the
  `FileServer` trait), ffprobe/ffmpeg, embed page, direct-mode sharing.
- `tools/spike`: command-line spike that shares one clip and checks the result.

## Spike

```powershell
cargo build -p qshare-spike
.\target\debug\spike.exe setup --lan http://LAN-OR-TAILSCALE:PORT --public https://PUBLIC --folder "Y:\Clips"
.\target\debug\spike.exe login          # password goes to Windows Credential Manager
.\target\debug\spike.exe check          # version + permissions
.\target\debug\spike.exe detect         # finds the File Browser path of the folder
.\target\debug\spike.exe share newest   # prints the page link for Discord
.\target\debug\spike.exe verify <page link>
.\target\debug\spike.exe revoke <id>
```

Settings: `%APPDATA%\com.qshare.app\config.toml`. Share records from the spike:
`%LOCALAPPDATA%\com.qshare.app\spike\`.

## Public proxy

Optional, for whoever runs the public proxy. q-share works without it.
`deploy/` holds the public-side proxy config. It serves only `/api/public/dl/` and short
page links `/c/{hash}`, and returns 404 for everything else.

- `nginx-proxy-manager-advanced.conf`: paste into the proxy host's Advanced tab in NPM.
- `nginx-server.conf`: the same rules as a plain nginx server block.

Turn on short links with `spike setup --short https://YOUR-HOST/c`.

## Requirements

- File Browser 2.63.23 (the final release of filebrowser/filebrowser).
- ffmpeg and ffprobe on PATH, or their paths in settings.
- A public HTTPS URL that serves `/api/public/dl/` (Discord fetches from there). Keep the
  login page and the rest of `/api` private (LAN, VPN or Tailscale).
