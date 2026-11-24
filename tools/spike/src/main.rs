//! q-share spike: command-line checks for the File Browser side.
//! Run it in your own terminal (Claude's shell sees a private copy of AppData).

use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{anyhow, bail, Result};
use qshare_core::config::{self, ClipFolder, FolderMode, Settings};
use qshare_core::mapping::server_root_candidates;
use qshare_core::server::filebrowser::FileBrowserClient;
use qshare_core::server::FileServer;
use qshare_core::share;
use qshare_core::urls::BaseUrl;
use qshare_core::{secrets, version};

const USAGE: &str = "\
spike setup --lan URL --public URL --folder PATH [--server-path /x]
spike login [--user NAME]
spike version
spike check
spike detect
spike share [clip|newest]
spike unshare <hash>
spike verify <link>";

const DISCORD_UA: &str = "Mozilla/5.0 (compatible; Discordbot/2.0; +https://discordapp.com)";

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("Error: {e:#}");
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("help");
    let rest = &args[args.len().min(1)..];
    match cmd {
        "setup" => setup(rest),
        "login" => login(rest).await,
        "version" => cmd_version().await,
        "check" => check().await,
        "detect" => detect().await,
        "share" => share_cmd(rest).await,
        "unshare" => unshare(rest.first().ok_or_else(|| anyhow!("unshare needs a share hash"))?).await,
        "verify" => verify(rest.first().ok_or_else(|| anyhow!("verify needs a link"))?).await,
        _ => {
            println!("{USAGE}");
            Ok(())
        }
    }
}

fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn load() -> Result<(Settings, PathBuf)> {
    let path = config::default_path()?;
    Ok((Settings::load(&path)?, path))
}

fn folder(s: &Settings) -> Result<&ClipFolder> {
    s.folders.first().ok_or_else(|| anyhow!("No clip folder set. Run: spike setup --folder PATH"))
}

fn client(s: &Settings) -> Result<FileBrowserClient> {
    let fb = &s.filebrowser;
    if fb.lan_url.is_empty() || fb.public_url.is_empty() {
        bail!("Set the URLs first: spike setup --lan URL --public URL");
    }
    if fb.username.is_empty() {
        bail!("No File Browser user yet. Run: spike login");
    }
    let lan = BaseUrl::parse(&fb.lan_url)?;
    let public = BaseUrl::parse(&fb.public_url)?;
    let password = secrets::get_password(lan.as_str(), &fb.username)?;
    Ok(FileBrowserClient::new(lan, public, &fb.username, password)?)
}

fn setup(args: &[String]) -> Result<()> {
    let (mut s, path) = load()?;
    if let Some(v) = flag(args, "--lan") {
        s.filebrowser.lan_url = BaseUrl::parse(&v)?.as_str().to_string();
    }
    if let Some(v) = flag(args, "--public") {
        let u = BaseUrl::parse(&v)?;
        if !u.is_https() {
            bail!("The public URL must be https:// because Discord only embeds HTTPS video.");
        }
        s.filebrowser.public_url = u.as_str().to_string();
    }
    if let Some(v) = flag(args, "--folder") {
        let p = PathBuf::from(v);
        if !p.is_dir() {
            bail!("{} is not a folder this PC can see.", p.display());
        }
        let server_path = flag(args, "--server-path").unwrap_or_default();
        let f = ClipFolder { windows_path: p, mode: FolderMode::Direct, server_path, ..Default::default() };
        if s.folders.is_empty() {
            s.folders.push(f);
        } else {
            s.folders[0] = f;
        }
    } else if let Some(v) = flag(args, "--server-path") {
        let first = s.folders.first_mut().ok_or_else(|| anyhow!("Set --folder first."))?;
        first.server_path = v;
    }
    s.save(&path)?;
    println!("Saved {}", path.display());
    Ok(())
}

async fn login(args: &[String]) -> Result<()> {
    let (mut s, path) = load()?;
    let lan = BaseUrl::parse(&s.filebrowser.lan_url).map_err(|_| anyhow!("Set --lan first with spike setup"))?;
    let user = match flag(args, "--user") {
        Some(u) => u,
        None => {
            eprint!("File Browser username: ");
            let mut u = String::new();
            std::io::stdin().read_line(&mut u)?;
            u.trim().to_string()
        }
    };
    if user.is_empty() {
        bail!("Username is empty.");
    }
    let password = rpassword::prompt_password(format!("Password for {user} (not shown): "))?;
    let public = BaseUrl::parse(&s.filebrowser.public_url).unwrap_or_else(|_| lan.clone());
    let c = FileBrowserClient::new(lan.clone(), public, &user, &password)?;
    let perms = c.permissions().await?;
    secrets::set_password(lan.as_str(), &user, &password)?;
    s.filebrowser.username = user.clone();
    s.save(&path)?;
    println!("Logged in as {user}. Password saved in Windows Credential Manager (q-share).");
    print_perms(&perms);
    Ok(())
}

