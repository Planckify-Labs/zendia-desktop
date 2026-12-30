/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#![allow(clippy::arithmetic_side_effects)]

use crate::coded_frame::CodedFrame;
use crate::decoder_error::{DecoderError, DecoderErrorCategory, DecoderErrorOr};
use crate::demuxer::{
    Demuxer, DemuxerSeekOptions, DemuxerSeekResult, DemuxerTrackControl, DemuxerTrackReader, ScanStateChangeHandler,
};
use crate::demuxer_scan_state::DemuxerScanState;
use crate::media_stream::ReadBlockedChangeHandler;
use crate::seek_mode::SeekMode;
use crate::track::Track;
use crate::track_type::TrackType;
use ak::time::{Duration, UnixDateTime};
use libcore_rust::event_loop_handle::EventLoopHandle;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration as StdDuration, Instant};

/// ISO/IEC 23001-7 Common Encryption scheme.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EncryptionScheme {
    #[default]
    Cenc,
    Cbcs,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Subsample {
    pub clear_bytes: u32,
    pub protected_bytes: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SampleEncryption {
    pub scheme: EncryptionScheme,
    pub key_id: [u8; 16],
    pub iv: Vec<u8>,
    pub subsamples: Vec<Subsample>,
    pub crypt_byte_block: u8,
    pub skip_byte_block: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecryptorStatus {
    Success,
    NoKey,
    Error,
}

#[derive(Clone, Debug)]
pub struct DecryptorResult {
    pub status: DecryptorStatus,
    pub data: Vec<u8>,
}

/// External content decryptor (such as the sandboxed Widevine CDM process) plugged into ContentDecryptionKeys.
pub trait ContentDecryptor: Send + Sync {
    fn decrypt(&self, encryption: &SampleEncryption, encrypted_data: &[u8], timestamp_us: i64) -> DecryptorResult;
}

// ============================================================================
// Pure-Rust AES-128 (FIPS 197) for Common Encryption (`cenc` CTR and `cbcs` CBC)
// ============================================================================

const AES_BLOCK_SIZE: usize = 16;

#[rustfmt::skip]
const SBOX: [u8; 256] = [
    0x63,0x7c,0x77,0x7b,0xf2,0x6b,0x6f,0xc5,0x30,0x01,0x67,0x2b,0xfe,0xd7,0xab,0x76,
    0xca,0x82,0xc9,0x7d,0xfa,0x59,0x47,0xf0,0xad,0xd4,0xa2,0xaf,0x9c,0xa4,0x72,0xc0,
    0xb7,0xfd,0x93,0x26,0x36,0x3f,0xf7,0xcc,0x34,0xa5,0xe5,0xf1,0x71,0xd8,0x31,0x15,
    0x04,0xc7,0x23,0xc3,0x18,0x96,0x05,0x9a,0x07,0x12,0x80,0xe2,0xeb,0x27,0xb2,0x75,
    0x09,0x83,0x2c,0x1a,0x1b,0x6e,0x5a,0xa0,0x52,0x3b,0xd6,0xb3,0x29,0xe3,0x2f,0x84,
    0x53,0xd1,0x00,0xed,0x20,0xfc,0xb1,0x5b,0x6a,0xcb,0xbe,0x39,0x4a,0x4c,0x58,0xcf,
    0xd0,0xef,0xaa,0xfb,0x43,0x4d,0x33,0x85,0x45,0xf9,0x02,0x7f,0x50,0x3c,0x9f,0xa8,
    0x51,0xa3,0x40,0x8f,0x92,0x9d,0x38,0xf5,0xbc,0xb6,0xda,0x21,0x10,0xff,0xf3,0xd2,
    0xcd,0x0c,0x13,0xec,0x5f,0x97,0x44,0x17,0xc4,0xa7,0x7e,0x3d,0x64,0x5d,0x19,0x73,
    0x60,0x81,0x4f,0xdc,0x22,0x2a,0x90,0x88,0x46,0xee,0xb8,0x14,0xde,0x5e,0x0b,0xdb,
    0xe0,0x32,0x3a,0x0a,0x49,0x06,0x24,0x5c,0xc2,0xd3,0xac,0x62,0x91,0x95,0xe4,0x79,
    0xe7,0xc8,0x37,0x6d,0x8d,0xd5,0x4e,0xa9,0x6c,0x56,0xf4,0xea,0x65,0x7a,0xae,0x08,
    0xba,0x78,0x25,0x2e,0x1c,0xa6,0xb4,0xc6,0xe8,0xdd,0x74,0x1f,0x4b,0xbd,0x8b,0x8a,
    0x70,0x3e,0xb5,0x66,0x48,0x03,0xf6,0x0e,0x61,0x35,0x57,0xb9,0x86,0xc1,0x1d,0x9e,
    0xe1,0xf8,0x98,0x11,0x69,0xd9,0x8e,0x94,0x9b,0x1e,0x87,0xe9,0xce,0x55,0x28,0xdf,
    0x8c,0xa1,0x89,0x0d,0xbf,0xe6,0x42,0x68,0x41,0x99,0x2d,0x0f,0xb0,0x54,0xbb,0x16,
];

#[rustfmt::skip]
const INV_SBOX: [u8; 256] = [
    0x52,0x09,0x6a,0xd5,0x30,0x36,0xa5,0x38,0xbf,0x40,0xa3,0x9e,0x81,0xf3,0xd7,0xfb,
    0x7c,0xe3,0x39,0x82,0x9b,0x2f,0xff,0x87,0x34,0x8e,0x43,0x44,0xc4,0xde,0xe9,0xcb,
    0x54,0x7b,0x94,0x32,0xa6,0xc2,0x23,0x3d,0xee,0x4c,0x95,0x0b,0x42,0xfa,0xc3,0x4e,
    0x08,0x2e,0xa1,0x66,0x28,0xd9,0x24,0xb2,0x76,0x5b,0xa2,0x49,0x6d,0x8b,0xd1,0x25,
    0x72,0xf8,0xf6,0x64,0x86,0x68,0x98,0x16,0xd4,0xa4,0x5c,0xcc,0x5d,0x65,0xb6,0x92,
    0x6c,0x70,0x48,0x50,0xfd,0xed,0xb9,0xda,0x5e,0x15,0x46,0x57,0xa7,0x8d,0x9d,0x84,
    0x90,0xd8,0xab,0x00,0x8c,0xbc,0xd3,0x0a,0xf7,0xe4,0x58,0x05,0xb8,0xb3,0x45,0x06,
    0xd0,0x2c,0x1e,0x8f,0xca,0x3f,0x0f,0x02,0xc1,0xaf,0xbd,0x03,0x01,0x13,0x8a,0x6b,
    0x3a,0x91,0x11,0x41,0x4f,0x67,0xdc,0xea,0x97,0xf2,0xcf,0xce,0xf0,0xb4,0xe6,0x73,
    0x96,0xac,0x74,0x22,0xe7,0xad,0x35,0x85,0xe2,0xf9,0x37,0xe8,0x1c,0x75,0xdf,0x6e,
    0x47,0xf1,0x1a,0x71,0x1d,0x29,0xc5,0x89,0x6f,0xb7,0x62,0x0e,0xaa,0x18,0xbe,0x1b,
    0xfc,0x56,0x3e,0x4b,0xc6,0xd2,0x79,0x20,0x9a,0xdb,0xc0,0xfe,0x78,0xcd,0x5a,0xf4,
    0x1f,0xdd,0xa8,0x33,0x88,0x07,0xc7,0x31,0xb1,0x12,0x10,0x59,0x27,0x80,0xec,0x5f,
    0x60,0x51,0x7f,0xa9,0x19,0xb5,0x4a,0x0d,0x2d,0xe5,0x7a,0x9f,0x93,0xc9,0x9c,0xef,
    0xa0,0xe0,0x3b,0x4d,0xae,0x2a,0xf5,0xb0,0xc8,0xeb,0xbb,0x3c,0x83,0x53,0x99,0x61,
    0x17,0x2b,0x04,0x7e,0xba,0x77,0xd6,0x26,0xe1,0x69,0x14,0x63,0x55,0x21,0x0c,0x7d,
];

const RCON: [u8; 10] = [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x1b, 0x36];

#[inline]
fn xtime(x: u8) -> u8 {
    (x << 1) ^ (if (x & 0x80) != 0 { 0x1b } else { 0 })
}

#[inline]
fn gmul(mut a: u8, mut b: u8) -> u8 {
    let mut p = 0u8;
    for _ in 0..8 {
        if (b & 1) != 0 {
            p ^= a;
        }
        a = xtime(a);
        b >>= 1;
    }
    p
}

struct Aes128 {
    round_keys: [[u8; 16]; 11],
}

impl Aes128 {
    fn new(key: &[u8; 16]) -> Self {
        let mut rk = [[0u8; 16]; 11];
        rk[0] = *key;
        for round in 1..=10 {
            let prev = rk[round - 1];
            let mut next = [0u8; 16];
            // RotWord + SubWord + Rcon on last 4 bytes of prev
            next[0] = prev[0] ^ SBOX[prev[13] as usize] ^ RCON[round - 1];
            next[1] = prev[1] ^ SBOX[prev[14] as usize];
            next[2] = prev[2] ^ SBOX[prev[15] as usize];
            next[3] = prev[3] ^ SBOX[prev[12] as usize];
            for i in 4..16 {
                next[i] = prev[i] ^ next[i - 4];
            }
            rk[round] = next;
        }
        Self { round_keys: rk }
    }

    fn encrypt_block(&self, block: &[u8; 16]) -> [u8; 16] {
        let mut s = *block;
        for i in 0..16 {
            s[i] ^= self.round_keys[0][i];
        }
        for round in 1..=10 {
            // SubBytes
            for b in &mut s {
                *b = SBOX[*b as usize];
            }
            // ShiftRows
            let t = s;
            s[1] = t[5];
            s[5] = t[9];
            s[9] = t[13];
            s[13] = t[1];
            s[2] = t[10];
            s[6] = t[14];
            s[10] = t[2];
            s[14] = t[6];
            s[3] = t[15];
            s[7] = t[3];
            s[11] = t[7];
            s[15] = t[11];
            // MixColumns (skipped on final round)
            if round < 10 {
                for col in 0..4 {
                    let i = col * 4;
                    let (a0, a1, a2, a3) = (s[i], s[i + 1], s[i + 2], s[i + 3]);
                    let x = a0 ^ a1 ^ a2 ^ a3;
                    s[i] = a0 ^ x ^ xtime(a0 ^ a1);
                    s[i + 1] = a1 ^ x ^ xtime(a1 ^ a2);
                    s[i + 2] = a2 ^ x ^ xtime(a2 ^ a3);
                    s[i + 3] = a3 ^ x ^ xtime(a3 ^ a0);
                }
            }
            // AddRoundKey
            for i in 0..16 {
                s[i] ^= self.round_keys[round][i];
            }
        }
        s
    }

    fn decrypt_block(&self, block: &[u8; 16]) -> [u8; 16] {
        let mut s = *block;
        for i in 0..16 {
            s[i] ^= self.round_keys[10][i];
        }
        for round in (0..10).rev() {
            // InvShiftRows
            let t = s;
            s[1] = t[13];
            s[5] = t[1];
            s[9] = t[5];
            s[13] = t[9];
            s[2] = t[10];
            s[6] = t[14];
            s[10] = t[2];
            s[14] = t[6];
            s[3] = t[7];
            s[7] = t[11];
            s[11] = t[15];
            s[15] = t[3];
            // InvSubBytes
            for b in &mut s {
                *b = INV_SBOX[*b as usize];
            }
            // AddRoundKey
            for i in 0..16 {
                s[i] ^= self.round_keys[round][i];
            }
            // InvMixColumns (skipped on round 0)
            if round > 0 {
                for col in 0..4 {
                    let i = col * 4;
                    let (a0, a1, a2, a3) = (s[i], s[i + 1], s[i + 2], s[i + 3]);
                    s[i] = gmul(a0, 14) ^ gmul(a1, 11) ^ gmul(a2, 13) ^ gmul(a3, 9);
                    s[i + 1] = gmul(a0, 9) ^ gmul(a1, 14) ^ gmul(a2, 11) ^ gmul(a3, 13);
                    s[i + 2] = gmul(a0, 13) ^ gmul(a1, 9) ^ gmul(a2, 14) ^ gmul(a3, 11);
                    s[i + 3] = gmul(a0, 11) ^ gmul(a1, 13) ^ gmul(a2, 9) ^ gmul(a3, 14);
                }
            }
        }
        s
    }
}

fn increment_be128(counter: &mut [u8; 16]) {
    for b in counter.iter_mut().rev() {
        let (next, overflow) = b.overflowing_add(1);
        *b = next;
        if !overflow {
            break;
        }
    }
}

fn for_each_protected_range(
    sample: &mut [u8],
    encryption: &SampleEncryption,
    mut callback: impl FnMut(&mut [u8]) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    if encryption.subsamples.is_empty() {
        return callback(sample);
    }
    let mut position = 0usize;
    for subsample in &encryption.subsamples {
        position = position
            .checked_add(subsample.clear_bytes as usize)
            .ok_or("Subsample offset overflow")?;
        let protected = subsample.protected_bytes as usize;
        if position > sample.len() || protected > sample.len() - position {
            return Err("The sample's subsamples extend past its end");
        }
        callback(&mut sample[position..position + protected])?;
        position += protected;
    }
    Ok(())
}

/// Decrypts a sample protected with Common Encryption in place using the 16-byte key.
pub fn decrypt_sample(sample: &mut [u8], key: &[u8], encryption: &SampleEncryption) -> Result<(), &'static str> {
    let key: &[u8; 16] = key.try_into().map_err(|_| "A content key is 16 bytes")?;
    if encryption.iv.len() != 8 && encryption.iv.len() != 16 {
        return Err("A sample IV is 8 or 16 bytes");
    }
    let mut iv = [0u8; 16];
    iv[..encryption.iv.len()].copy_from_slice(&encryption.iv);

    let aes = Aes128::new(key);

    match encryption.scheme {
        EncryptionScheme::Cenc => {
            // ISO/IEC 23001-7, 10.1: AES-CTR, with one keystream running through every protected range of the sample.
            let mut counter = iv;
            let mut keystream = [0u8; 16];
            let mut ks_offset = AES_BLOCK_SIZE;
            for_each_protected_range(sample, encryption, |range| {
                for byte in range.iter_mut() {
                    if ks_offset == AES_BLOCK_SIZE {
                        keystream = aes.encrypt_block(&counter);
                        increment_be128(&mut counter);
                        ks_offset = 0;
                    }
                    *byte ^= keystream[ks_offset];
                    ks_offset += 1;
                }
                Ok(())
            })
        }
        EncryptionScheme::Cbcs => {
            // ISO/IEC 23001-7, 10.4: AES-CBC, restarting with the IV in every protected range, with pattern encryption.
            for_each_protected_range(sample, encryption, |range| {
                let mut chain = iv;
                let blocks = range.len() / AES_BLOCK_SIZE;
                let mut decrypt_blocks = |start_block: usize, count: usize| {
                    for b in start_block..start_block + count {
                        let off = b * AES_BLOCK_SIZE;
                        let mut ct = [0u8; 16];
                        ct.copy_from_slice(&range[off..off + AES_BLOCK_SIZE]);
                        let pt = aes.decrypt_block(&ct);
                        for i in 0..16 {
                            range[off + i] = pt[i] ^ chain[i];
                        }
                        chain = ct;
                    }
                };
                if encryption.crypt_byte_block == 0 && encryption.skip_byte_block == 0 {
                    decrypt_blocks(0, blocks);
                } else {
                    let pattern = (encryption.crypt_byte_block as usize) + (encryption.skip_byte_block as usize);
                    let mut block = 0;
                    while block < blocks {
                        let encrypted_blocks = (encryption.crypt_byte_block as usize).min(blocks - block);
                        decrypt_blocks(block, encrypted_blocks);
                        block += pattern;
                    }
                }
                Ok(())
            })
        }
    }
}

type InitDataHandler = Box<dyn Fn(String, Vec<u8>) + Send + Sync>;
type WaitingForKeyHandler = Box<dyn Fn() + Send + Sync>;

struct KeysState {
    keys: HashMap<Vec<u8>, Vec<u8>>,
    external_decryptor: Option<Arc<dyn ContentDecryptor>>,
    key_generation: u64,
    detached: bool,
    on_initialization_data: Option<InitDataHandler>,
    on_waiting_for_key: Option<WaitingForKeyHandler>,
}

/// The content keys a media element's MediaKeys hold (Encrypted Media Extensions), by key id, for the threads that
/// decode its media.
pub struct ContentDecryptionKeys {
    state: Mutex<KeysState>,
    condvar: Condvar,
}

impl Default for ContentDecryptionKeys {
    fn default() -> Self {
        Self::new()
    }
}

impl ContentDecryptionKeys {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(KeysState {
                keys: HashMap::new(),
                external_decryptor: None,
                key_generation: 0,
                detached: false,
                on_initialization_data: None,
                on_waiting_for_key: None,
            }),
            condvar: Condvar::new(),
        }
    }

    pub fn set_on_initialization_data(&self, handler: Option<InitDataHandler>) {
        self.state.lock().unwrap().on_initialization_data = handler;
    }

    pub fn set_on_waiting_for_key(&self, handler: Option<WaitingForKeyHandler>) {
        self.state.lock().unwrap().on_waiting_for_key = handler;
    }

    pub fn report_initialization_data(&self, init_data_type: String, data: Vec<u8>) {
        let state = self.state.lock().unwrap();
        if let Some(handler) = &state.on_initialization_data {
            handler(init_data_type, data);
        }
    }

    pub fn report_waiting_for_key(&self) {
        let state = self.state.lock().unwrap();
        if let Some(handler) = &state.on_waiting_for_key {
            handler();
        }
    }

    pub fn set_key(&self, key_id: Vec<u8>, key: Vec<u8>) -> bool {
        const MAX_CENC_KEYS: usize = 256;
        const MAX_KEY_ID_BYTES: usize = 64;
        const AES128_KEY_BYTES: usize = 16;
        if key_id.is_empty() || key_id.len() > MAX_KEY_ID_BYTES || key.len() != AES128_KEY_BYTES {
            return false;
        }
        let mut state = self.state.lock().unwrap();
        if state.keys.len() >= MAX_CENC_KEYS && !state.keys.contains_key(&key_id) {
            return false;
        }
        state.keys.insert(key_id, key);
        state.key_generation += 1;
        self.condvar.notify_all();
        true
    }

    pub fn remove_key(&self, key_id: &[u8]) {
        let mut state = self.state.lock().unwrap();
        state.keys.remove(key_id);
    }

    pub fn key_for(&self, key_id: &[u8]) -> Option<Vec<u8>> {
        self.state.lock().unwrap().keys.get(key_id).cloned()
    }

    pub fn set_external_decryptor(&self, decryptor: Option<Arc<dyn ContentDecryptor>>) {
        let mut state = self.state.lock().unwrap();
        state.external_decryptor = decryptor;
        state.key_generation += 1;
        self.condvar.notify_all();
    }

    pub fn external_decryptor(&self) -> Option<Arc<dyn ContentDecryptor>> {
        self.state.lock().unwrap().external_decryptor.clone()
    }

    pub fn notify_keys_changed(&self) {
        let mut state = self.state.lock().unwrap();
        state.key_generation += 1;
        self.condvar.notify_all();
    }

    pub fn key_generation(&self) -> u64 {
        self.state.lock().unwrap().key_generation
    }

    pub fn wait_for_change(&self, seen_generation: u64, timeout: StdDuration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = self.state.lock().unwrap();
        loop {
            if state.key_generation != seen_generation {
                return true;
            }
            let now = Instant::now();
            if state.detached || now >= deadline {
                return false;
            }
            let (guard, _) = self.condvar.wait_timeout(state, deadline - now).unwrap();
            state = guard;
        }
    }

    pub fn wake_waiters(&self) {
        let _guard = self.state.lock().unwrap();
        self.condvar.notify_all();
    }

    pub fn detach(&self) {
        let mut state = self.state.lock().unwrap();
        state.detached = true;
        self.condvar.notify_all();
    }

    pub fn is_detached(&self) -> bool {
        self.state.lock().unwrap().detached
    }
}

