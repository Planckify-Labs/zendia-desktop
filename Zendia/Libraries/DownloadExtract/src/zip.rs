// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! ZIP files, written from the published format description (PKWARE APPNOTE).
//!
//! The parsing functions work on byte slices so that a ZIP on a server can be read from a few ranged requests (the
//! engine's remote ZIP) as well as from a file. They are bounded: the number of entries, the size of the central
//! directory and the length of names have limits, and entries whose data would overlap are refused (one way to make
//! a small file expand into a huge one).

use crate::names::safe_relative;
use crate::writer::SafeWriter;
use crate::{ExtractError, ExtractReport, Progress};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::AtomicBool;

const EOCD_SIG: u32 = 0x0605_4b50;
const ZIP64_LOCATOR_SIG: u32 = 0x0706_4b50;
const ZIP64_EOCD_SIG: u32 = 0x0606_4b50;
const CENTRAL_SIG: u32 = 0x0201_4b50;
const LOCAL_SIG: u32 = 0x0403_4b50;
/// The end record (22 bytes), its longest comment and the ZIP64 locator before it (20 bytes).
pub const TAIL_LEN: u64 = 22 + 65_535 + 20;
/// The fixed part of a local header.
pub const LOCAL_HEADER_LEN: u64 = 30;
/// The length of a ZIP64 end record without its extensible data.
pub const ZIP64_END_LEN: u64 = 56;

/// Why a ZIP could not be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ZipError {
    /// No end record: not a ZIP, or cut short.
    NotZip,
    /// A record runs past the bytes there are.
    Truncated(&'static str),
    Malformed(String),
    /// More entries, names or directory than the limits allow.
    TooLarge(String),
    /// Two entries' data overlap.
    Overlap {
        first: String,
        second: String,
    },
    /// The ZIP is split over several disks; 7-Zip reads those.
    Spanned,
}

impl std::fmt::Display for ZipError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotZip => write!(f, "not a ZIP file (no end record)"),
            Self::Truncated(what) => write!(f, "the ZIP is cut short ({what})"),
            Self::Malformed(why) => write!(f, "the ZIP is malformed: {why}"),
            Self::TooLarge(why) => write!(f, "the ZIP is too large to read: {why}"),
            Self::Overlap { first, second } => write!(f, "the entries {first} and {second} overlap"),
            Self::Spanned => write!(f, "the ZIP is split over several disks"),
        }
    }
}

/// Limits for reading a ZIP.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_entries: u64,
    pub max_directory_bytes: u64,
    pub max_name_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_entries: 1_000_000,
            max_directory_bytes: 256 * 1024 * 1024,
            max_name_bytes: 4096,
        }
    }
}

/// The end of a ZIP: where its central directory is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndRecord {
    pub directory_offset: u64,
    pub directory_size: u64,
    pub entries: u64,
    /// Where the ZIP64 end record is, when the ZIP has one; read [`ZIP64_END_LEN`] bytes there and pass them to
    /// [`apply_zip64_end`].
    pub zip64_end_offset: Option<u64>,
}

/// One entry of the central directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub method: u16,
    pub flags: u16,
    pub crc32: u32,
    pub compressed_size: u64,
    pub size: u64,
    pub local_offset: u64,
    pub dos_time: u16,
    pub is_dir: bool,
    /// A symbolic link (stored with Unix attributes).
    pub is_link: bool,
}

impl Entry {
    pub fn encrypted(&self) -> bool {
        self.flags & 1 != 0
    }

    /// AES encryption (WinZip AE-1/AE-2), which only 7-Zip reads here.
    pub fn aes(&self) -> bool {
        self.method == 99
    }

    /// Methods read in process: stored and Deflate.
    pub fn method_supported(&self) -> bool {
        matches!(self.method, 0 | 8)
    }

    /// The smallest span the entry's local header and data take, from the central directory alone.
    fn min_span(&self) -> u64 {
        LOCAL_HEADER_LEN
            .saturating_add(self.name.len() as u64)
            .saturating_add(self.compressed_size)
    }
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(a)
}

