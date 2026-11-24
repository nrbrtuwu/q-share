//! Keyframe times of an MP4/MOV, read from the `moov` index only (no media data).
//! The player snaps fast seeks to these so a frame appears without decoding a
//! whole GOP. Fragmented MP4 and other containers return None.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Keyframe presentation times in seconds, ascending.
pub fn mp4_keyframes(path: &Path) -> Option<Vec<f64>> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let moov = read_top_level(&mut f, len, b"moov")?;
    keyframes_from_moov(&moov)
}

/// Find a top-level box and return its payload.
fn read_top_level<R: Read + Seek>(r: &mut R, len: u64, want: &[u8; 4]) -> Option<Vec<u8>> {
    let mut pos = 0u64;
    for _ in 0..10_000 {
        if pos + 8 > len {
            return None;
        }
        r.seek(SeekFrom::Start(pos)).ok()?;
        let mut hdr = [0u8; 8];
        r.read_exact(&mut hdr).ok()?;
        let mut size = u32::from_be_bytes(hdr[0..4].try_into().ok()?) as u64;
        let mut header = 8u64;
        if size == 1 {
            let mut ext = [0u8; 8];
            r.read_exact(&mut ext).ok()?;
            size = u64::from_be_bytes(ext);
            header = 16;
        } else if size == 0 {
            size = len - pos;
        }
        if size < header {
            return None;
        }
        if &hdr[4..8] == want {
            let n = size - header;
            if n > 256 << 20 {
                return None; // unreasonable index size
            }
            let mut buf = vec![0u8; n as usize];
            r.read_exact(&mut buf).ok()?;
            return Some(buf);
        }
        pos = pos.checked_add(size)?;
    }
    None
}

/// Iterate (type, payload) of the boxes inside `buf`.
fn boxes(buf: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    let mut pos = 0usize;
    std::iter::from_fn(move || {
        if pos + 8 > buf.len() {
            return None;
        }
        let mut size = u32::from_be_bytes(buf[pos..pos + 4].try_into().ok()?) as usize;
        let kind = &buf[pos + 4..pos + 8];
        let mut header = 8;
        if size == 1 {
            if pos + 16 > buf.len() {
                return None;
            }
            size = u64::from_be_bytes(buf[pos + 8..pos + 16].try_into().ok()?) as usize;
            header = 16;
        } else if size == 0 {
            size = buf.len() - pos;
        }
        if size < header || pos + size > buf.len() {
            return None;
        }
        let payload = &buf[pos + header..pos + size];
        pos += size;
        Some((kind, payload))
    })
}

fn child<'a>(buf: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(buf).find(|(k, _)| k == kind).map(|(_, p)| p)
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// Timescale from an mvhd or mdhd payload (same layout up to the timescale).
fn header_timescale(p: &[u8]) -> Option<u32> {
    match p.first()? {
        1 => u32_at(p, 20),
        _ => u32_at(p, 12),
    }
}

