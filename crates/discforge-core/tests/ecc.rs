use discforge_core::image::SECTOR_RAW_SIZE;
use discforge_core::util::ecc;
use discforge_core::util::sector::write_mode1_sync_header;

#[test]
fn mode1_generate_produces_self_consistent_ecc() {
    let mut sector = [0u8; SECTOR_RAW_SIZE];
    write_mode1_sync_header(&mut sector, 0);
    // Populate user data with a deterministic pattern.
    for i in 0..2048 {
        sector[16 + i] = (i * 7 + 3) as u8;
    }
    ecc::generate_mode1(&mut sector);
    let result = ecc::verify_mode1(&sector);
    assert!(result.edc_ok, "EDC must verify after generate");
    assert!(result.p_ok, "P-parity must verify after generate");
    assert!(result.q_ok, "Q-parity must verify after generate");
}

#[test]
fn mode1_edc_mismatch_detected() {
    let mut sector = [0u8; SECTOR_RAW_SIZE];
    write_mode1_sync_header(&mut sector, 100);
    for i in 0..2048 {
        sector[16 + i] = i as u8;
    }
    ecc::generate_mode1(&mut sector);
    // Corrupt one user byte.
    sector[16 + 500] ^= 0xFF;
    let result = ecc::verify_mode1(&sector);
    assert!(!result.edc_ok || !result.p_ok || !result.q_ok);
}

#[test]
fn mode2_form1_generate_verifies() {
    let mut sector = [0u8; SECTOR_RAW_SIZE];
    discforge_core::util::sector::write_mode2_sync_header(&mut sector, 50);
    // Zero subheader, deterministic user data.
    for i in 0..2048 {
        sector[24 + i] = (i as u8).wrapping_mul(3);
    }
    ecc::generate_mode2_form1(&mut sector);
    let result = ecc::verify_mode2_form1(&sector);
    assert!(result.edc_ok);
    assert!(result.p_ok);
    assert!(result.q_ok);
}

#[test]
fn mode2_form2_generate_verifies() {
    let mut sector = [0u8; SECTOR_RAW_SIZE];
    discforge_core::util::sector::write_mode2_sync_header(&mut sector, 75);
    for i in 0..2324 {
        sector[24 + i] = (i as u8).wrapping_add(1);
    }
    ecc::generate_mode2_form2(&mut sector);
    let result = ecc::verify_mode2_form2(&sector);
    assert!(result.edc_ok);
}

#[test]
fn mode2_form1_ecc_ignores_header_bytes() {
    // Mode 2 Form 1 ECC covers the subheader/data/EDC block but treats the
    // 4-byte header as zero. Changing the header MSF must not change P/Q.
    let mut a = [0u8; SECTOR_RAW_SIZE];
    discforge_core::util::sector::write_mode2_sync_header(&mut a, 0);
    a[16] = 0x00;
    a[17] = 0x00;
    a[18] = 0x08;
    a[19] = 0x00;
    for i in 0..2048 {
        a[24 + i] = (i as u8).wrapping_mul(7).wrapping_add(3);
    }
    ecc::generate_mode2_form1(&mut a);
    let pq = a[2076..2352].to_vec();

    let mut b = a;
    discforge_core::util::sector::write_mode2_sync_header(&mut b, 12345);
    ecc::generate_mode2_form1(&mut b);
    assert_eq!(&b[2076..2352], pq.as_slice());

    let result = ecc::verify_mode2_form1(&b);
    assert!(result.edc_ok && result.p_ok && result.q_ok);
}
