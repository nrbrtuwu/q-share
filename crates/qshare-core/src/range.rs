//! HTTP Range handling for the in-app player (single byte ranges only, which
//! is what video elements send).

/// Result of reading a `Range` header against a file of `len` bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeReq {
    /// No usable header: serve from the start.
    Full,
    /// Inclusive byte range, already clamped to the file.
    Bytes(u64, u64),
    /// Start beyond the end of the file: answer 416.
    Unsatisfiable,
}

pub fn parse_range(header: Option<&str>, len: u64) -> RangeReq {
    let Some(h) = header else { return RangeReq::Full };
    let Some(spec) = h.trim().strip_prefix("bytes=") else { return RangeReq::Full };
    // Only the first range of a multi-range request is honoured.
    let spec = spec.split(',').next().unwrap_or("").trim();
    let Some((a, b)) = spec.split_once('-') else { return RangeReq::Full };
    let (a, b) = (a.trim(), b.trim());
    if len == 0 {
        return RangeReq::Unsatisfiable;
    }
    if a.is_empty() {
        // Suffix range: the last N bytes.
        let Ok(n) = b.parse::<u64>() else { return RangeReq::Full };
        if n == 0 {
            return RangeReq::Unsatisfiable;
        }
        return RangeReq::Bytes(len.saturating_sub(n), len - 1);
    }
    let Ok(start) = a.parse::<u64>() else { return RangeReq::Full };
    if start >= len {
        return RangeReq::Unsatisfiable;
    }
    let end = if b.is_empty() {
        len - 1
    } else {
        match b.parse::<u64>() {
            Ok(e) if e >= start => e.min(len - 1),
            _ => return RangeReq::Full,
        }
    };
    RangeReq::Bytes(start, end)
}

/// Limit one response to `max` bytes so a seek never waits for a huge read.
/// Players ask again for the rest.
pub fn cap(start: u64, end: u64, max: u64) -> (u64, u64) {
    (start, end.min(start + max - 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ranges() {
        assert_eq!(parse_range(None, 100), RangeReq::Full);
        assert_eq!(parse_range(Some("bytes=0-"), 100), RangeReq::Bytes(0, 99));
        assert_eq!(parse_range(Some("bytes=10-19"), 100), RangeReq::Bytes(10, 19));
        assert_eq!(parse_range(Some("bytes=90-500"), 100), RangeReq::Bytes(90, 99));
        assert_eq!(parse_range(Some("bytes=-10"), 100), RangeReq::Bytes(90, 99));
        assert_eq!(parse_range(Some("bytes=-500"), 100), RangeReq::Bytes(0, 99));
        assert_eq!(parse_range(Some("bytes=100-"), 100), RangeReq::Unsatisfiable);
        assert_eq!(parse_range(Some("bytes=5-1"), 100), RangeReq::Full);
        assert_eq!(parse_range(Some("items=0-1"), 100), RangeReq::Full);
        assert_eq!(parse_range(Some("bytes=0-1, 5-6"), 100), RangeReq::Bytes(0, 1));
        assert_eq!(parse_range(Some("bytes=0-"), 0), RangeReq::Unsatisfiable);
    }

    #[test]
    fn caps_long_ranges() {
        assert_eq!(cap(0, 3_000_000_000, 1 << 20), (0, (1 << 20) - 1));
        assert_eq!(cap(10, 19, 1 << 20), (10, 19));
    }
}
