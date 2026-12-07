use crate::image::SECTOR_RAW_SIZE;

const SYNC: [u8; 12] = [
    0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00,
];

/// Write the 12-byte sync pattern and 4-byte MSF+mode header.
pub fn write_sync_and_header(out: &mut [u8; SECTOR_RAW_SIZE], lba: u32, mode_byte: u8) {
    out[0..12].copy_from_slice(&SYNC);
    let abs = lba + 150;
    let m = abs / (75 * 60);
    let s = (abs / 75) % 60;
    let f = abs % 75;
    out[12] = to_bcd(m as u8);
    out[13] = to_bcd(s as u8);
    out[14] = to_bcd(f as u8);
    out[15] = mode_byte;
}

pub fn write_mode1_sync_header(out: &mut [u8; SECTOR_RAW_SIZE], lba: u32) {
    write_sync_and_header(out, lba, 0x01);
}

pub fn write_mode2_sync_header(out: &mut [u8; SECTOR_RAW_SIZE], lba: u32) {
    write_sync_and_header(out, lba, 0x02);
}

pub fn to_bcd(n: u8) -> u8 {
    ((n / 10) << 4) | (n % 10)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bcd() {
        assert_eq!(to_bcd(0), 0x00);
        assert_eq!(to_bcd(9), 0x09);
        assert_eq!(to_bcd(10), 0x10);
        assert_eq!(to_bcd(59), 0x59);
    }

    #[test]
    fn header_lba_zero_is_msf_000200() {
        let mut buf = [0u8; SECTOR_RAW_SIZE];
        write_mode1_sync_header(&mut buf, 0);
        assert_eq!(&buf[12..15], &[0x00, 0x02, 0x00]);
        assert_eq!(buf[15], 0x01);
    }

    #[test]
    fn header_mode2_sets_0x02() {
        let mut buf = [0u8; SECTOR_RAW_SIZE];
        write_mode2_sync_header(&mut buf, 0);
        assert_eq!(buf[15], 0x02);
    }
}
