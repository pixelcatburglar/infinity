use super::*;

#[test]
fn sha256_chunks_match_byte_buffer() {
    let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    assert_eq!(sha256_hex(b"abc"), expected);
    assert_eq!(sha256_hex_chunks([&b"a"[..], &b"bc"[..]]), expected);
}

#[test]
fn raw_hex_preserves_empty_bytes_and_byte_boundaries() {
    assert_eq!(hex_bytes(&[]), "");
    assert_eq!(hex_bytes(&[0x00, 0x01, 0x0f, 0x10, 0x7f, 0x80, 0xfe, 0xff]), "00010f107f80feff");
}
