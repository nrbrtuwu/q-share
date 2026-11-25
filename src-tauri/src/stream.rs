//! Block cache with parallel read-ahead for the player.
//!
//! Measured on the user's Tailscale SMB share: a 256 KiB read answers in about
//! 16 ms and a 1 MiB read in about 45 ms; one reader streams ~21 MB/s while
//! 2-3 parallel readers reach the link limit (~42 MB/s).
//!
//! So requests are answered from small 256 KiB blocks (a seek gets its first
//! bytes fast), and read-ahead fetches runs of 4 blocks (1 MiB) per read, up to
//! three at a time (high throughput for long reads). The player often reads two
//! places at once (video and audio stored apart), so up to four read positions
//! are tracked; queued read-ahead that no position needs any more is dropped.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use tokio::sync::{OnceCell, Semaphore};

pub const BLOCK: u64 = 256 << 10;
/// Blocks per read-ahead read (1 MiB).
const RUN: u64 = 4;
/// How far ahead of each read position to fetch, in blocks (8 MiB).
const AHEAD: u64 = 32;
const PREFETCH_PARALLEL: usize = 3;
/// Cache size in blocks (128 MiB).
const MAX_BLOCKS: usize = 512;
const MAX_HANDLES: usize = 5;
const MAX_CURSORS: usize = 4;

type BlockResult = Result<Arc<Vec<u8>>, String>;

pub struct ClipStream {
    pub id: i64,
    pub path: PathBuf,
    pub len: u64,
    blocks: Mutex<HashMap<u64, Arc<OnceCell<BlockResult>>>>,
    order: Mutex<VecDeque<u64>>,
    /// Blocks with a read-ahead task queued or running.
    scheduled: Mutex<HashSet<u64>>,
    handles: Mutex<Vec<std::fs::File>>,
    prefetch: Arc<Semaphore>,
    /// Where each active read position expects to continue (byte offsets).
    cursors: Mutex<VecDeque<u64>>,
    /// Only the clip being played reads ahead; on a slow link, read-ahead
    /// for a clip that was left would take bandwidth from the current one.
    active: std::sync::atomic::AtomicBool,
}

impl ClipStream {
    pub fn set_active(&self, on: bool) {
        self.active.store(on, std::sync::atomic::Ordering::SeqCst);
    }

