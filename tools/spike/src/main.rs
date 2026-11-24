//! q-share spike: prove the File Browser + Discord path before any UI exists.
//!
//!   spike setup --lan URL --public URL --folder PATH [--server-path /x]
//!   spike login [--user NAME]        prompts for the password, stores it in Credential Manager
//!   spike version                    File Browser version check (no login)
//!   spike check                      version + login + permissions
//!   spike detect                     find the File Browser path of the clip folder
//!   spike encoders                   test which H.264 encoders work on this PC
//!   spike share <clip|newest> [--encoder NAME] [--no-copy]
//!   spike verify <page-url>          the curl-style checks Discord depends on
//!   spike revoke <id>                delete the shares and the asset folder

use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{anyhow, bail, Context, Result};
use qshare_core::config::{self, ClipFolder, FolderMode, Settings};
use qshare_core::mapping::{server_root_candidates, FolderMapping};
use qshare_core::media::tools::Tools;
use qshare_core::media::transcode::{self, Encoder};
use qshare_core::server::filebrowser::FileBrowserClient;
use qshare_core::server::FileServer;
use qshare_core::share::{self, DirectOptions, ShareRecord, Stage};
use qshare_core::urls::BaseUrl;
use qshare_core::{secrets, version};

const USAGE: &str = "\
spike setup --lan URL --public URL --folder PATH [--server-path /x] [--short URL|off]
spike login [--user NAME]
spike version
spike check
spike detect
spike encoders
spike share <clip|newest> [--encoder NAME|auto] [--no-copy]
spike verify <page-url>
spike revoke <id>";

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
        "encoders" => encoders().await,
        "share" => share_cmd(rest).await,
        "verify" => verify(rest.first().ok_or_else(|| anyhow!("verify needs a page URL"))?).await,
        "revoke" => revoke(rest.first().ok_or_else(|| anyhow!("revoke needs an id"))?).await,
        _ => {
            println!("{USAGE}");
            Ok(())
        }
    }
}

fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn has(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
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
    if let Some(v) = flag(args, "--short") {
        if v.trim().is_empty() || v == "off" {
            s.filebrowser.short_link_base.clear();
        } else {
            let u = BaseUrl::parse(&v)?;
            if !u.is_https() {
                bail!("The short link base must be https://.");
            }
            s.filebrowser.short_link_base = u.as_str().to_string();
        }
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
    println!("{}", toml_preview(&s));
    Ok(())
}

fn toml_preview(s: &Settings) -> String {
    format!(
        "  lan_url     = {}\n  public_url  = {}\n  short_links = {}\n  username    = {}\n  folder      = {}\n  server_path = {}",
        s.filebrowser.lan_url,
        s.filebrowser.public_url,
        if s.filebrowser.short_link_base.is_empty() { "off" } else { &s.filebrowser.short_link_base },
        s.filebrowser.username,
        s.folders.first().map(|f| f.windows_path.display().to_string()).unwrap_or_default(),
        s.folders.first().map(|f| f.server_path.clone()).unwrap_or_default(),
    )
}

async fn login(args: &[String]) -> Result<()> {
    let (mut s, path) = load()?;
    let lan = BaseUrl::parse(&s.filebrowser.lan_url).context("Set --lan first with spike setup")?;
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
    println!(
        "Permissions: share={} download={} create={} delete={} admin={}",
        p.share, p.download, p.create, p.delete, p.admin
    );
    let missing = p.missing(false);
    if missing.is_empty() {
        println!("OK: direct mode has every permission it needs.");
    } else {
        println!("Error: this user lacks {} permission. Sharing will fail.", missing.join(" and "));
    }
    if !p.create {
        println!("Note: upload mode will also need create permission.");
    }
    if p.admin {
        println!("Note: this is an admin account. Use a dedicated user scoped to the clip folder before v1.");
    }
}

async fn cmd_version() -> Result<()> {
    let (s, _) = load()?;
    let lan = BaseUrl::parse(&s.filebrowser.lan_url)?;
    let c = FileBrowserClient::new(lan.clone(), lan.clone(), "", "")?;
    let v = c.version().await?;
    println!("File Browser at {}: {v}", lan.as_str());
    match version::require_minimum(&v) {
        Ok(()) => println!("OK: {v} is at least {}.", version::MINIMUM_FILEBROWSER),
        Err(e) => println!("Error: {e}"),
    }
    Ok(())
}

async fn check() -> Result<()> {
    cmd_version().await?;
    let (s, _) = load()?;
    let c = client(&s)?;
    print_perms(&c.permissions().await?);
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
    bail!("File Browser does not show this folder under any expected path. Set it by hand: spike setup --server-path /path")
}

fn newest_clip(dir: &Path) -> Result<PathBuf> {
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let p = e.path();
        let ok = p
            .extension()
            .map(|x| matches!(x.to_string_lossy().to_ascii_lowercase().as_str(), "mp4" | "mov" | "mkv" | "webm"))
            .unwrap_or(false);
        if !ok || !e.file_type()?.is_file() {
            continue;
        }
        let m = e.metadata()?.modified()?;
        if best.as_ref().map(|(t, _)| m > *t).unwrap_or(true) {
            best = Some((m, p));
        }
    }
    best.map(|(_, p)| p).ok_or_else(|| anyhow!("No clips directly inside {}", dir.display()))
}

