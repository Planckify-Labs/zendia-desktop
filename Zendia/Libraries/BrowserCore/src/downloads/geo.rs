// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The country of a server's address, from DB-IP's free country table (CC BY 4.0, attribution in
//! `Base/res/geo/README.md` and Settings).
//!
//! Format of `dbip-country-lite.bin`: `ZGEO1`, a country count `n` (one byte) and `n` two-letter codes; then the IPv4
//! ranges (a varint count, then per range the varint gap from the previous range's start and a country index) and the
//! IPv6 ranges (a varint count, then per range the varint gap of the upper 64 bits, the varint lower 64 bits, and a
//! country index). A range runs to the next one's start; `--` and `ZZ` mean unknown.

use std::net::IpAddr;
use std::sync::OnceLock;

static DATA: &[u8] = include_bytes!("../../../../Base/res/geo/dbip-country-lite.bin");

struct Table {
    countries: Vec<[u8; 2]>,
    v4_starts: Vec<u32>,
    v4_country: Vec<u8>,
    v6_starts: Vec<u128>,
    v6_country: Vec<u8>,
}

fn varint(data: &[u8], at: &mut usize) -> Option<u64> {
    let mut value = 0u64;
    let mut shift = 0;
    loop {
        let byte = *data.get(*at)?;
        *at += 1;
        value |= u64::from(byte & 0x7f).checked_shl(shift)?;
        if byte & 0x80 == 0 {
            return Some(value);
        }
        shift += 7;
        if shift > 63 {
            return None;
        }
    }
}

fn parse(data: &[u8]) -> Option<Table> {
    if !data.starts_with(b"ZGEO1") {
        return None;
    }
    let mut at = 5;
    let n = *data.get(at)? as usize;
    at += 1;
    let countries = (0..n)
        .map(|i| Some([*data.get(at + 2 * i)?, *data.get(at + 2 * i + 1)?]))
        .collect::<Option<Vec<_>>>()?;
    at += 2 * n;
    let count4 = varint(data, &mut at)? as usize;
    let mut v4_starts = Vec::with_capacity(count4);
    let mut v4_country = Vec::with_capacity(count4);
    let mut prev = 0u64;
    for _ in 0..count4 {
        prev += varint(data, &mut at)?;
        v4_starts.push(u32::try_from(prev).ok()?);
        v4_country.push(*data.get(at)?);
        at += 1;
    }
    let count6 = varint(data, &mut at)? as usize;
    let mut v6_starts = Vec::with_capacity(count6);
    let mut v6_country = Vec::with_capacity(count6);
    let mut prev_hi = 0u64;
    for _ in 0..count6 {
        prev_hi += varint(data, &mut at)?;
        let lo = varint(data, &mut at)?;
        v6_starts.push((u128::from(prev_hi) << 64) | u128::from(lo));
        v6_country.push(*data.get(at)?);
        at += 1;
    }
    Some(Table {
        countries,
        v4_starts,
        v4_country,
        v6_starts,
        v6_country,
    })
}

fn table() -> Option<&'static Table> {
    static TABLE: OnceLock<Option<Table>> = OnceLock::new();
    TABLE.get_or_init(|| parse(DATA)).as_ref()
}

fn lookup<T: Ord + Copy>(starts: &[T], countries: &[u8], key: T) -> Option<u8> {
    let index = starts.partition_point(|s| *s <= key).checked_sub(1)?;
    countries.get(index).copied()
}

/// The two-letter country code of an address (`US`, `DE`), or `None` for private, reserved and unknown addresses.
pub fn country_of(address: &str) -> Option<String> {
    let ip: IpAddr = address
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse()
        .ok()?;
    let table = table()?;
    let index = match ip {
        IpAddr::V4(v4) => lookup(&table.v4_starts, &table.v4_country, u32::from(v4))?,
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => lookup(&table.v4_starts, &table.v4_country, u32::from(v4))?,
            None => lookup(&table.v6_starts, &table.v6_country, u128::from(v6))?,
        },
    };
    let code = table.countries.get(index as usize)?;
    let code = std::str::from_utf8(code).ok()?;
    (code != "--" && code != "ZZ").then(|| code.to_string())
}

/// The country's name in English, for tooltips.
pub fn country_name(code: &str) -> String {
    match code {
        "US" => "United States",
        "GB" => "United Kingdom",
        "DE" => "Germany",
        "FR" => "France",
        "NL" => "Netherlands",
        "JP" => "Japan",
        "CN" => "China",
        "CA" => "Canada",
        "AU" => "Australia",
        "SE" => "Sweden",
        "FI" => "Finland",
        "SG" => "Singapore",
        "IN" => "India",
        "BR" => "Brazil",
        "RU" => "Russia",
        "ID" => "Indonesia",
        "IE" => "Ireland",
        "CH" => "Switzerland",
        "KR" => "South Korea",
        "HK" => "Hong Kong",
        other => other,
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn well_known_addresses_and_private_ones() {
        // DB-IP's own first rows: 1.0.0.0/24 is Australia, 1.0.1.0–1.0.3.255 China.
        assert_eq!(country_of("1.0.0.7").as_deref(), Some("AU"));
        assert_eq!(country_of("1.0.2.1").as_deref(), Some("CN"));
        assert_eq!(country_of("::ffff:1.0.0.7").as_deref(), Some("AU"));
        assert!(country_of("8.8.8.8").is_some());
        assert!(country_of("2001:4860:4860::8888").is_some(), "an IPv6 address");
        assert_eq!(country_of("192.168.1.1"), None);
        assert_eq!(country_of("127.0.0.1"), None);
        assert_eq!(country_of("not an ip"), None);
    }
}
