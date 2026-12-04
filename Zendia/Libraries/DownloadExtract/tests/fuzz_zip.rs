// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! A mutation fuzzer for the ZIP parser and reader that runs on stable Rust (the `cargo fuzz` target in `fuzz/`
//! needs nightly). It mutates valid ZIPs and checks that nothing panics: no overflow, no out-of-range index, no
//! unbounded allocation. Run it with `ZENDIA_FUZZ_SECS=600 cargo test -p zendia-download-extract --test fuzz_zip --
//! --ignored --nocapture`.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};
use zendia_download_extract::zip::build::{Item, zip};
use zendia_download_extract::zip::{Limits, parse_bytes, test};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        if n == 0 { 0 } else { (self.next() % n as u64) as usize }
    }
}

fn seeds() -> Vec<Vec<u8>> {
    let data: Vec<u8> = (0..5000u32).map(|i| (i * 7 % 253) as u8).collect();
    let mut locked = Item::file("locked.txt", b"secret text secret text");
    locked.password = Some("pw");
    vec![
        zip(&[Item::file("a.txt", b"hello"), Item::file("dir/b.bin", &data)], false),
        zip(&[Item::file("a.txt", b"hello"), Item::file("dir/b.bin", &data)], true),
        zip(
            &[
                Item {
                    deflate: false,
                    ..Item::file("stored", &data[..300])
                },
                locked,
            ],
            false,
        ),
        zip(&[], false),
    ]
}

fn mutate(rng: &mut Rng, input: &[u8]) -> Vec<u8> {
    let mut m = input.to_vec();
    let rounds = 1 + rng.below(4);
    for _ in 0..rounds {
        if m.is_empty() {
            m.push(rng.next() as u8);
            continue;
        }
        let at = rng.below(m.len());
        match rng.below(7) {
            0 => m[at] ^= 1 << rng.below(8),
            1 => m[at] = [0x00, 0xFF, 0x7F, 0x80][rng.below(4)],
            2 => {
                let v: u32 = [
                    0,
                    1,
                    0xFFFF,
                    0xFFFF_FFFF,
                    m.len() as u32,
                    (m.len() as u32).wrapping_sub(1),
                ][rng.below(6)];
                let b = v.to_le_bytes();
                let n = if rng.below(2) == 0 { 2 } else { 4 };
                for (k, byte) in b.iter().take(n).enumerate() {
                    if at + k < m.len() {
                        m[at + k] = *byte;
                    }
                }
            }
            3 => m.truncate(at),
            4 => {
                let len = rng.below(64).min(m.len() - at);
                let chunk = m[at..at + len].to_vec();
                let to = rng.below(m.len());
                m.splice(to..to, chunk);
            }
            5 => {
                let n = rng.below(16);
                let to = rng.below(m.len());
                let junk: Vec<u8> = (0..n).map(|_| rng.next() as u8).collect();
                m.splice(to..to, junk);
            }
            _ => {
                let len = rng.below(32).min(m.len() - at);
                m.drain(at..at + len);
            }
        }
    }
    m
}

#[test]
#[ignore = "long-running; run on purpose"]
fn the_zip_parser_survives_mutated_input() {
    let secs: u64 = std::env::var("ZENDIA_FUZZ_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(600);
    let limits = Limits {
        max_entries: 10_000,
        max_directory_bytes: 1 << 20,
        max_name_bytes: 4096,
    };
    let dir = std::env::temp_dir().join(format!("zendia-fuzz-zip-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("case.zip");
    let seeds = seeds();
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ u64::from(std::process::id()));
    let deadline = Instant::now() + Duration::from_secs(secs);
    let (mut cases, mut parsed, mut read_through) = (0u64, 0u64, 0u64);
    let cancel = AtomicBool::new(false);
    while Instant::now() < deadline {
        let seed = &seeds[rng.below(seeds.len())];
        let input = mutate(&mut rng, seed);
        cases += 1;
        let result = catch_unwind(AssertUnwindSafe(|| parse_bytes(&input, &limits)));
        let ok = match result {
            Ok(r) => r.is_ok(),
            Err(_) => {
                let saved = dir.join(format!("crash-{cases}.zip"));
                std::fs::write(&saved, &input).unwrap();
                panic!("the parser panicked; input saved to {}", saved.display());
            }
        };
        if ok {
            parsed += 1;
            // Every so often, read the entries through as well (inflate, decrypt, CRC, sizes).
            if parsed % 64 == 0 {
                std::fs::write(&file, &input).unwrap();
                let r = catch_unwind(AssertUnwindSafe(|| test(&file, &["pw".to_string()], &cancel)));
                if r.is_err() {
                    let saved = dir.join(format!("crash-read-{cases}.zip"));
                    std::fs::write(&saved, &input).unwrap();
                    panic!("the reader panicked; input saved to {}", saved.display());
                }
                read_through += 1;
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    eprintln!("fuzz: {cases} cases, {parsed} parsed, {read_through} read through, no panic");
}

/// Inputs the fuzzer found that once made the parser or reader panic.
#[test]
fn saved_fuzz_cases_do_not_panic() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fuzz_cases");
    let cancel = AtomicBool::new(false);
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let bytes = std::fs::read(&path).unwrap();
        let _ = parse_bytes(&bytes, &Limits::default());
        let _ = test(&path, &[], &cancel);
    }
}
