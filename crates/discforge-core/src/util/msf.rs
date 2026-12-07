//! MSF (minutes:seconds:frames) parsing and formatting.
//!
//! Two conventions in the wild:
//!
//! * **Standard CD convention** — MSF `00:02:00` is LBA 0. The 2-second
//!   lead-in is baked into the LBA origin. Used by Redump, cdrdao, wodim,
//!   and most modern tools. `parse_msf_disc` implements this.
//! * **File-local convention** — MSF `00:00:00` is the start of the file.
//!   Used inside `FILE` blocks in multi-file CUEs where each file contains
//!   one track. `parse_msf_local` implements this.
//!
//! Validation: seconds must be 0..=59, frames must be 0..=74, exactly three
//! colon-separated components. Rejects malformed input.

/// Parse MSF in the disc-wide convention: `00:02:00` → LBA 0.
/// Saturates to 0 for MSFs smaller than `00:02:00` so non-standard CUEs
/// that write `00:00:00` for track 1 still work.
pub fn parse_msf_disc(s: &str) -> crate::Result<u32> {
    let (m, sec, f) = parse_components(s)?;
    let msf = m * 60 * 75 + sec * 75 + f;
    Ok(msf.saturating_sub(150))
}

/// Parse MSF in the file-local convention: `00:00:00` → local sector 0.
pub fn parse_msf_local(s: &str) -> crate::Result<u32> {
    let (m, sec, f) = parse_components(s)?;
    Ok(m * 60 * 75 + sec * 75 + f)
}

/// Parse MSF without applying any convention offset. Raw sector count.
/// Used by the CUE parser, which stores the raw MSF value and decides the
/// convention (disc-wide vs file-local) later based on single-/multi-FILE.
pub fn parse_msf_raw(s: &str) -> crate::Result<u32> {
    let (m, sec, f) = parse_components(s)?;
    Ok(m * 60 * 75 + sec * 75 + f)
}

/// Format an absolute LBA in the disc-wide convention.
pub fn fmt_msf_absolute(lba: u32) -> String {
    let msf = lba.saturating_add(150);
    fmt_components(msf)
}

/// Format a file-local sector offset.
pub fn fmt_msf_local(sector: u32) -> String {
    fmt_components(sector)
}

fn parse_components(s: &str) -> crate::Result<(u32, u32, u32)> {
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() != 3 {
        return Err(crate::Error::Parse(format!(
            "invalid MSF '{}': expected MM:SS:FF",
            s
        )));
    }
    let m: u32 = parts[0]
        .parse()
        .map_err(|_| crate::Error::Parse(format!("invalid MSF '{}'", s)))?;
    let sec: u32 = parts[1]
        .parse()
        .map_err(|_| crate::Error::Parse(format!("invalid MSF '{}'", s)))?;
    let f: u32 = parts[2]
        .parse()
        .map_err(|_| crate::Error::Parse(format!("invalid MSF '{}'", s)))?;
    if sec >= 60 {
        return Err(crate::Error::Parse(format!(
            "invalid MSF '{}': seconds {} out of range 0..=59",
            s, sec
        )));
    }
    if f >= 75 {
        return Err(crate::Error::Parse(format!(
            "invalid MSF '{}': frames {} out of range 0..=74",
            s, f
        )));
    }
    Ok((m, sec, f))
}

fn fmt_components(sectors: u32) -> String {
    let m = sectors / (60 * 75);
    let s = (sectors / 75) % 60;
    let f = sectors % 75;
    format!("{:02}:{:02}:{:02}", m, s, f)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disc_standard_start_is_zero() {
        assert_eq!(parse_msf_disc("00:02:00").unwrap(), 0);
    }

    #[test]
    fn disc_nonstandard_zero_is_zero() {
        assert_eq!(parse_msf_disc("00:00:00").unwrap(), 0);
    }

    #[test]
    fn disc_roundtrip() {
        for lba in [0u32, 1, 75, 150, 22350, 22500] {
            let s = fmt_msf_absolute(lba);
            assert_eq!(parse_msf_disc(&s).unwrap(), lba);
        }
    }

    #[test]
    fn local_roundtrip() {
        for sector in [0u32, 1, 150, 22350, 22500] {
            let s = fmt_msf_local(sector);
            assert_eq!(parse_msf_local(&s).unwrap(), sector);
        }
    }

    #[test]
    fn invalid_msf_rejected() {
        assert!(parse_msf_disc("not-msf").is_err());
        assert!(parse_msf_disc("00:02").is_err());
        assert!(parse_msf_disc("00:02:00:00").is_err());
    }

    #[test]
    fn seconds_out_of_range_rejected() {
        assert!(parse_msf_disc("00:60:00").is_err());
        assert!(parse_msf_disc("00:99:00").is_err());
    }

    #[test]
    fn frames_out_of_range_rejected() {
        assert!(parse_msf_disc("00:00:75").is_err());
        assert!(parse_msf_disc("00:00:99").is_err());
    }
}