fn print_perms(p: &qshare_core::server::Permissions) {
    println!("Permissions: share={} download={} create={} admin={}", p.share, p.download, p.create, p.admin);
    let missing = p.missing(false);
    if missing.is_empty() {
        println!("OK: this user can share.");
    } else {
        println!("Error: this user lacks {} permission. Sharing will fail.", missing.join(" and "));
    }
}

async fn cmd_version() -> Result<()> {
    let (s, _) = load()?;
    let lan = BaseUrl::parse(&s.filebrowser.lan_url)?;
    let c = FileBrowserClient::new(lan.clone(), lan.clone(), "", "")?;
    let v = c.version().await?;
    println!("File Browser at {}: {v}", lan.as_str());
    version::require_minimum(&v)?;
    println!("OK: {v} is at least {}.", version::MINIMUM_FILEBROWSER);
    Ok(())
}

async fn check() -> Result<()> {
    cmd_version().await?;
    let (s, _) = load()?;
    print_perms(&client(&s)?.permissions().await?);
    Ok(())
}

/// Pick a real clip, then ask File Browser for it under each candidate root.
async fn detect() -> Result<()> {
    let (mut s, path) = load()?;
    let f = folder(&s)?.clone();
    let c = client(&s)?;
    let clip = newest_clip(&f.windows_path)?;
    let local_size = std::fs::metadata(&clip)?.len();
    let rel = clip.strip_prefix(&f.windows_path)?.to_string_lossy().replace('\\', "/");
    println!("Test clip: {} ({local_size} bytes)", clip.display());
    for root in server_root_candidates(&f.windows_path) {
        let candidate = format!("{}/{}", root.trim_end_matches('/'), rel);
        match c.stat(&candidate).await {
            Ok(r) if !r.is_dir && r.size == local_size => {
                println!("Found: {candidate} (sizes match)");
                s.folders[0].server_path = root.clone();
                s.save(&path)?;
                println!("Saved server_path = {root}");
                return Ok(());
            }
            Ok(r) => println!("  {candidate}: exists but size {} != {local_size}", r.size),
            Err(e) => println!("  {candidate}: {e}"),
        }
    }
    bail!("File Browser does not show this folder under any expected path. Set it: spike setup --server-path /path")
}

fn newest_clip(dir: &Path) -> Result<PathBuf> {
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let p = e.path();
        if !qshare_core::scan::is_video(&p) || !e.file_type()?.is_file() {
            continue;
        }
        let m = e.metadata()?.modified()?;
        if best.as_ref().map(|(t, _)| m > *t).unwrap_or(true) {
            best = Some((m, p));
        }
    }
    best.map(|(_, p)| p).ok_or_else(|| anyhow!("No clips directly inside {}", dir.display()))
}

/// Share the original clip: one single-file share, reused while valid.
async fn share_cmd(args: &[String]) -> Result<()> {
    let (s, _) = load()?;
    let f = folder(&s)?.clone();
    if f.server_path.is_empty() {
        bail!("File Browser path of the folder is unknown. Run: spike detect");
    }
    let c = client(&s)?;
    let clip = match args.first().map(String::as_str) {
        None | Some("newest") => newest_clip(&f.windows_path)?,
        Some(p) => PathBuf::from(p),
    };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs() as i64;
    let shared = share::share_clip(&c, &f, &clip, s.share.expiry(), now).await?;
    println!("Clip:  {}", clip.display());
    println!(
        "Share: {} ({}; {})",
        shared.share.hash,
        if shared.reused { "existing" } else { "new" },
        if shared.share.expire == 0 { "never expires".to_string() } else { format!("expires unix {}", shared.share.expire) }
    );
    println!("Link:  {}", shared.url);
    println!("PASTE IN DISCORD: {}", share::clipboard_text(&shared.title, &shared.url, s.share.link_format));
    Ok(())
}

async fn unshare(hash: &str) -> Result<()> {
    let (s, _) = load()?;
    client(&s)?.delete_share(hash).await?;
    println!("Deleted share {hash}.");
    Ok(())
}

/// What Discord needs from a raw video link: 2xx, video/* type, inline, Range support.
async fn verify(link: &str) -> Result<()> {
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::limited(5))
        .timeout(std::time::Duration::from_secs(10))
        .build()?;
    let mut failed = 0;
    for (label, ua) in [("browser", "Mozilla/5.0 q-share-verify"), ("Discordbot", DISCORD_UA)] {
        let t = Instant::now();
        let r = http.get(link).header("User-Agent", ua).header("Range", "bytes=0-1023").send().await?;
        let h = |n: &str| r.headers().get(n).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
        let checks = [
            (r.status().as_u16() == 206, format!("{label}: Range request -> {} in {} ms", r.status(), t.elapsed().as_millis())),
            (h("content-type").starts_with("video/"), format!("{label}: Content-Type {}", h("content-type"))),
            (!h("content-disposition").starts_with("attachment"), format!("{label}: Content-Disposition {}", h("content-disposition"))),
        ];
        for (ok, line) in checks {
            println!("{}  {line}", if ok { "ok  " } else { "FAIL" });
            if !ok {
                failed += 1;
            }
        }
    }
    if failed > 0 {
        bail!("{failed} check(s) failed");
    }
    println!("All checks passed.");
    Ok(())
}