/// Finds the end record in `tail`, the last bytes of a ZIP that is `file_len` long (at most [`TAIL_LEN`] are
/// needed).
pub fn find_end(tail: &[u8], file_len: u64) -> Result<EndRecord, ZipError> {
    if tail.len() < 22 {
        return Err(ZipError::NotZip);
    }
    let tail_start = file_len.saturating_sub(tail.len() as u64);
    // The record whose comment reaches exactly to the end is preferred; a ZIP with junk after it is accepted too.
    let mut found = None;
    for pos in (0..=tail.len() - 22).rev() {
        if u32_at(tail, pos) != EOCD_SIG {
            continue;
        }
        let comment = u16_at(tail, pos + 20) as usize;
        if pos + 22 + comment == tail.len() {
            found = Some(pos);
            break;
        }
        if found.is_none() && pos + 22 + comment <= tail.len() {
            found = Some(pos);
        }
    }
    let pos = found.ok_or(ZipError::NotZip)?;
    let r = &tail[pos..];
    let disk = u16_at(r, 4);
    let directory_disk = u16_at(r, 6);
    let mut end = EndRecord {
        entries: u64::from(u16_at(r, 10)),
        directory_size: u64::from(u32_at(r, 12)),
        directory_offset: u64::from(u32_at(r, 16)),
        zip64_end_offset: None,
    };
    if pos >= 20 && u32_at(tail, pos - 20) == ZIP64_LOCATOR_SIG {
        let l = &tail[pos - 20..pos];
        if u32_at(l, 16) > 1 {
            return Err(ZipError::Spanned);
        }
        let offset = u64_at(l, 8);
        if offset.saturating_add(ZIP64_END_LEN) > tail_start + pos as u64 - 20 {
            return Err(ZipError::Malformed("the ZIP64 end record is past the locator".into()));
        }
        end.zip64_end_offset = Some(offset);
    } else if disk != 0 || directory_disk != 0 {
        return Err(ZipError::Spanned);
    }
    if end.zip64_end_offset.is_none() {
        let end_at = tail_start + pos as u64;
        if end.directory_offset.saturating_add(end.directory_size) > end_at {
            return Err(ZipError::Malformed(
                "the central directory runs past the end record".into(),
            ));
        }
    }
    Ok(end)
}

/// Reads the ZIP64 end record (at least [`ZIP64_END_LEN`] bytes) into `end`.
pub fn apply_zip64_end(end: &mut EndRecord, record: &[u8]) -> Result<(), ZipError> {
    if record.len() < ZIP64_END_LEN as usize {
        return Err(ZipError::Truncated("ZIP64 end record"));
    }
    if u32_at(record, 0) != ZIP64_EOCD_SIG {
        return Err(ZipError::Malformed("no ZIP64 end record where the locator says".into()));
    }
    if u32_at(record, 16) != 0 || u32_at(record, 20) != 0 {
        return Err(ZipError::Spanned);
    }
    end.entries = u64_at(record, 32);
    end.directory_size = u64_at(record, 40);
    end.directory_offset = u64_at(record, 48);
    if let Some(at) = end.zip64_end_offset
        && end
            .directory_offset
            .checked_add(end.directory_size)
            .is_none_or(|e| e > at)
    {
        return Err(ZipError::Malformed(
            "the central directory runs past the ZIP64 end record".into(),
        ));
    }
    Ok(())
}

/// Parses the central directory (exactly `end.directory_size` bytes from `end.directory_offset`).
pub fn parse_directory(directory: &[u8], end: &EndRecord, limits: &Limits) -> Result<Vec<Entry>, ZipError> {
    if end.entries > limits.max_entries {
        return Err(ZipError::TooLarge(format!("{} entries", end.entries)));
    }
    if end.directory_size > limits.max_directory_bytes {
        return Err(ZipError::TooLarge(format!(
            "a central directory of {} bytes",
            end.directory_size
        )));
    }
    let mut entries = Vec::with_capacity(end.entries.min(65_536) as usize);
    let mut at = 0usize;
    while at < directory.len() {
        if directory.len() - at < 46 {
            return Err(ZipError::Truncated("central directory entry"));
        }
        let h = &directory[at..];
        if u32_at(h, 0) != CENTRAL_SIG {
            return Err(ZipError::Malformed(format!("bad central directory entry at byte {at}")));
        }
        let made_by = u16_at(h, 4);
        let flags = u16_at(h, 8);
        let method = u16_at(h, 10);
        let dos_time = u16_at(h, 12);
        let crc32 = u32_at(h, 16);
        let mut compressed_size = u64::from(u32_at(h, 20));
        let mut size = u64::from(u32_at(h, 24));
        let name_len = u16_at(h, 28) as usize;
        let extra_len = u16_at(h, 30) as usize;
        let comment_len = u16_at(h, 32) as usize;
        let disk = u16_at(h, 34);
        let external = u32_at(h, 38);
        let mut local_offset = u64::from(u32_at(h, 42));
        let total = 46 + name_len + extra_len + comment_len;
        if h.len() < total {
            return Err(ZipError::Truncated("central directory entry"));
        }
        if name_len > limits.max_name_bytes {
            return Err(ZipError::TooLarge(format!("a name of {name_len} bytes")));
        }
        let raw_name = &h[46..46 + name_len];
        let name = if flags & (1 << 11) != 0 {
            String::from_utf8_lossy(raw_name).into_owned()
        } else {
            decode_cp437(raw_name)
        };
        // ZIP64 sizes and offset, present only for the fields that are full.
        let mut extra = &h[46 + name_len..46 + name_len + extra_len];
        while extra.len() >= 4 {
            let id = u16_at(extra, 0);
            let len = (u16_at(extra, 2) as usize).min(extra.len() - 4);
            if id == 0x0001 {
                let mut field = &extra[4..4 + len];
                let mut take = |slot: &mut u64, full: bool| {
                    if full && field.len() >= 8 {
                        *slot = u64_at(field, 0);
                        field = &field[8..];
                    }
                };
                let (size_full, compressed_full, offset_full) = (
                    size == 0xFFFF_FFFF,
                    compressed_size == 0xFFFF_FFFF,
                    local_offset == 0xFFFF_FFFF,
                );
                take(&mut size, size_full);
                take(&mut compressed_size, compressed_full);
                take(&mut local_offset, offset_full);
            }
            extra = &extra[4 + len..];
        }
        if disk != 0 && disk != 0xFFFF {
            return Err(ZipError::Spanned);
        }
        let unix_mode = (made_by >> 8 == 3).then_some(external >> 16);
        let is_link = unix_mode.is_some_and(|m| m & 0o170_000 == 0o120_000);
        let is_dir =
            name.ends_with('/') || name.ends_with('\\') || unix_mode.is_some_and(|m| m & 0o170_000 == 0o040_000);
        entries.push(Entry {
            name,
            method,
            flags,
            crc32,
            compressed_size,
            size,
            local_offset,
            dos_time,
            is_dir,
            is_link,
        });
        if entries.len() as u64 > limits.max_entries {
            return Err(ZipError::TooLarge("too many entries".into()));
        }
        at += total;
    }
    if entries.len() as u64 != end.entries {
        return Err(ZipError::Malformed(format!(
            "the end record counts {} entries, the directory has {}",
            end.entries,
            entries.len()
        )));
    }
    check_layout(&entries, end.directory_offset)?;
    Ok(entries)
}