    fn is_active(&self) -> bool {
        self.active.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn open(id: i64, path: PathBuf) -> std::io::Result<Arc<Self>> {
        let file = std::fs::File::open(&path)?;
        let len = file.metadata()?.len();
        Ok(Arc::new(ClipStream {
            id,
            path,
            len,
            blocks: Mutex::new(HashMap::new()),
            order: Mutex::new(VecDeque::new()),
            scheduled: Mutex::new(HashSet::new()),
            handles: Mutex::new(vec![file]),
            prefetch: Arc::new(Semaphore::new(PREFETCH_PARALLEL)),
            cursors: Mutex::new(VecDeque::new()),
            active: std::sync::atomic::AtomicBool::new(false),
        }))
    }

    fn block_count(&self) -> u64 {
        self.len.div_ceil(BLOCK)
    }

    fn cell(&self, b: u64) -> Arc<OnceCell<BlockResult>> {
        let mut blocks = self.blocks.lock().unwrap();
        if let Some(c) = blocks.get(&b) {
            return c.clone();
        }
        let c = Arc::new(OnceCell::new());
        blocks.insert(b, c.clone());
        let mut order = self.order.lock().unwrap();
        order.push_back(b);
        while order.len() > MAX_BLOCKS {
            if let Some(old) = order.pop_front() {
                blocks.remove(&old);
            }
        }
        c
    }

    fn is_ready(&self, b: u64) -> bool {
        self.blocks.lock().unwrap().get(&b).map(|c| c.initialized()).unwrap_or(false)
    }

    /// Get one block, reading it now (256 KiB) if it is not cached or loading.
    pub async fn block(self: &Arc<Self>, b: u64) -> BlockResult {
        let cell = self.cell(b);
        let me = self.clone();
        let r = cell
            .get_or_init(|| async move { me.read(b * BLOCK, BLOCK).await.map(Arc::new) })
            .await
            .clone();
        if r.is_err() {
            self.blocks.lock().unwrap().remove(&b); // let a later request retry
        }
        r
    }

    /// Read `n` bytes at `offset` (clamped to the file) with a pooled handle.
    async fn read(self: &Arc<Self>, offset: u64, n: u64) -> Result<Vec<u8>, String> {
        let n = n.min(self.len.saturating_sub(offset)) as usize;
        let handle = self.handles.lock().unwrap().pop();
        let path = self.path.clone();
        let (handle, data) = tokio::task::spawn_blocking(move || -> Result<(std::fs::File, Vec<u8>), String> {
            let f = match handle {
                Some(f) => f,
                None => std::fs::File::open(&path).map_err(|e| e.to_string())?,
            };
            let mut buf = vec![0u8; n];
            read_exact_at(&f, &mut buf, offset).map_err(|e| e.to_string())?;
            Ok((f, buf))
        })
        .await
        .map_err(|e| e.to_string())??;
        let mut hs = self.handles.lock().unwrap();
        if hs.len() < MAX_HANDLES {
            hs.push(handle);
        }
        Ok(data)
    }

    /// Read blocks `first..first+count` with one read and fill their cache cells.
    async fn read_run(self: &Arc<Self>, first: u64, count: u64) {
        let Ok(data) = self.read(first * BLOCK, count * BLOCK).await else { return };
        for i in 0..count {
            let from = (i * BLOCK) as usize;
            if from >= data.len() {
                break;
            }
            let to = (from + BLOCK as usize).min(data.len());
            let _ = self.cell(first + i).set(Ok(Arc::new(data[from..to].to_vec())));
        }
    }

    /// Fetch what the player needs first: the start of the file and, for
    /// MP4/MOV, the `moov` index (OBS writes it at the end). Called when a
    /// clip is selected, so opening it needs no network round trips.
    pub async fn warm(self: &Arc<Self>) {
        let first = self.block(0);
        let me = self.clone();
        let moov = tokio::task::spawn_blocking(move || me.find_moov()).await.ok().flatten();
        let _ = first.await;
        if let Some((offset, size)) = moov {
            let size = size.min(8 << 20); // a huge index is not worth prefetching whole
            let (b0, b1) = (offset / BLOCK, (offset + size).saturating_sub(1) / BLOCK);
            let mut b = b0;
            while b <= b1 {
                let n = (b1 - b + 1).min(RUN);
                if !(b..b + n).all(|x| self.is_ready(x)) {
                    self.read_run(b, n).await;
                }
                b += n;
            }
        }
    }

    /// Offset and size of the top-level `moov` box, reading only box headers.
    fn find_moov(&self) -> Option<(u64, u64)> {
        let f = match self.handles.lock().unwrap().pop() {
            Some(f) => f,
            None => std::fs::File::open(&self.path).ok()?,
        };
        let mut pos = 0u64;
        let mut found = None;
        for _ in 0..64 {
            if pos + 8 > self.len {
                break;
            }
            let mut hdr = [0u8; 16];
            let n = if pos + 16 <= self.len { 16 } else { 8 };
            if read_exact_at(&f, &mut hdr[..n], pos).is_err() {
                break;
            }
            let mut size = u32::from_be_bytes(hdr[0..4].try_into().ok()?) as u64;
            if size == 1 && n == 16 {
                size = u64::from_be_bytes(hdr[8..16].try_into().ok()?);
            } else if size == 0 {
                size = self.len - pos;
            }
            if size < 8 {
                break;
            }
            if &hdr[4..8] == b"moov" {
                found = Some((pos, size));
                break;
            }
            pos = pos.saturating_add(size);
        }
        let mut hs = self.handles.lock().unwrap();
        if hs.len() < MAX_HANDLES {
            hs.push(f);
        }
        found
    }

    /// Bytes for a request starting at `start` (at most to `end`, inclusive):
    /// waits for the first block, then adds following blocks that are already
    /// cached, up to `max` bytes. Few large responses keep WebView2's
    /// per-request overhead out of long sequential reads.
    pub async fn read_span(self: &Arc<Self>, start: u64, end: u64, max: u64) -> Result<(u64, Vec<u8>), String> {
        let first = start / BLOCK;
        let data = self.block(first).await?;
        let from = (start - first * BLOCK) as usize;
        let limit = (end - start + 1).min(max) as usize;
        let mut out = Vec::with_capacity(limit.min(data.len() - from + 8 * BLOCK as usize));
        out.extend_from_slice(&data[from..data.len().min(from + limit)]);
        let mut b = first + 1;
        while out.len() < limit && b < self.block_count() && self.is_ready(b) {
            let next = self.block(b).await?;
            let take = (limit - out.len()).min(next.len());
            out.extend_from_slice(&next[..take]);
            b += 1;
        }
        let last = start + out.len() as u64 - 1;
        Ok((last, out))
    }

    /// Record a request: it continues a known read position or starts a new one.
    pub fn note_request(&self, start: u64, end_exclusive: u64) {
        let mut c = self.cursors.lock().unwrap();
        if let Some(i) = c.iter().position(|&x| x == start) {
            c.remove(i);
        } else if c.len() >= MAX_CURSORS {
            c.pop_front();
        }
        c.push_back(end_exclusive);
    }

    /// True if some read position will soon need block `b`.
    fn wanted(&self, b: u64) -> bool {
        let off = b * BLOCK;
        self.cursors
            .lock()
            .unwrap()
            .iter()
            .any(|&x| off + BLOCK > x && off < x + (AHEAD + 1) * BLOCK)
    }

    /// Fetch the blocks after `b` in the background, in 1 MiB runs.
    pub fn read_ahead(self: &Arc<Self>, b: u64) {
        let last = (b + AHEAD).min(self.block_count().saturating_sub(1));
        let mut nb = b + 1;
        while nb <= last {
            let busy = self.is_ready(nb) || self.scheduled.lock().unwrap().contains(&nb);
            if busy {
                nb += 1;
                continue;
            }
            // Start a run here: up to RUN blocks that are neither ready nor queued.
            let mut count = 0;
            {
                let mut sched = self.scheduled.lock().unwrap();
                while count < RUN && nb + count <= last && !sched.contains(&(nb + count)) && !self.is_ready(nb + count) {
                    sched.insert(nb + count);
                    count += 1;
                }
            }
            let (first, me, sem) = (nb, self.clone(), self.prefetch.clone());
            tauri::async_runtime::spawn(async move {
                if let Ok(_permit) = sem.acquire().await {
                    // Skip read-ahead for a clip or position the player has left.
                    if me.is_active() && me.wanted(first) {
                        me.read_run(first, count).await;
                    }
                }
                let mut sched = me.scheduled.lock().unwrap();
                for i in 0..count {
                    sched.remove(&(first + i));
                }
            });
            nb += count;
        }
    }
}

#[cfg(windows)]
fn read_exact_at(f: &std::fs::File, buf: &mut [u8], mut offset: u64) -> std::io::Result<()> {
    use std::os::windows::fs::FileExt;
    let mut done = 0;
    while done < buf.len() {
        let n = f.seek_read(&mut buf[done..], offset)?;
        if n == 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "file ended early"));
        }
        done += n;
        offset += n as u64;
    }
    Ok(())
}

#[cfg(not(windows))]
fn read_exact_at(f: &std::fs::File, buf: &mut [u8], offset: u64) -> std::io::Result<()> {
    use std::os::unix::fs::FileExt;
    f.read_exact_at(buf, offset)
}
