//! EDC and ECC computation for CD-ROM sectors (ECMA-130 / Yellow Book).
//!
//! - **EDC** is CRC-32 with polynomial 0x8001801B (reflected form 0xD8018001),
//!   stored little-endian.
//! - **ECC** is Reed-Solomon over GF(2^8) with primitive polynomial 0x11D.
//!   P-parity is (26,24) RS, Q-parity is (45,43) RS. Both use the same
//!   generator G(x) = x^2 + 3x + 2 (roots α^0, α^1).
//!
//! P and Q both use the standard ECMA-130 interleavers. Q uses the diagonal
//! mapping (major_mult=86, minor_inc=88), verified byte-for-byte against the
//! Q parity of real `isofs-m1.bin` sectors in `tests/libcdio.rs`.
//!
//! Mode 2 Form 1 ECC treats the 4-byte sector header as zero (the header is
//! not part of the Mode 2 ECC codeword), while Mode 1 ECC includes it. This
//! distinction was verified against real PSX Mode 2 sectors.

use crate::image::SECTOR_RAW_SIZE;
use std::sync::OnceLock;

const EDC_POLY_REFLECTED: u32 = 0xD801_8001;

fn edc_table() -> &'static [u32; 256] {
    static TABLE: OnceLock<[u32; 256]> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for i in 0..256u32 {
            let mut v = i;
            for _ in 0..8 {
                v = (v >> 1) ^ (if v & 1 != 0 { EDC_POLY_REFLECTED } else { 0 });
            }
            t[i as usize] = v;
        }
        t
    })
}

/// CRC-32/EDC over `data`.
pub fn edc_compute(data: &[u8]) -> u32 {
    let table = edc_table();
    let mut crc: u32 = 0;
    for &b in data {
        crc = (crc >> 8) ^ table[((crc ^ b as u32) & 0xFF) as usize];
    }
    crc
}

fn read_u32_le(bytes: &[u8]) -> u32 {
    (bytes[0] as u32)
        | ((bytes[1] as u32) << 8)
        | ((bytes[2] as u32) << 16)
        | ((bytes[3] as u32) << 24)
}

fn mul_alpha(x: u8) -> u8 {
    (x << 1) ^ (if x & 0x80 != 0 { 0x1D } else { 0 })
}

/// Systematic RS encoder for G(x) = x^2 + 3x + 2 (roots α^0, α^1).
/// Returns `(p_high, p_low)`: coefficients of x^1 and x^0 respectively.
fn rs_encode(data: &[u8]) -> (u8, u8) {
    let mut s0: u8 = 0;
    let mut s1: u8 = 0;
    for &d in data {
        let fb = d ^ s1;
        let new_s1 = s0 ^ mul_alpha(fb) ^ fb; // 3*fb = 2*fb ^ fb
        let new_s0 = mul_alpha(fb); // 2*fb
        s0 = new_s0;
        s1 = new_s1;
    }
    (s1, s0)
}

/// P-parity: 86 columns × 24 data bytes → 2 parity bytes each → 172 bytes.
fn compute_p(src: &[u8]) -> [u8; 172] {
    debug_assert_eq!(src.len(), 2064);
    let mut dest = [0u8; 172];
    for i in 0..86 {
        let mut col = [0u8; 24];
        for j in 0..24 {
            col[j] = src[i + 86 * j];
        }
        let (p_high, p_low) = rs_encode(&col);
        dest[i] = p_high;
        dest[i + 86] = p_low;
    }
    dest
}

/// GF(2^8) multiply-by-2 table used by the ECMA-130 P/Q interleaver.
fn ecc_f_lut() -> &'static [u8; 256] {
    static TABLE: OnceLock<[u8; 256]> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut t = [0u8; 256];
        for (i, v) in t.iter_mut().enumerate() {
            *v = mul_alpha(i as u8);
        }
        t
    })
}

/// Inverse table for the ECMA-130 P/Q interleaver.
fn ecc_b_lut() -> &'static [u8; 256] {
    static TABLE: OnceLock<[u8; 256]> = OnceLock::new();
    TABLE.get_or_init(|| {
        let f = ecc_f_lut();
        let mut t = [0u8; 256];
        for i in 0..256usize {
            t[i ^ f[i] as usize] = i as u8;
        }
        t
    })
}

/// Standard ECMA-130 ECC block encoder used for both P and Q parity.
fn ecc_compute_block(
    src: &[u8],
    major_count: usize,
    minor_count: usize,
    major_mult: usize,
    minor_inc: usize,
    dest: &mut [u8],
) {
    let size = major_count * minor_count;
    debug_assert!(src.len() >= size);
    let f = ecc_f_lut();
    let b = ecc_b_lut();
    for major in 0..major_count {
        let mut index = (major >> 1) * major_mult + (major & 1);
        let mut ecc_a: u8 = 0;
        let mut ecc_b: u8 = 0;
        for _ in 0..minor_count {
            let temp = src[index];
            index += minor_inc;
            if index >= size {
                index -= size;
            }
            ecc_a ^= temp;
            ecc_b ^= temp;
            ecc_a = f[ecc_a as usize];
        }
        ecc_a = b[(f[ecc_a as usize] ^ ecc_b) as usize];
        dest[major] = ecc_a;
        dest[major + major_count] = ecc_a ^ ecc_b;
    }
}