/// Reads the directory of a whole ZIP held in memory (tests and fuzzing), and each entry's local header.
pub fn parse_bytes(bytes: &[u8], limits: &Limits) -> Result<Vec<Entry>, ZipError> {
    let len = bytes.len() as u64;
    let tail = &bytes[bytes.len().saturating_sub(TAIL_LEN as usize)..];
    let mut end = find_end(tail, len)?;
    if let Some(at) = end.zip64_end_offset {
        let at = usize::try_from(at).map_err(|_| ZipError::Truncated("ZIP64 end record"))?;
        apply_zip64_end(
            &mut end,
            bytes.get(at..).ok_or(ZipError::Truncated("ZIP64 end record"))?,
        )?;
    }
    let start = usize::try_from(end.directory_offset).map_err(|_| ZipError::Truncated("central directory"))?;
    let stop = end
        .directory_offset
        .checked_add(end.directory_size)
        .and_then(|e| usize::try_from(e).ok())
        .ok_or(ZipError::Truncated("central directory"))?;
    let directory = bytes.get(start..stop).ok_or(ZipError::Truncated("central directory"))?;
    let entries = parse_directory(directory, &end, limits)?;
    for e in &entries {
        let at = usize::try_from(e.local_offset).map_err(|_| ZipError::Truncated("local header"))?;
        local_header_len(bytes.get(at..).ok_or(ZipError::Truncated("local header"))?)?;
    }
    Ok(entries)
}

/// Refuses entries whose data would overlap each other or the central directory.
pub fn check_layout(entries: &[Entry], directory_offset: u64) -> Result<(), ZipError> {
    let mut order: Vec<&Entry> = entries.iter().collect();
    order.sort_by_key(|e| e.local_offset);
    for pair in order.windows(2) {
        let end = pair[0].local_offset.saturating_add(pair[0].min_span());
        if end > pair[1].local_offset {
            return Err(ZipError::Overlap {
                first: pair[0].name.clone(),
                second: pair[1].name.clone(),
            });
        }
    }
    if let Some(last) = order.last()
        && last.local_offset.saturating_add(last.min_span()) > directory_offset
    {
        return Err(ZipError::Malformed(format!(
            "{} runs into the central directory",
            last.name
        )));
    }
    Ok(())
}

/// The length of the local header that starts `header` (at least [`LOCAL_HEADER_LEN`] bytes): the entry's data
/// follows it.
pub fn local_header_len(header: &[u8]) -> Result<u64, ZipError> {
    if header.len() < LOCAL_HEADER_LEN as usize {
        return Err(ZipError::Truncated("local header"));
    }
    if u32_at(header, 0) != LOCAL_SIG {
        return Err(ZipError::Malformed("no local header where the directory says".into()));
    }
    Ok(LOCAL_HEADER_LEN + u64::from(u16_at(header, 26)) + u64::from(u16_at(header, 28)))
}

/// The byte range of each entry in the file, header included, up to the next entry or the central directory. A
/// damaged entry's range is what a repair downloads again.
pub fn entry_ranges(entries: &[Entry], directory_offset: u64) -> Vec<(usize, std::ops::Range<u64>)> {
    let mut order: Vec<(usize, u64)> = entries.iter().enumerate().map(|(i, e)| (i, e.local_offset)).collect();
    order.sort_by_key(|(_, o)| *o);
    let mut out = Vec::with_capacity(order.len());
    for (k, (i, start)) in order.iter().enumerate() {
        let end = order.get(k + 1).map(|(_, o)| *o).unwrap_or(directory_offset);
        out.push((*i, *start..end));
    }
    out.sort_by_key(|(i, _)| *i);
    out
}

