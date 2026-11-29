// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! AES-256 from the FIPS-197 byte operations; used only for CTB metadata.
//! Computing the substitution table here avoids another dependency for two
//! tiny, fixed-size CBC messages. This is not a general cryptography API.

const KEY: [u8; 32] = [
    0xd0, 0x5b, 0x8e, 0x33, 0x71, 0xde, 0x3d, 0x1a, 0xe5, 0x4f, 0x22, 0xdd, 0xdf, 0x5b, 0xfd, 0x94,
    0xab, 0x5d, 0x64, 0x3a, 0x9d, 0x7e, 0xbf, 0xaf, 0x42, 0x03, 0xf3, 0x10, 0xd8, 0x52, 0x2a, 0xea,
];
const IV: [u8; 16] = [15, 1, 10, 5, 5, 11, 6, 7, 8, 6, 10, 12, 12, 13, 9, 15];

fn multiply(mut a: u8, mut b: u8) -> u8 {
    let mut product = 0;
    for _ in 0..8 {
        if b & 1 != 0 {
            product ^= a;
        }
        a = (a << 1) ^ if a & 128 != 0 { 0x1b } else { 0 };
        b >>= 1;
    }
    product
}

fn substitution() -> [u8; 256] {
    std::array::from_fn(|n| {
        let x = n as u8;
        let mut inverse = 1;
        // x^254 is the multiplicative inverse, with zero mapping to zero.
        let mut power = x;
        let mut exponent = 254;
        while exponent != 0 {
            if exponent & 1 != 0 {
                inverse = multiply(inverse, power);
            }
            power = multiply(power, power);
            exponent >>= 1;
        }
        inverse
            ^ inverse.rotate_left(1)
            ^ inverse.rotate_left(2)
            ^ inverse.rotate_left(3)
            ^ inverse.rotate_left(4)
            ^ 0x63
    })
}

struct Aes256 {
    keys: [u8; 240],
    sbox: [u8; 256],
}

impl Aes256 {
    fn new(key: &[u8; 32]) -> Self {
        let sbox = substitution();
        let mut keys = [0; 240];
        keys[..32].copy_from_slice(key);
        let mut rcon = 1;
        for word in 8..60 {
            let mut t: [u8; 4] = keys[(word - 1) * 4..word * 4].try_into().unwrap();
            if word % 8 == 0 {
                t.rotate_left(1);
                t = t.map(|b| sbox[b as usize]);
                t[0] ^= rcon;
                rcon = multiply(rcon, 2);
            } else if word % 8 == 4 {
                t = t.map(|b| sbox[b as usize]);
            }
            for j in 0..4 {
                keys[word * 4 + j] = keys[(word - 8) * 4 + j] ^ t[j];
            }
        }
        Self { keys, sbox }
    }

    fn encrypt(&self, block: &mut [u8; 16]) {
        for (b, k) in block.iter_mut().zip(&self.keys[..16]) {
            *b ^= k;
        }
        for round in 1..=14 {
            let old = block.map(|b| self.sbox[b as usize]);
            for column in 0..4 {
                for row in 0..4 {
                    block[column * 4 + row] = old[((column + row) % 4) * 4 + row];
                }
            }
            if round != 14 {
                for column in block.as_chunks_mut::<4>().0 {
                    let a = *column;
                    for j in 0..4 {
                        column[j] = multiply(a[j], 2)
                            ^ multiply(a[(j + 1) % 4], 3)
                            ^ a[(j + 2) % 4]
                            ^ a[(j + 3) % 4];
                    }
                }
            }
            for (b, k) in block
                .iter_mut()
                .zip(&self.keys[round * 16..(round + 1) * 16])
            {
                *b ^= k;
            }
        }
    }
}

/// Each CTB message restarts CBC, rather than carrying the settings' final IV
/// into the signature. Both messages already contain whole blocks.
pub(super) fn encrypt(bytes: &mut [u8]) {
    assert_eq!(bytes.len() % 16, 0);
    let aes = Aes256::new(&KEY);
    let mut previous = IV;
    for block in bytes.as_chunks_mut::<16>().0 {
        for (b, p) in block.iter_mut().zip(previous) {
            *b ^= p;
        }
        aes.encrypt(block);
        previous = *block;
    }
}

#[cfg(test)]
#[path = "tests_ctb_fips.rs"]
pub(super) mod tests;