pub fn keyframes_from_moov(moov: &[u8]) -> Option<Vec<f64>> {
    let movie_scale = child(moov, b"mvhd").and_then(header_timescale).unwrap_or(1000).max(1);
    for (kind, trak) in boxes(moov) {
        if kind != b"trak" {
            continue;
        }
        let Some(mdia) = child(trak, b"mdia") else { continue };
        let is_video = child(mdia, b"hdlr").and_then(|h| h.get(8..12)) == Some(b"vide");
        if !is_video {
            continue;
        }
        let scale = child(mdia, b"mdhd").and_then(header_timescale)?.max(1) as f64;
        let stbl = child(child(mdia, b"minf")?, b"stbl")?;
        let stts = child(stbl, b"stts")?;
        // No stss means every sample is a keyframe; not useful for snapping.
        let stss = child(stbl, b"stss")?;
        let ctts = child(stbl, b"ctts");

        // Edit list: an empty first edit delays the track; media_time shifts it.
        let (mut delay_s, mut media_shift) = (0.0f64, 0i64);
        if let Some(elst) = child(trak, b"edts").and_then(|e| child(e, b"elst")) {
            let v1 = elst.first() == Some(&1);
            let count = u32_at(elst, 4)? as usize;
            let entry = if v1 { 20 } else { 12 };
            for i in 0..count.min(4) {
                let at = 8 + i * entry;
                let (dur, mt) = if v1 {
                    (u64_at(elst, at)? as f64, u64_at(elst, at + 8)? as i64)
                } else {
                    (u32_at(elst, at)? as f64, u32_at(elst, at + 4)? as i32 as i64)
                };
                if mt == -1 {
                    delay_s += dur / movie_scale as f64;
                } else {
                    media_shift = mt;
                    break;
                }
            }
        }

        // Keyframe sample numbers (1-based), ascending.
        let n_sync = u32_at(stss, 4)? as usize;
        let mut sync = Vec::with_capacity(n_sync);
        for i in 0..n_sync {
            sync.push(u32_at(stss, 8 + i * 4)?);
        }

        // Walk stts (decode times) and ctts (composition offsets) together.
        let stts_n = u32_at(stts, 4)? as usize;
        let ctts_v1 = ctts.map(|c| c.first() == Some(&1)).unwrap_or(false);
        let ctts_n = ctts.and_then(|c| u32_at(c, 4)).unwrap_or(0) as usize;
        let (mut ci, mut c_left) = (0usize, 0u32);
        let mut c_off = 0i64;
        let next_ctts = |ci: &mut usize, c_left: &mut u32, c_off: &mut i64| -> Option<()> {
            let c = ctts?;
            while *c_left == 0 && *ci < ctts_n {
                *c_left = u32_at(c, 8 + *ci * 8)?;
                let raw = u32_at(c, 12 + *ci * 8)?;
                *c_off = if ctts_v1 { raw as i32 as i64 } else { raw as i64 };
                *ci += 1;
            }
            Some(())
        };

        let mut out = Vec::with_capacity(sync.len());
        let mut sample = 1u32;
        let mut dts = 0i64;
        let mut si = 0usize;
        'outer: for e in 0..stts_n {
            let count = u32_at(stts, 8 + e * 8)?;
            let delta = u32_at(stts, 12 + e * 8)? as i64;
            for _ in 0..count {
                if ctts.is_some() {
                    next_ctts(&mut ci, &mut c_left, &mut c_off);
                }
                if si < sync.len() && sync[si] == sample {
                    let pts = dts + if ctts.is_some() { c_off } else { 0 } - media_shift;
                    out.push((pts as f64 / scale + delay_s).max(0.0));
                    si += 1;
                    if si == sync.len() {
                        break 'outer;
                    }
                }
                if c_left > 0 {
                    c_left -= 1;
                }
                dts += delta;
                sample += 1;
            }
        }
        out.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        return if out.is_empty() { None } else { Some(out) };
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bx(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut v = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(kind);
        v.extend_from_slice(payload);
        v
    }

    fn full(version: u8, rest: &[u32]) -> Vec<u8> {
        let mut v = vec![version, 0, 0, 0];
        for x in rest {
            v.extend_from_slice(&x.to_be_bytes());
        }
        v
    }

    /// 60 fps (timescale 60000, delta 1000), 300 samples, keyframe every 120.
    fn moov(with_ctts: bool, edit_shift: Option<u32>) -> Vec<u8> {
        let hdlr = {
            let mut p = full(0, &[0]);
            p.extend_from_slice(b"vide");
            p.extend_from_slice(&[0u8; 12]);
            p
        };
        let mdhd = full(0, &[0, 0, 60000, 300_000]);
        let stts = full(0, &[1, 300, 1000]);
        let stss = full(0, &[3, 1, 121, 241]);
        let mut stbl_payload = [bx(b"stts", &stts), bx(b"stss", &stss)].concat();
        if with_ctts {
            // Every sample shown 2000 ticks later (B-frame style reordering).
            stbl_payload.extend(bx(b"ctts", &full(0, &[1, 300, 2000])));
        }
        let stbl = bx(b"stbl", &stbl_payload);
        let minf = bx(b"minf", &stbl);
        let mdia = bx(b"mdia", &[bx(b"mdhd", &mdhd), bx(b"hdlr", &hdlr), minf].concat());
        let mut trak_payload = Vec::new();
        if let Some(shift) = edit_shift {
            let elst = full(0, &[1, 5000, shift, 0x0001_0000]);
            trak_payload.extend(bx(b"edts", &bx(b"elst", &elst)));
        }
        trak_payload.extend(mdia);
        let trak = bx(b"trak", &trak_payload);
        let mvhd = full(0, &[0, 0, 1000, 5000]);
        [bx(b"mvhd", &mvhd), trak].concat()
    }

    fn close(a: &[f64], b: &[f64]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-9)
    }

    #[test]
    fn reads_keyframe_times() {
        let k = keyframes_from_moov(&moov(false, None)).unwrap();
        assert!(close(&k, &[0.0, 2.0, 4.0]), "{k:?}");
    }

    #[test]
    fn applies_composition_offsets_and_edit_list() {
        let k = keyframes_from_moov(&moov(true, Some(2000))).unwrap();
        assert!(close(&k, &[0.0, 2.0, 4.0]), "{k:?}");
        let k = keyframes_from_moov(&moov(true, None)).unwrap();
        assert!(close(&k, &[2000.0 / 60000.0, 2.0 + 2000.0 / 60000.0, 4.0 + 2000.0 / 60000.0]), "{k:?}");
    }

    #[test]
    fn finds_moov_after_mdat() {
        let file = [bx(b"ftyp", b"isom\0\0\0\0"), bx(b"mdat", &[0u8; 64]), bx(b"moov", &moov(false, None))].concat();
        let len = file.len() as u64;
        let moov_payload = read_top_level(&mut std::io::Cursor::new(file), len, b"moov").unwrap();
        assert!(close(&keyframes_from_moov(&moov_payload).unwrap(), &[0.0, 2.0, 4.0]));
    }

    #[test]
    fn rejects_garbage() {
        assert_eq!(keyframes_from_moov(&[1, 2, 3]), None);
        assert_eq!(read_top_level(&mut std::io::Cursor::new(vec![0u8; 4]), 4, b"moov"), None);
    }
}