/// Code page 437, the names of ZIPs that do not say they use UTF-8.
fn decode_cp437(bytes: &[u8]) -> String {
    const HIGH: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}";
    let high: Vec<char> = HIGH.chars().collect();
    bytes
        .iter()
        .map(|&b| if b < 0x80 { b as char } else { high[(b - 0x80) as usize] })
        .collect()
}

// ----- Classic PKWARE encryption ("ZipCrypto") -----

fn crc_table() -> &'static [u32; 256] {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (n, slot) in t.iter_mut().enumerate() {
            let mut c = n as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
            *slot = c;
        }
        t
    })
}

#[derive(Clone)]
struct ZipCryptoKeys([u32; 3]);

impl ZipCryptoKeys {
    fn new(password: &[u8]) -> Self {
        let mut k = Self([0x1234_5678, 0x2345_6789, 0x3456_7890]);
        for &b in password {
            k.update(b);
        }
        k
    }

    fn update(&mut self, plain: u8) {
        let t = crc_table();
        let k = &mut self.0;
        k[0] = t[((k[0] ^ u32::from(plain)) & 0xFF) as usize] ^ (k[0] >> 8);
        k[1] = k[1].wrapping_add(k[0] & 0xFF).wrapping_mul(134_775_813).wrapping_add(1);
        k[2] = t[((k[2] ^ (k[1] >> 24)) & 0xFF) as usize] ^ (k[2] >> 8);
    }

    fn stream_byte(&self) -> u8 {
        let temp = (self.0[2] | 2) as u16;
        (temp.wrapping_mul(temp ^ 1) >> 8) as u8
    }

    fn decrypt(&mut self, c: u8) -> u8 {
        let p = c ^ self.stream_byte();
        self.update(p);
        p
    }

    fn encrypt(&mut self, p: u8) -> u8 {
        let c = p ^ self.stream_byte();
        self.update(p);
        c
    }
}

struct ZipCryptoReader<R> {
    inner: R,
    keys: ZipCryptoKeys,
}

impl<R: Read> Read for ZipCryptoReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        for b in &mut buf[..n] {
            *b = self.keys.decrypt(*b);
        }
        Ok(n)
    }
}

/// Checks the CRC-32 and the size of an entry as it is read, and stops one that grows past its stated size.
struct CheckedReader<R> {
    inner: R,
    hasher: crc32fast::Hasher,
    expected_crc: u32,
    expected_size: u64,
    seen: u64,
    encrypted: bool,
}

impl<R: Read> Read for CheckedReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.seen += n as u64;
        if self.seen > self.expected_size {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the entry is larger than the ZIP says",
            ));
        }
        self.hasher.update(&buf[..n]);
        if n == 0 && !buf.is_empty() {
            if self.seen != self.expected_size {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "the entry is shorter than the ZIP says",
                ));
            }
            let crc = std::mem::take(&mut self.hasher).finalize();
            if crc != self.expected_crc {
                let kind = if self.encrypted {
                    "wrong password"
                } else {
                    "CRC mismatch"
                };
                return Err(io::Error::new(io::ErrorKind::InvalidData, kind));
            }
        }
        Ok(n)
    }
}

/// A ZIP file on disk.
pub struct ZipFile {
    file: File,
    pub entries: Vec<Entry>,
    pub directory_offset: u64,
}

impl ZipFile {
    /// A ZIP whose directory was read elsewhere (a remote ZIP): `file` holds the entries' bytes at their offsets.
    pub fn from_parts(file: File, entries: Vec<Entry>, directory_offset: u64) -> Self {
        Self {
            file,
            entries,
            directory_offset,
        }
    }

    pub fn open(path: &Path, limits: &Limits) -> Result<Self, ExtractError> {
        let mut file = File::open(path).map_err(|e| ExtractError::io("open the archive", e))?;
        let len = file
            .metadata()
            .map_err(|e| ExtractError::io("open the archive", e))?
            .len();
        let tail_len = len.min(TAIL_LEN);
        let tail = read_at(&mut file, len - tail_len, tail_len as usize)?;
        let mut end = find_end(&tail, len).map_err(ExtractError::from)?;
        if let Some(at) = end.zip64_end_offset {
            let rec = read_at(&mut file, at, ZIP64_END_LEN as usize)?;
            apply_zip64_end(&mut end, &rec).map_err(ExtractError::from)?;
        }
        if end.directory_offset.saturating_add(end.directory_size) > len {
            return Err(ZipError::Truncated("central directory").into());
        }
        if end.directory_size > limits.max_directory_bytes {
            return Err(ZipError::TooLarge(format!("a central directory of {} bytes", end.directory_size)).into());
        }
        let directory = read_at(&mut file, end.directory_offset, end.directory_size as usize)?;
        let entries = parse_directory(&directory, &end, limits).map_err(ExtractError::from)?;
        Ok(Self {
            file,
            entries,
            directory_offset: end.directory_offset,
        })
    }

