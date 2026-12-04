// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! `cargo run -p zendia-site-security --example probe -- example.com`: prints what Page Info would show.

fn main() {
    let host = std::env::args().nth(1).unwrap_or_else(|| "example.com".to_string());
    match zendia_site_security::details(&host, 443).as_ref() {
        Ok(details) => {
            println!(
                "{} ({}, {} bit keys)",
                details.protocol, details.cipher_suite, details.key_bits
            );
            println!("verified: {} {:?}", details.verified, details.verify_error);
            println!("verified by: {:?}", details.verifier());
            println!("ct: {}", details.certificate_transparency);
            if let Some(leaf) = details.leaf() {
                println!(
                    "leaf: {:?} / {} / {}",
                    leaf.subject, leaf.public_key_algorithm, leaf.public_key_bits
                );
                println!("signature: {} serial {}", leaf.signature_algorithm, leaf.serial_number);
            }
        }
        Err(error) => println!("error: {error}"),
    }
}