struct DecryptingTrackControl {
    inner: Arc<dyn DemuxerTrackControl>,
    aborted: Arc<AtomicBool>,
    keys: Arc<ContentDecryptionKeys>,
}

impl DemuxerTrackControl for DecryptingTrackControl {
    fn set_blocking_reads_aborted_for_track(&self) {
        self.aborted.store(true, Ordering::SeqCst);
        self.keys.wake_waiters();
        self.inner.set_blocking_reads_aborted_for_track();
    }

    fn reset_blocking_reads_aborted_for_track(&self) {
        self.aborted.store(false, Ordering::SeqCst);
        self.inner.reset_blocking_reads_aborted_for_track();
    }

    fn set_read_blocked_change_handler_for_track(&self, handler: Option<ReadBlockedChangeHandler>) {
        self.inner.set_read_blocked_change_handler_for_track(handler);
    }
}

struct DecryptingTrackReader {
    inner: Box<dyn DemuxerTrackReader>,
    keys: Arc<ContentDecryptionKeys>,
    aborted: Arc<AtomicBool>,
    control: Arc<DecryptingTrackControl>,
}

impl DemuxerTrackReader for DecryptingTrackReader {
    fn get_next_sample_for_track(&mut self) -> DecoderErrorOr<CodedFrame> {
        let frame = self.inner.get_next_sample_for_track()?;
        let Some(encryption) = frame.encryption().cloned() else {
            return Ok(frame);
        };

        let mut reported_waiting = false;
        loop {
            if self.aborted.load(Ordering::SeqCst) || self.keys.is_detached() {
                return Err(DecoderError::with_description(
                    DecoderErrorCategory::Aborted,
                    "Waiting for a decryption key was aborted",
                ));
            }

            let seen_generation = self.keys.key_generation();

            if let Some(decryptor) = self.keys.external_decryptor() {
                let result = decryptor.decrypt(
                    &encryption,
                    frame.data(),
                    frame.presentation_timestamp().to_microseconds(),
                );
                match result.status {
                    DecryptorStatus::Success => {
                        let config = frame.new_codec_configuration().map(|c| c.to_vec().into_boxed_slice());
                        let mut decrypted = frame.with_data(result.data.into_boxed_slice(), config);
                        decrypted.set_encryption(None);
                        return Ok(decrypted);
                    }
                    DecryptorStatus::Error => {
                        return Err(DecoderError::with_description(
                            DecoderErrorCategory::Corrupted,
                            "The CDM could not decrypt the sample",
                        ));
                    }
                    DecryptorStatus::NoKey => {}
                }
            } else if let Some(key) = self.keys.key_for(&encryption.key_id) {
                let mut data = frame.data().to_vec();
                if decrypt_sample(&mut data, &key, &encryption).is_err() {
                    return Err(DecoderError::with_description(
                        DecoderErrorCategory::Corrupted,
                        "A sample could not be decrypted",
                    ));
                }
                let config = frame.new_codec_configuration().map(|c| c.to_vec().into_boxed_slice());
                let mut decrypted = frame.with_data(data.into_boxed_slice(), config);
                decrypted.set_encryption(None);
                return Ok(decrypted);
            }

            if !reported_waiting {
                reported_waiting = true;
                self.keys.report_waiting_for_key();
            }
            let _ = self
                .keys
                .wait_for_change(seen_generation, StdDuration::from_millis(250));
        }
    }