/// Q-parity: 52 columns × 43 bytes → 2 parity bytes each → 104 bytes.
fn compute_q(src: &[u8]) -> [u8; 104] {
    debug_assert_eq!(src.len(), 2236);
    let mut dest = [0u8; 104];
    ecc_compute_block(src, 52, 43, 86, 88, &mut dest);
    dest
}

/// Fill EDC and ECC for a Mode 1 sector. Assumes sync/header/user data are
/// already populated and the reserved bytes (2068..2076) are zero.
pub fn generate_mode1(sector: &mut [u8; SECTOR_RAW_SIZE]) {
    let edc = edc_compute(&sector[0..2064]);
    sector[2064..2068].copy_from_slice(&edc.to_le_bytes());

    let p = compute_p(&sector[12..2076]);
    sector[2076..2248].copy_from_slice(&p);
    let q = compute_q(&sector[12..2248]);
    sector[2248..2352].copy_from_slice(&q);
}

/// ECC source for Mode 2 Form 1: the 4-byte header is treated as zero (it is
/// not protected by the ECC codeword); the 8-byte subheader, user data, and
/// EDC occupy the remaining 2064 bytes.
fn mode2_form1_p_source(sector: &[u8; SECTOR_RAW_SIZE]) -> [u8; 2064] {
    let mut src = [0u8; 2064];
    src[4..].copy_from_slice(&sector[16..2076]);
    src
}

fn mode2_form1_q_source(sector: &[u8; SECTOR_RAW_SIZE]) -> [u8; 2236] {
    let mut src = [0u8; 2236];
    src[4..].copy_from_slice(&sector[16..2248]);
    src
}

/// Fill EDC and ECC for a Mode 2 Form 1 sector. Assumes sync/header/subheader
/// and user data (24..2072) are populated. Subheader bytes must be set by the
/// caller before calling this.
pub fn generate_mode2_form1(sector: &mut [u8; SECTOR_RAW_SIZE]) {
    let edc = edc_compute(&sector[16..2072]);
    sector[2072..2076].copy_from_slice(&edc.to_le_bytes());

    let p = compute_p(&mode2_form1_p_source(sector));
    sector[2076..2248].copy_from_slice(&p);
    let q = compute_q(&mode2_form1_q_source(sector));
    sector[2248..2352].copy_from_slice(&q);
}

/// Fill EDC for a Mode 2 Form 2 sector. No ECC. Assumes sync/header/subheader
/// and user data (24..2348) are populated.
pub fn generate_mode2_form2(sector: &mut [u8; SECTOR_RAW_SIZE]) {
    let edc = edc_compute(&sector[16..2348]);
    sector[2348..2352].copy_from_slice(&edc.to_le_bytes());
}

#[derive(Clone, Copy, Debug)]
pub struct VerifyResult {
    pub edc_ok: bool,
    pub p_ok: bool,
    pub q_ok: bool,
}

pub fn verify_mode1(sector: &[u8; SECTOR_RAW_SIZE]) -> VerifyResult {
    let stored_edc = read_u32_le(&sector[2064..2068]);
    let computed_edc = edc_compute(&sector[0..2064]);

    let mut probe = *sector;
    let p = compute_p(&probe[12..2076]);
    let p_ok = probe[2076..2248] == p;
    probe[2076..2248].copy_from_slice(&p);
    let q = compute_q(&probe[12..2248]);
    let q_ok = sector[2248..2352] == q;

    VerifyResult {
        edc_ok: stored_edc == computed_edc,
        p_ok,
        q_ok,
    }
}

pub fn verify_mode2_form1(sector: &[u8; SECTOR_RAW_SIZE]) -> VerifyResult {
    let stored_edc = read_u32_le(&sector[2072..2076]);
    let computed_edc = edc_compute(&sector[16..2072]);

    let mut probe = *sector;
    let p = compute_p(&mode2_form1_p_source(&probe));
    let p_ok = probe[2076..2248] == p;
    probe[2076..2248].copy_from_slice(&p);
    let q = compute_q(&mode2_form1_q_source(&probe));
    let q_ok = sector[2248..2352] == q;

    VerifyResult {
        edc_ok: stored_edc == computed_edc,
        p_ok,
        q_ok,
    }
}

pub fn verify_mode2_form2(sector: &[u8; SECTOR_RAW_SIZE]) -> VerifyResult {
    let stored_edc = read_u32_le(&sector[2348..2352]);
    let computed_edc = edc_compute(&sector[16..2348]);
    VerifyResult {
        edc_ok: stored_edc == computed_edc,
        p_ok: true,
        q_ok: true,
    }
}