async fn encoders() -> Result<()> {
    let (s, _) = load()?;
    let tools = Tools::locate(s.tools.ffmpeg.as_deref(), s.tools.ffprobe.as_deref())?;
    for e in Encoder::AUTO_ORDER {
        let t = Instant::now();
        let ok = transcode::test_encoder(&tools.ffmpeg, e).await;
        println!("{:<11} {}  ({} ms)", e.ffmpeg_name(), if ok { "works" } else { "fails" }, t.elapsed().as_millis());
    }
    Ok(())
}

async fn share_cmd(args: &[String]) -> Result<()> {
    let (s, _) = load()?;
    let f = folder(&s)?.clone();
    if f.server_path.is_empty() {
        bail!("File Browser path of the folder is unknown. Run: spike detect");
    }
    let tools = Tools::locate(s.tools.ffmpeg.as_deref(), s.tools.ffprobe.as_deref())?;
    let c = client(&s)?;
    version::require_minimum(&c.version().await?)?;
    let missing = c.permissions().await?.missing(false);
    if !missing.is_empty() {
        bail!("File Browser user lacks {} permission.", missing.join(" and "));
    }

    let clip = match args.first().map(String::as_str) {
        None | Some("newest") => newest_clip(&f.windows_path)?,
        Some(p) if !p.starts_with("--") => PathBuf::from(p),
        _ => newest_clip(&f.windows_path)?,
    };
    // Show the mapping before doing work.
    let mapping = FolderMapping::new(&f.windows_path, &f.server_path)?;
    println!("Clip:        {}", clip.display());
    println!("Server path: {}", mapping.to_server(&clip)?);

    let encoder = match flag(args, "--encoder").as_deref() {
        Some("auto") | None => {
            print!("Encoder:     detecting... ");
            let e = transcode::detect_encoder(&tools.ffmpeg, &Encoder::AUTO_ORDER).await;
            println!("{}", e.ffmpeg_name());
            e
        }
        Some(name) => Encoder::from_name(name).ok_or_else(|| anyhow!("Unknown encoder {name}"))?,
    };
    let short_link_base = match s.filebrowser.short_link_base.trim() {
        "" => None,
        v => Some(BaseUrl::parse(v)?),
    };
    let opts = DirectOptions { expiry: s.share.expiry(), short_link_base, allow_copy: !has(args, "--no-copy"), encoder };

    let started = Instant::now();
    let mut last_pct = -1i64;
    let rec = share::share_direct(&c, &tools, &f, &clip, &opts, |stage| match stage {
        Stage::Probing => println!("Probing..."),
        Stage::Probed(info, plan) => {
            println!(
                "Probe:       {} {}x{} {:.1} fps, {:.1} s, audio {:?}, moov {:?}",
                info.video_codec.as_deref().unwrap_or("?"),
                info.width,
                info.height,
                info.fps.unwrap_or(0.0),
                info.duration,
                info.audio_codecs,
                info.moov
            );
            println!("Discord copy: {:?} ({})", plan, plan.reason(&info));
        }
        Stage::Copying(plan, f) => {
            let pct = (f * 100.0).floor() as i64;
            if pct / 10 != last_pct / 10 {
                println!("  {:?} {pct}%  ({:.0} s)", plan, started.elapsed().as_secs_f64());
                last_pct = pct;
            }
        }
        Stage::Preview => println!("Writing preview frame..."),
        Stage::Sharing => println!("Creating shares..."),
    })
    .await?;

    save_record(&rec)?;
    println!();
    println!("Done in {:.1} s. Asset folder: {}", started.elapsed().as_secs_f64(), rec.asset_dir.display());
    println!("Video: {}", rec.video_url);
    println!("Image: {}", rec.image_url);
    println!("Expires: {}", if rec.expire == 0 { "never".to_string() } else { format!("unix {}", rec.expire) });
    println!();
    if rec.page_url != rec.page_url_long {
        println!("Long page link (no proxy rewrite needed): {}", rec.page_url_long);
    }
    println!("PAGE LINK: {}", rec.page_url);
    println!("PASTE IN DISCORD: {}", share::clipboard_text(&rec, s.share.link_format));
    println!("Revoke later with: spike revoke {}", rec.id);
    Ok(())
}

fn records_dir() -> Result<PathBuf> {
    let d = config::data_dir()?.join("spike");
    std::fs::create_dir_all(&d)?;
    Ok(d)
}

fn save_record(rec: &ShareRecord) -> Result<()> {
    let p = records_dir()?.join(format!("{}.json", rec.id));
    std::fs::write(p, serde_json::to_string_pretty(rec)?)?;
    Ok(())
}

