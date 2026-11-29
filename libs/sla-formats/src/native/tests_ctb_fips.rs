// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
use super::*;

fn hex<const N: usize>(s: &str) -> [u8; N] {
    std::array::from_fn(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
}

#[test]
fn fips_197_aes256_known_answer() {
    let aes = Aes256::new(&std::array::from_fn(|i| i as u8));
    let mut block = hex("00112233445566778899aabbccddeeff");
    aes.encrypt(&mut block);
    assert_eq!(block, hex("8ea2b7ca516745bfeafc49904b496089"));
}

#[test]
fn nist_sp800_38a_cbc_two_blocks() {
    let aes = Aes256::new(&hex(
        "603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4",
    ));
    let mut previous = hex::<16>("000102030405060708090a0b0c0d0e0f");
    for (input, expected) in [
        (
            "6bc1bee22e409f96e93d7e117393172a",
            "f58c4c04d6e5f1ba779eabfb5f7bfbd6",
        ),
        (
            "ae2d8a571e03ac9c9eb76fac45af8e51",
            "9cfc4e967edb808d679f777bc6702c7d",
        ),
    ] {
        let mut block = hex::<16>(input);
        for i in 0..16 {
            block[i] ^= previous[i];
        }
        aes.encrypt(&mut block);
        assert_eq!(block, hex::<16>(expected));
        previous = block;
    }
}

/// The inverse transform exists only in tests, to inspect serialized metadata
/// without relying on the writer's forward AES operation as a decoder.
pub(in crate::native) fn decrypt(ciphertext: &[u8]) -> Vec<u8> {
    let aes = Aes256::new(&KEY);
    let mut inverse = [0; 256];
    for (i, &s) in aes.sbox.iter().enumerate() {
        inverse[s as usize] = i as u8;
    }
    let mut previous = IV;
    let mut out = Vec::new();
    for cipher in ciphertext.as_chunks::<16>().0 {
        let mut block = *cipher;
        for round in (1..=14).rev() {
            for (b, k) in block.iter_mut().zip(&aes.keys[16 * round..16 * round + 16]) {
                *b ^= k;
            }
            if round < 14 {
                for column in block.as_chunks_mut::<4>().0 {
                    let a = *column;
                    for j in 0..4 {
                        column[j] = multiply(a[j], 14)
                            ^ multiply(a[(j + 1) % 4], 11)
                            ^ multiply(a[(j + 2) % 4], 13)
                            ^ multiply(a[(j + 3) % 4], 9);
                    }
                }
            }
            let old = block;
            for column in 0..4 {
                for row in 0..4 {
                    block[column * 4 + row] =
                        inverse[old[((column + 4 - row) % 4) * 4 + row] as usize];
                }
            }
        }
        for i in 0..16 {
            block[i] ^= aes.keys[i] ^ previous[i];
        }
        previous.copy_from_slice(cipher);
        out.extend_from_slice(&block);
    }
    out
}

#[test]
fn cbc_restarts_and_does_not_pad() {
    let input: Vec<u8> = (0..=255).chain(0..32).collect();
    let mut encrypted = input.clone();
    encrypt(&mut encrypted);
    assert_eq!(encrypted.len(), 288);
    assert_eq!(decrypt(&encrypted), input);
    let mut first = input[..32].to_vec();
    encrypt(&mut first);
    assert_eq!(first, encrypted[..32]);
}
