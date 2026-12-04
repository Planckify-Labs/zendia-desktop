// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

#![no_main]

use libfuzzer_sys::fuzz_target;
use zendia_download_extract::zip::{Limits, parse_bytes};

fuzz_target!(|data: &[u8]| {
    let limits = Limits {
        max_entries: 10_000,
        max_directory_bytes: 1 << 20,
        max_name_bytes: 4096,
    };
    let _ = parse_bytes(data, &limits);
});