async fn revoke(id: &str) -> Result<()> {
    let (s, _) = load()?;
    let f = folder(&s)?.clone();
    let p = records_dir()?.join(format!("{id}.json"));
    let rec: ShareRecord = serde_json::from_slice(&std::fs::read(&p).with_context(|| format!("No record for {id}"))?)?;
    let c = client(&s)?;
    share::revoke_direct(&c, &f, &rec).await?;
    std::fs::remove_file(&p)?;
    println!("Revoked {id}: 3 shares deleted, {} removed.", rec.asset_dir.display());
    Ok(())
}

// ---------- verify ----------

struct Check {
    ok: bool,
    line: String,
}

fn pass(ok: bool, line: impl Into<String>) -> Check {
    Check { ok, line: line.into() }
}

async fn verify(page_url: &str) -> Result<()> {
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::limited(5))
        .timeout(std::time::Duration::from_secs(10))
        .build()?;
    let mut checks = Vec::new();

    for (label, ua) in [("browser", "Mozilla/5.0 q-share-verify"), ("Discordbot", DISCORD_UA)] {
        let t = Instant::now();
        let r = http.get(page_url).header("User-Agent", ua).send().await?;
        let status = r.status();
        let ctype = header(&r, "content-type");
        let disp = header(&r, "content-disposition");
        let body = r.text().await?;
        checks.push(pass(status.is_success(), format!("page ({label}): status {status} in {} ms", t.elapsed().as_millis())));
        checks.push(pass(ctype.starts_with("text/html"), format!("page ({label}): Content-Type {ctype}")));
        checks.push(pass(!disp.to_ascii_lowercase().starts_with("attachment"), format!("page ({label}): Content-Disposition {disp}")));
        checks.push(pass(body.len() < 50 * 1024 * 1024, format!("page ({label}): {} bytes", body.len())));

        if label == "Discordbot" {
            let tags = og_tags(&body);
            for t in ["og:type", "og:video", "og:video:type", "og:video:width", "og:video:height", "og:image", "og:image:width", "og:image:height", "og:title"] {
                let v = tags.iter().find(|(k, _)| k == t).map(|(_, v)| v.clone());
                checks.push(pass(v.is_some(), format!("tag {t} = {}", v.unwrap_or_else(|| "MISSING".into()))));
            }
            let get = |k: &str| tags.iter().find(|(kk, _)| kk == k).map(|(_, v)| v.clone());
            if let Some(video) = get("og:video") {
                checks.push(pass(video.starts_with("https://"), "og:video is https"));
                for (vl, vua) in [("browser", "Mozilla/5.0 q-share-verify"), ("Discordbot", DISCORD_UA)] {
                    let t = Instant::now();
                    let r = http.get(&video).header("User-Agent", vua).header("Range", "bytes=0-1023").send().await?;
                    checks.push(pass(r.status().as_u16() == 206, format!("video ({vl}): Range request -> {} in {} ms", r.status(), t.elapsed().as_millis())));
                    checks.push(pass(header(&r, "content-type") == "video/mp4" || get("og:video:type").as_deref() == Some(header(&r, "content-type").as_str()), format!("video ({vl}): Content-Type {}", header(&r, "content-type"))));
                    checks.push(pass(true, format!("video ({vl}): Content-Range {}", header(&r, "content-range"))));
                }
            }
            if let Some(img) = get("og:image") {
                let r = http.get(&img).header("User-Agent", DISCORD_UA).send().await?;
                checks.push(pass(r.status().is_success(), format!("image: status {}", r.status())));
                checks.push(pass(header(&r, "content-type").starts_with("image/jpeg"), format!("image: Content-Type {}", header(&r, "content-type"))));
            }
        }
    }

    let mut failed = 0;
    for c in &checks {
        println!("{}  {}", if c.ok { "ok  " } else { "FAIL" }, c.line);
        if !c.ok {
            failed += 1;
        }
    }
    if failed > 0 {
        bail!("{failed} check(s) failed");
    }
    println!("\nAll checks passed. Next: Discord Embed Debugger and a real Discord message.");
    Ok(())
}

fn header(r: &reqwest::Response, name: &str) -> String {
    r.headers().get(name).and_then(|v| v.to_str().ok()).unwrap_or("").to_string()
}

/// Minimal <meta property="..." content="..."> reader for our own pages.
fn og_tags(html: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for chunk in html.split("<meta").skip(1) {
        let tag = chunk.split('>').next().unwrap_or("");
        let attr = |name: &str| -> Option<String> {
            let key = format!("{name}=\"");
            let start = tag.find(&key)? + key.len();
            let end = tag[start..].find('"')? + start;
            Some(tag[start..end].replace("&amp;", "&").replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">").replace("&#39;", "'"))
        };
        if let (Some(p), Some(c)) = (attr("property"), attr("content")) {
            out.push((p, c));
        }
    }
    out
}