    /// A reader of entry `index`'s contents, checked against its CRC-32 and size.
    pub fn reader(&mut self, index: usize, password: Option<&[u8]>) -> Result<Box<dyn Read + '_>, ExtractError> {
        let entry = self.entries[index].clone();
        if entry.aes() || !entry.method_supported() {
            return Err(ExtractError::Unsupported(format!(
                "{} uses compression method {}",
                entry.name, entry.method
            )));
        }
        let header = read_at(&mut self.file, entry.local_offset, LOCAL_HEADER_LEN as usize)?;
        let data_at = entry
            .local_offset
            .checked_add(local_header_len(&header).map_err(ExtractError::from)?)
            .ok_or(ExtractError::Damaged("an entry's offset is out of range".into()))?;
        self.file
            .seek(SeekFrom::Start(data_at))
            .map_err(|e| ExtractError::io("read the archive", e))?;
        let raw = (&mut self.file).take(entry.compressed_size);
        let decrypted: Box<dyn Read + '_> = if entry.encrypted() {
            let password = password.ok_or(ExtractError::NeedPassword)?;
            let mut r = ZipCryptoReader {
                inner: raw,
                keys: ZipCryptoKeys::new(password),
            };
            let mut head = [0u8; 12];
            r.read_exact(&mut head).map_err(ExtractError::from_read)?;
            // Bit 3: sizes and CRC come after the data, so the check byte is the time's high byte.
            let check = if entry.flags & 8 != 0 {
                (entry.dos_time >> 8) as u8
            } else {
                (entry.crc32 >> 24) as u8
            };
            if head[11] != check {
                return Err(ExtractError::WrongPassword);
            }
            Box::new(r)
        } else {
            Box::new(raw)
        };
        let inflated: Box<dyn Read + '_> = match entry.method {
            8 => Box::new(flate2::read::DeflateDecoder::new(decrypted)),
            _ => decrypted,
        };
        Ok(Box::new(CheckedReader {
            inner: inflated,
            hasher: crc32fast::Hasher::new(),
            expected_crc: entry.crc32,
            expected_size: entry.size,
            seen: 0,
            encrypted: entry.encrypted(),
        }))
    }

    /// Whether any entry needs something only 7-Zip reads (AES, other methods).
    pub fn needs_7zip(&self) -> bool {
        self.entries
            .iter()
            .any(|e| !e.is_dir && (e.aes() || !e.method_supported()))
    }

    pub fn any_encrypted(&self) -> bool {
        self.entries.iter().any(|e| e.encrypted())
    }

    /// Finds the first of `passwords` that opens the first encrypted entry, reading the entry through to check its
    /// CRC (the 12-byte check alone lets one wrong password in 256 through).
    pub fn find_password(&mut self, passwords: &[String]) -> Result<Option<String>, ExtractError> {
        let all: Vec<usize> = (0..self.entries.len()).collect();
        self.find_password_among(passwords, &all)
    }

    /// Like [`Self::find_password`], trying it on the first encrypted entry among `indexes`.
    pub fn find_password_among(
        &mut self,
        passwords: &[String],
        indexes: &[usize],
    ) -> Result<Option<String>, ExtractError> {
        let Some(index) = indexes
            .iter()
            .copied()
            .find(|&i| self.entries.get(i).is_some_and(|e| e.encrypted() && !e.is_dir))
        else {
            return Ok(None);
        };
        for p in passwords {
            let ok = match self.reader(index, Some(p.as_bytes())) {
                Ok(mut r) => io::copy(&mut r, &mut io::sink()).is_ok(),
                Err(ExtractError::WrongPassword) => false,
                Err(e) => return Err(e),
            };
            if ok {
                return Ok(Some(p.clone()));
            }
        }
        Err(if passwords.is_empty() {
            ExtractError::NeedPassword
        } else {
            ExtractError::WrongPassword
        })
    }
}

fn read_at(file: &mut File, at: u64, len: usize) -> Result<Vec<u8>, ExtractError> {
    let mut buf = vec![0u8; len];
    file.seek(SeekFrom::Start(at))
        .and_then(|_| file.read_exact(&mut buf))
        .map_err(|e| ExtractError::io("read the archive", e))?;
    Ok(buf)
}