    fn seek_to_most_recent_keyframe(
        &mut self,
        timestamp: Duration,
        options: DemuxerSeekOptions,
    ) -> DecoderErrorOr<DemuxerSeekResult> {
        self.inner.seek_to_most_recent_keyframe(timestamp, options)
    }

    fn control(&self) -> Arc<dyn DemuxerTrackControl> {
        self.control.clone()
    }
}

/// Wraps a Demuxer to report encrypted track initialization data and decrypt Common Encryption samples before decoding.
pub struct DecryptingDemuxer {
    inner: Arc<dyn Demuxer>,
    keys: Arc<ContentDecryptionKeys>,
    reported_tracks: Mutex<HashSet<usize>>,
}

impl DecryptingDemuxer {
    pub fn new(inner: Arc<dyn Demuxer>, keys: Arc<ContentDecryptionKeys>) -> Self {
        Self {
            inner,
            keys,
            reported_tracks: Mutex::new(HashSet::new()),
        }
    }

    fn report_initialization_data(&self, track: &Track) {
        let boxes = track.encryption_initialization_data();
        if boxes.is_empty() {
            return;
        }
        {
            let mut reported = self.reported_tracks.lock().unwrap();
            if !reported.insert(track.identifier()) {
                return;
            }
        }
        let mut init_data = Vec::new();
        for b in boxes {
            init_data.extend_from_slice(b);
        }
        self.keys.report_initialization_data("cenc".to_owned(), init_data);
    }
}

