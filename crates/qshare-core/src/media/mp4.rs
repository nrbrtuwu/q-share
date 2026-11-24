//! Find where the `moov` atom sits in an MP4/MOV file by walking top-level boxes.
//! Reads only box headers, so it stays fast over SMB.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoovPosition {
    /// moov comes before mdat: playback and Discord can start without reading the end.
    Start,
    /// moov comes after mdat: needs a faststart remux.
    End,
    /// Not an ISO-BMFF file, or the boxes could not be read.
    Unknown,
}

pub fn moov_position(path: &Path) -> std::io::Result<MoovPosition> {
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    Ok(scan(&mut f, len))
}

pub fn scan<R: Read + Seek>(r: &mut R, len: u64) -> MoovPosition {
    let mut pos = 0u64;
    let mut seen_mdat = false;
    // A sane file has few top-level boxes; cap the walk.
    for _ in 0..1000 {
        if pos + 8 > len {
            break;
        }
        if r.seek(SeekFrom::Start(pos)).is_err() {
            return MoovPosition::Unknown;
        }
        let mut hdr = [0u8; 8];
        if r.read_exact(&mut hdr).is_err() {
            return MoovPosition::Unknown;
        }
        let mut size = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
        let kind = &hdr[4..8];
        if size == 1 {
            let mut ext = [0u8; 8];
            if r.read_exact(&mut ext).is_err() {
                return MoovPosition::Unknown;
            }
            size = u64::from_be_bytes(ext);
        } else if size == 0 {
            size = len - pos; // box runs to end of file
        }
        if pos == 0 && kind != b"ftyp" && kind != b"wide" && kind != b"free" && kind != b"skip" {
            return MoovPosition::Unknown;
        }
        match kind {
            b"moov" => return if seen_mdat { MoovPosition::End } else { MoovPosition::Start },
            b"mdat" => seen_mdat = true,
            _ => {}
        }
        if size < 8 {
            return MoovPosition::Unknown;
        }
        pos = pos.saturating_add(size);
    }
    MoovPosition::Unknown
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn boxed(kind: &[u8; 4], payload: usize) -> Vec<u8> {
        let mut v = ((payload + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(kind);
        v.extend(std::iter::repeat(0u8).take(payload));
        v
    }

    fn check(parts: &[Vec<u8>]) -> MoovPosition {
        let data: Vec<u8> = parts.concat();
        let len = data.len() as u64;
        scan(&mut Cursor::new(data), len)
    }

    #[test]
    fn detects_faststart() {
        assert_eq!(check(&[boxed(b"ftyp", 16), boxed(b"moov", 40), boxed(b"mdat", 100)]), MoovPosition::Start);
    }

    #[test]
    fn detects_moov_at_end() {
        assert_eq!(check(&[boxed(b"ftyp", 16), boxed(b"mdat", 100), boxed(b"moov", 40)]), MoovPosition::End);
    }

    #[test]
    fn handles_64bit_sizes() {
        let mut big = 1u32.to_be_bytes().to_vec();
        big.extend_from_slice(b"mdat");
        big.extend_from_slice(&(16u64 + 20).to_be_bytes());
        big.extend(std::iter::repeat(0u8).take(20));
        assert_eq!(check(&[boxed(b"ftyp", 8), big, boxed(b"moov", 8)]), MoovPosition::End);
    }

    #[test]
    fn rejects_non_mp4() {
        assert_eq!(check(&[vec![0x1A, 0x45, 0xDF, 0xA3, 0, 0, 0, 0, 0, 0]]), MoovPosition::Unknown);
        assert_eq!(check(&[]), MoovPosition::Unknown);
    }
}