/// Extracts a ZIP through `writer`.
pub fn extract(
    path: &Path,
    writer: &mut SafeWriter,
    passwords: &[String],
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<ExtractReport, ExtractError> {
    let mut zip = ZipFile::open(path, &Limits::default())?;
    let all: Vec<usize> = (0..zip.entries.len()).collect();
    extract_entries(&mut zip, &all, writer, passwords, cancel, progress)
}

/// Extracts the entries at `indexes` through `writer`.
pub fn extract_entries(
    zip: &mut ZipFile,
    indexes: &[usize],
    writer: &mut SafeWriter,
    passwords: &[String],
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<ExtractReport, ExtractError> {
    if indexes
        .iter()
        .filter_map(|&i| zip.entries.get(i))
        .any(|e| !e.is_dir && (e.aes() || !e.method_supported()))
    {
        return Err(ExtractError::Unsupported(
            "the ZIP uses AES or a method other than Deflate".into(),
        ));
    }
    let password = if indexes
        .iter()
        .filter_map(|&i| zip.entries.get(i))
        .any(|e| e.encrypted())
    {
        zip.find_password_among(passwords, indexes)?
    } else {
        None
    };
    let total: u64 = indexes.iter().filter_map(|&i| zip.entries.get(i)).map(|e| e.size).sum();
    let mut done = 0u64;
    let mut files = 0u64;
    for &i in indexes {
        if i >= zip.entries.len() {
            continue;
        }
        let entry = zip.entries[i].clone();
        let rel = safe_relative(&entry.name)?;
        if rel.as_os_str().is_empty() {
            continue;
        }
        if entry.is_link {
            writer.skip_link(&entry.name);
            continue;
        }
        if entry.is_dir {
            writer.create_dir(&rel)?;
            continue;
        }
        let pw = if entry.encrypted() {
            password.as_deref().map(str::as_bytes)
        } else {
            None
        };
        let mut reader = zip.reader(i, pw)?;
        let name = entry.name.clone();
        writer
            .write_file(&rel, &mut reader, cancel, &mut |n| {
                done += n;
                progress(Progress {
                    done_bytes: done,
                    total_bytes: Some(total),
                    current: name.clone(),
                });
            })
            .map_err(|e| match e {
                ExtractError::Damaged(why) if why.contains("wrong password") => ExtractError::WrongPassword,
                ExtractError::Damaged(why) => ExtractError::Damaged(format!("{}: {why}", entry.name)),
                other => other,
            })?;
        files += 1;
    }
    Ok(ExtractReport {
        files,
        bytes: done,
        password,
        ..ExtractReport::default()
    })
}

/// An entry that failed its test, with the bytes of the file it occupies.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DamagedEntry {
    pub name: String,
    pub reason: String,
    pub start: u64,
    pub end: u64,
}

/// Reads every entry through and lists those whose data does not check out.
pub fn test(path: &Path, passwords: &[String], cancel: &AtomicBool) -> Result<Vec<DamagedEntry>, ExtractError> {
    let mut zip = ZipFile::open(path, &Limits::default())?;
    if zip.needs_7zip() {
        return Err(ExtractError::Unsupported(
            "the ZIP uses AES or a method other than Deflate".into(),
        ));
    }
    let password = if zip.any_encrypted() {
        zip.find_password(passwords)?
    } else {
        None
    };
    let ranges = entry_ranges(&zip.entries, zip.directory_offset);
    let mut damaged = Vec::new();
    for (i, range) in ranges {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(ExtractError::Cancelled);
        }
        let entry = zip.entries[i].clone();
        if entry.is_dir || entry.is_link {
            continue;
        }
        let pw = if entry.encrypted() {
            password.as_deref().map(str::as_bytes)
        } else {
            None
        };
        let result = zip
            .reader(i, pw)
            .and_then(|mut r| io::copy(&mut r, &mut io::sink()).map_err(ExtractError::from_read));
        if let Err(e) = result {
            damaged.push(DamagedEntry {
                name: entry.name,
                reason: e.to_string(),
                start: range.start,
                end: range.end,
            });
        }
    }
    Ok(damaged)
}

/// Builds small ZIP files, for tests and the download lab.
pub mod build {
    use super::ZipCryptoKeys;
    use std::io::Write;