impl Demuxer for DecryptingDemuxer {
    fn create_context_for_track(&self, track: &Track) -> DecoderErrorOr<Box<dyn DemuxerTrackReader>> {
        self.report_initialization_data(track);
        let inner_reader = self.inner.create_context_for_track(track)?;
        let aborted = Arc::new(AtomicBool::new(false));
        let control = Arc::new(DecryptingTrackControl {
            inner: inner_reader.control(),
            aborted: aborted.clone(),
            keys: self.keys.clone(),
        });
        Ok(Box::new(DecryptingTrackReader {
            inner: inner_reader,
            keys: self.keys.clone(),
            aborted,
            control,
        }))
    }

    fn get_tracks_for_type(&self, track_type: TrackType) -> DecoderErrorOr<Vec<Track>> {
        let tracks = self.inner.get_tracks_for_type(track_type)?;
        for track in &tracks {
            self.report_initialization_data(track);
        }
        Ok(tracks)
    }

    fn get_preferred_track_for_type(&self, track_type: TrackType) -> DecoderErrorOr<Option<Track>> {
        let track = self.inner.get_preferred_track_for_type(track_type)?;
        if let Some(ref t) = track {
            self.report_initialization_data(t);
        }
        Ok(track)
    }

    fn name(&self) -> String {
        self.inner.name()
    }