    /// One file to put in a ZIP.
    pub struct Item<'a> {
        pub name: &'a str,
        pub data: &'a [u8],
        pub deflate: bool,
        pub password: Option<&'a str>,
        /// Unix mode bits to store (for links and folders in tests).
        pub unix_mode: Option<u32>,
    }

    impl<'a> Item<'a> {
        pub fn file(name: &'a str, data: &'a [u8]) -> Self {
            Self {
                name,
                data,
                deflate: true,
                password: None,
                unix_mode: None,
            }
        }
    }

    /// The ZIP's bytes; with `zip64`, it gets ZIP64 records and full 32-bit fields even when it does not need them.
    pub fn zip(items: &[Item<'_>], zip64: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for item in items {
            let crc = crc32fast::hash(item.data);
            let mut body = if item.deflate {
                let mut e = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
                e.write_all(item.data).unwrap();
                e.finish().unwrap()
            } else {
                item.data.to_vec()
            };
            let mut flags = 1u16 << 11;
            if let Some(pw) = item.password {
                flags |= 1;
                let mut keys = ZipCryptoKeys::new(pw.as_bytes());
                let mut head: Vec<u8> = (0..11u8).map(|i| i.wrapping_mul(37).wrapping_add(5)).collect();
                head.push((crc >> 24) as u8);
                let mut enc: Vec<u8> = head.iter().map(|&b| keys.encrypt(b)).collect();
                enc.extend(body.iter().map(|&b| keys.encrypt(b)));
                body = enc;
            }
            let method: u16 = if item.deflate { 8 } else { 0 };
            let offset = out.len() as u64;
            let (csize32, size32) = if zip64 {
                (0xFFFF_FFFFu32, 0xFFFF_FFFFu32)
            } else {
                (body.len() as u32, item.data.len() as u32)
            };
            let mut local_extra = Vec::new();
            if zip64 {
                local_extra.extend(1u16.to_le_bytes());
                local_extra.extend(16u16.to_le_bytes());
                local_extra.extend((item.data.len() as u64).to_le_bytes());
                local_extra.extend((body.len() as u64).to_le_bytes());
            }
            out.extend(0x0403_4b50u32.to_le_bytes());
            out.extend(45u16.to_le_bytes());
            out.extend(flags.to_le_bytes());
            out.extend(method.to_le_bytes());
            out.extend([0u8; 4]);
            out.extend(crc.to_le_bytes());
            out.extend(csize32.to_le_bytes());
            out.extend(size32.to_le_bytes());
            out.extend((item.name.len() as u16).to_le_bytes());
            out.extend((local_extra.len() as u16).to_le_bytes());
            out.extend(item.name.as_bytes());
            out.extend(&local_extra);
            out.extend(&body);

            let mut extra = Vec::new();
            if zip64 {
                extra.extend(1u16.to_le_bytes());
                extra.extend(24u16.to_le_bytes());
                extra.extend((item.data.len() as u64).to_le_bytes());
                extra.extend((body.len() as u64).to_le_bytes());
                extra.extend(offset.to_le_bytes());
            }
            let made_by: u16 = if item.unix_mode.is_some() { (3 << 8) | 45 } else { 45 };
            central.extend(0x0201_4b50u32.to_le_bytes());
            central.extend(made_by.to_le_bytes());
            central.extend(45u16.to_le_bytes());
            central.extend(flags.to_le_bytes());
            central.extend(method.to_le_bytes());
            central.extend([0u8; 4]);
            central.extend(crc.to_le_bytes());
            central.extend(csize32.to_le_bytes());
            central.extend(size32.to_le_bytes());
            central.extend((item.name.len() as u16).to_le_bytes());
            central.extend((extra.len() as u16).to_le_bytes());
            central.extend(0u16.to_le_bytes());
            central.extend(0u16.to_le_bytes());
            central.extend(0u16.to_le_bytes());
            central.extend((item.unix_mode.unwrap_or(0) << 16).to_le_bytes());
            central.extend((if zip64 { 0xFFFF_FFFF } else { offset as u32 }).to_le_bytes());
            central.extend(item.name.as_bytes());
            central.extend(&extra);
        }
        let directory_offset = out.len() as u64;
        out.extend(&central);
        let n = items.len() as u64;
        if zip64 {
            let end64 = out.len() as u64;
            out.extend(0x0606_4b50u32.to_le_bytes());
            out.extend(44u64.to_le_bytes());
            out.extend(45u16.to_le_bytes());
            out.extend(45u16.to_le_bytes());
            out.extend(0u32.to_le_bytes());
            out.extend(0u32.to_le_bytes());
            out.extend(n.to_le_bytes());
            out.extend(n.to_le_bytes());
            out.extend((central.len() as u64).to_le_bytes());
            out.extend(directory_offset.to_le_bytes());
            out.extend(0x0706_4b50u32.to_le_bytes());
            out.extend(0u32.to_le_bytes());
            out.extend(end64.to_le_bytes());
            out.extend(1u32.to_le_bytes());
        }
        out.extend(0x0605_4b50u32.to_le_bytes());
        out.extend([0u8; 4]);
        let n16 = if zip64 { 0xFFFF } else { n as u16 };
        out.extend(n16.to_le_bytes());
        out.extend(n16.to_le_bytes());
        out.extend((if zip64 { 0xFFFF_FFFF } else { central.len() as u32 }).to_le_bytes());
        out.extend((if zip64 { 0xFFFF_FFFF } else { directory_offset as u32 }).to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::build::{Item, zip};
    use super::*;
    use crate::test_dir::TestDir;

    fn parse(bytes: &[u8]) -> Result<Vec<Entry>, ZipError> {
        parse_bytes(bytes, &Limits::default())
    }

    #[test]
    fn plain_and_zip64_directories_read_the_same() {
        let items = [Item::file("a.txt", b"hello"), Item::file("dir/b.bin", &[7u8; 1000])];
        for zip64 in [false, true] {
            let entries = parse(&zip(&items, zip64)).unwrap();
            assert_eq!(entries.len(), 2);
            assert_eq!((entries[1].name.as_str(), entries[1].size), ("dir/b.bin", 1000));
            assert!(entries[1].compressed_size < 1000);
        }
    }

    #[test]
    fn overlapping_entries_are_refused() {
        let mut bytes = zip(&[Item::file("a", &[1u8; 100]), Item::file("b", &[2u8; 100])], false);
        // Point the second entry's local offset at the first.
        let cd = bytes.len() - 22 - (46 + 1) * 2;
        let second = cd + 46 + 1;
        bytes[second + 42..second + 46].copy_from_slice(&0u32.to_le_bytes());
        assert!(matches!(parse(&bytes), Err(ZipError::Overlap { .. })));
    }

    #[test]
    fn junk_and_cut_files_are_not_zips() {
        assert_eq!(
            parse(b"not a zip at all, just text that goes on for a while"),
            Err(ZipError::NotZip)
        );
        let bytes = zip(&[Item::file("a", b"x")], false);
        assert!(parse(&bytes[..bytes.len() - 5]).is_err());
    }

    #[test]
    fn extraction_checks_crc_and_refuses_hostile_names() {
        let dir = TestDir::new("zip-extract");
        let cancel = AtomicBool::new(false);
        let good = dir.path().join("good.zip");
        std::fs::write(
            &good,
            zip(
                &[
                    Item::file("top/a.txt", b"alpha"),
                    Item::file("top/b.txt", &[3u8; 70_000]),
                ],
                false,
            ),
        )
        .unwrap();
        let out = dir.path().join("out");
        let mut w = SafeWriter::new(&out, u64::MAX, 100).unwrap();
        let report = extract(&good, &mut w, &[], &cancel, &mut |_| {}).unwrap();
        w.finish().unwrap();
        assert_eq!(report.files, 2);
        assert_eq!(std::fs::read(out.join("top/a.txt")).unwrap(), b"alpha");

        let slip = dir.path().join("slip.zip");
        std::fs::write(&slip, zip(&[Item::file("../../evil.txt", b"x")], false)).unwrap();
        let mut w = SafeWriter::new(&out, u64::MAX, 100).unwrap();
        assert!(matches!(
            extract(&slip, &mut w, &[], &cancel, &mut |_| {}),
            Err(ExtractError::UnsafeEntry { .. })
        ));
        drop(w);
        assert!(!dir.path().join("evil.txt").exists());

        let link = dir.path().join("link.zip");
        let mut item = Item::file("pw", b"/etc/passwd");
        item.deflate = false;
        item.unix_mode = Some(0o120_777);
        std::fs::write(&link, zip(&[item], false)).unwrap();
        let mut w = SafeWriter::new(&out, u64::MAX, 100).unwrap();
        extract(&link, &mut w, &[], &cancel, &mut |_| {}).unwrap();
        assert_eq!(w.skipped_links(), ["pw"]);
        w.finish().unwrap();
        assert!(!out.join("pw").exists());
    }

    #[test]
    fn passwords_are_tried_in_order() {
        let dir = TestDir::new("zip-password");
        let cancel = AtomicBool::new(false);
        let mut item = Item::file(
            "secret.txt",
            b"the secret text, long enough to compress a little little little",
        );
        item.password = Some("hunter2");
        let path = dir.path().join("locked.zip");
        std::fs::write(&path, zip(&[item], false)).unwrap();
        let out = dir.path().join("out");
        let mut w = SafeWriter::new(&out, u64::MAX, 10).unwrap();
        assert!(matches!(
            extract(&path, &mut w, &[], &cancel, &mut |_| {}),
            Err(ExtractError::NeedPassword)
        ));
        assert!(matches!(
            extract(&path, &mut w, &["nope".into()], &cancel, &mut |_| {}),
            Err(ExtractError::WrongPassword)
        ));
        let report = extract(&path, &mut w, &["nope".into(), "hunter2".into()], &cancel, &mut |_| {}).unwrap();
        assert_eq!(report.password.as_deref(), Some("hunter2"));
        w.finish().unwrap();
        assert!(
            std::fs::read(out.join("secret.txt"))
                .unwrap()
                .starts_with(b"the secret")
        );
    }

    #[test]
    fn a_damaged_entry_is_reported_with_its_range() {
        let dir = TestDir::new("zip-test");
        let cancel = AtomicBool::new(false);
        let mut bytes = zip(
            &[
                Item::file("a.bin", &[1u8; 5000]),
                Item::file("b.bin", &[2u8; 5000]),
                Item::file("c.bin", b"c"),
            ],
            false,
        );
        let entries = parse(&bytes).unwrap();
        let b_start = entries[1].local_offset as usize;
        let b_data = b_start + 30 + "b.bin".len();
        bytes[b_data + 3] ^= 0xFF;
        let path = dir.path().join("hurt.zip");
        std::fs::write(&path, &bytes).unwrap();
        let damaged = test(&path, &[], &cancel).unwrap();
        assert_eq!(damaged.len(), 1);
        assert_eq!(damaged[0].name, "b.bin");
        assert_eq!(damaged[0].start, entries[1].local_offset);
        assert_eq!(damaged[0].end, entries[2].local_offset);
    }
}