    fn select_fast_seek_target_for_track(&self, track: &Track, target: Duration, mode: SeekMode) -> Duration {
        self.inner.select_fast_seek_target_for_track(track, target, mode)
    }

    fn duration_of_track(&self, track: &Track) -> DecoderErrorOr<Duration> {
        self.inner.duration_of_track(track)
    }

    fn total_duration(&self) -> DecoderErrorOr<Duration> {
        self.inner.total_duration()
    }

    fn start_time_realtime(&self) -> Option<UnixDateTime> {
        self.inner.start_time_realtime()
    }

    fn earliest_possible_position(&self) -> Duration {
        self.inner.earliest_possible_position()
    }

    fn scan_state(&self) -> Arc<DemuxerScanState> {
        self.inner.scan_state()
    }

    fn set_scan_state_change_handler(&self, event_loop: EventLoopHandle, handler: Option<ScanStateChangeHandler>) {
        self.inner.set_scan_state_change_handler(event_loop, handler);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aes128_fips_197_vector() {
        let key: [u8; 16] = [
            0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f,
        ];
        let pt: [u8; 16] = [
            0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff,
        ];
        let expected_ct: [u8; 16] = [
            0x69, 0xc4, 0xe0, 0xd8, 0x6a, 0x7b, 0x04, 0x30, 0xd8, 0xcd, 0xb7, 0x80, 0x70, 0xb4, 0xc5, 0x5a,
        ];
        let aes = Aes128::new(&key);
        let ct = aes.encrypt_block(&pt);
        assert_eq!(ct, expected_ct);
        assert_eq!(aes.decrypt_block(&ct), pt);
    }

    #[test]
    fn cenc_ctr_roundtrip_with_subsamples() {
        let key = [0x11u8; 16];
        let iv = vec![0x22u8; 8];
        let enc = SampleEncryption {
            scheme: EncryptionScheme::Cenc,
            key_id: [0x33u8; 16],
            iv,
            subsamples: vec![
                Subsample {
                    clear_bytes: 5,
                    protected_bytes: 20,
                },
                Subsample {
                    clear_bytes: 3,
                    protected_bytes: 12,
                },
            ],
            crypt_byte_block: 0,
            skip_byte_block: 0,
        };
        let original: Vec<u8> = (0u8..40).collect();
        let mut buf = original.clone();
        // CTR is symmetric: applying twice restores original and preserves clear bytes.
        decrypt_sample(&mut buf, &key, &enc).unwrap();
        assert_eq!(&buf[0..5], &original[0..5]);
        assert_ne!(&buf[5..25], &original[5..25]);
        assert_eq!(&buf[25..28], &original[25..28]);
        assert_ne!(&buf[28..40], &original[28..40]);
        decrypt_sample(&mut buf, &key, &enc).unwrap();
        assert_eq!(buf, original);
    }
}
