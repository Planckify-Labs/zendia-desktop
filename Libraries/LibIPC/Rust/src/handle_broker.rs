/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

use std::io;

use crate::Attachment;
use crate::windows_descriptor::OwnedDescriptor;

pub(crate) type Token = u64;
pub(crate) type Channel = u64;

pub(crate) fn new_channel() -> Channel {
    crate::windows_io::unpredictable_number()
}

#[cfg(not(any(test, feature = "local_handle_broker")))]
mod broker {
    #![allow(unsafe_code, reason = "the handle broker of the process is LibIPC's")]

    use super::{Channel, Token};
    use crate::Attachment;
    use crate::cpp_connection::RawAttachment;
    use crate::windows_descriptor::OwnedDescriptor;
    use std::io;
    use std::os::windows::io::{FromRawHandle, OwnedHandle, RawHandle};

    unsafe extern "C" {
        fn ipc_handle_broker_park(
            channel: u64,
            attachments: *const RawAttachment,
            count: usize,
            token: *mut u64,
        ) -> bool;
        fn ipc_handle_broker_redeem(token: u64, expected_count: usize, attachments: *mut RawAttachment) -> bool;
        fn ipc_handle_broker_forget_channel(channel: u64);
        fn ipc_handle_broker_discard(token: u64);
        fn ipc_handle_broker_make_duplex_pipe(ends: *mut RawHandle) -> bool;
    }

    pub(super) fn make_duplex_pipe() -> io::Result<(OwnedDescriptor, OwnedDescriptor)> {
        let mut ends: [RawHandle; 2] = [std::ptr::null_mut(); 2];
        if !unsafe { ipc_handle_broker_make_duplex_pipe(ends.as_mut_ptr()) } {
            return Err(io::Error::other("the handle broker could not make a pipe"));
        }
        Ok(unsafe {
            (
                OwnedDescriptor::from_overlapped_handle(OwnedHandle::from_raw_handle(ends[0])),
                OwnedDescriptor::from_overlapped_handle(OwnedHandle::from_raw_handle(ends[1])),
            )
        })
    }

    pub(super) fn park(channel: Channel, attachments: Vec<Attachment>) -> io::Result<Token> {
        let raw_attachments: Vec<RawAttachment> = attachments.into_iter().map(RawAttachment::from_attachment).collect();
        let mut token = 0;
        let parked =
            unsafe { ipc_handle_broker_park(channel, raw_attachments.as_ptr(), raw_attachments.len(), &raw mut token) };
        if !parked {
            return Err(io::Error::other("the handle broker refused the attachments"));
        }
        Ok(token)
    }

    pub(super) fn redeem(token: Token, count: usize) -> io::Result<Vec<Attachment>> {
        let mut raw_attachments: Vec<RawAttachment> = (0..count).map(|_| RawAttachment::placeholder()).collect();
        if !unsafe { ipc_handle_broker_redeem(token, count, raw_attachments.as_mut_ptr()) } {
            return Err(io::Error::other("the handle broker does not hold the attachments"));
        }
        // SAFETY: The broker handed over what each raw attachment names.
        Ok(unsafe { RawAttachment::take_all(&raw_attachments) })
    }

    pub(super) fn forget_channel(channel: Channel) {
        unsafe { ipc_handle_broker_forget_channel(channel) };
    }

    pub(super) fn discard(token: Token) {
        unsafe { ipc_handle_broker_discard(token) };
    }
}

#[cfg(any(test, feature = "local_handle_broker"))]
mod broker {
    use super::{Channel, Token};
    use crate::Attachment;
    use crate::transport::lock;
    use crate::transport_windows::BlockingChannel;
    use crate::windows_descriptor::{DescriptorKind, OwnedDescriptor};
    use crate::wire::{ByteString, Decoder, Encode as _, Encoder};
    use std::collections::HashMap;
    use std::io;
    use std::sync::{LazyLock, Mutex, OnceLock};

    type ParkedAttachments = HashMap<Token, (Channel, Vec<Attachment>)>;

    static PARKED: LazyLock<Mutex<ParkedAttachments>> = LazyLock::new(|| Mutex::new(HashMap::new()));
    static REMOTE: OnceLock<BlockingChannel> = OnceLock::new();

    const OP_PARK: u8 = 0;
    const OP_REDEEM: u8 = 1;
    const OP_FORGET_CHANNEL: u8 = 2;
    const OP_DISCARD: u8 = 3;

    pub(crate) fn install_remote(channel: OwnedDescriptor) -> io::Result<()> {
        let blocking = BlockingChannel::new(channel)?;
        REMOTE
            .set(blocking)
            .map_err(|_| io::Error::new(io::ErrorKind::AlreadyExists, "remote handle broker already installed"))
    }

    fn encode_request(operation: u8, token: Token, channel: Channel, handles: &[(u64, u32)]) -> io::Result<Vec<u8>> {
        let mut encoder = Encoder::new();
        operation
            .encode(&mut encoder)
            .and_then(|()| token.encode(&mut encoder))
            .and_then(|()| channel.encode(&mut encoder))
            .and_then(|()| (handles.len() as u32).encode(&mut encoder))
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
        for &(value, kind) in handles {
            value
                .encode(&mut encoder)
                .and_then(|()| kind.encode(&mut encoder))
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
        }
        // pipe = Duplex (0), path = "", file = Contents (0)
        0u8.encode(&mut encoder)
            .and_then(|()| ByteString(Vec::new()).encode(&mut encoder))
            .and_then(|()| 0u8.encode(&mut encoder))
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
        let (bytes, _) = encoder.finish();
        Ok(bytes)
    }

    fn decode_response(expected_op: u8, bytes: &[u8]) -> io::Result<(Token, Vec<(u64, u32)>)> {
        let mut decoder = Decoder::new(bytes, std::iter::empty());
        let op: u8 = decoder
            .decode()
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
        let err: i32 = decoder
            .decode()
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
        let token: u64 = decoder
            .decode()
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
        let count: u32 = decoder
            .decode()
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
        if op != expected_op {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unexpected handle broker response op",
            ));
        }
        if err != 0 {
            return Err(io::Error::from_raw_os_error(err));
        }
        const MAX_BROKER_HANDLES: u32 = 256;
        if count > MAX_BROKER_HANDLES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "broker response handle count exceeds safety limit",
            ));
        }
        let mut handles = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let value: u64 = decoder
                .decode()
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
            let kind: u32 = decoder
                .decode()
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
            handles.push((value, kind));
        }
        Ok((token, handles))
    }

    #[allow(
        unsafe_code,
        reason = "adopting handles duplicated into this process by Hub's HandleBrokerServer"
    )]
    unsafe fn adopt_broker_handles(raw_handles: &[(u64, u32)]) -> io::Result<Vec<Attachment>> {
        let mut out = Vec::with_capacity(raw_handles.len());
        let mut invalid_kind = false;
        for &(value, raw_kind) in raw_handles {
            if let Some(kind) = DescriptorKind::from_raw(raw_kind) {
                let descriptor = unsafe { OwnedDescriptor::from_raw(value as usize, kind) };
                out.push(Attachment::from_descriptor(descriptor));
            } else {
                invalid_kind = true;
            }
        }
        if invalid_kind {
            // Dropping `out` closes all valid handles duplicated into this process before failing.
            drop(out);
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unknown handle kind from broker",
            ));
        }
        Ok(out)
    }

    pub(super) fn park(channel: Channel, attachments: Vec<Attachment>) -> io::Result<Token> {
        if let Some(remote) = REMOTE.get() {
            let handles: Vec<(u64, u32)> = attachments
                .iter()
                .map(|attachment| {
                    let descriptor = attachment.as_descriptor();
                    (descriptor.as_raw() as u64, descriptor.kind() as u32)
                })
                .collect();
            let req = encode_request(OP_PARK, 0, channel, &handles)?;
            // Keep `attachments` alive until the remote broker confirms it duplicated them.
            let resp = remote.exchange(&req)?;
            let (token, _) = decode_response(OP_PARK, &resp)?;
            drop(attachments);
            return Ok(token);
        }
        let mut parked = lock(&PARKED);
        let mut token = 0;
        while token == 0 || parked.contains_key(&token) {
            token = crate::windows_io::unpredictable_number();
        }
        parked.insert(token, (channel, attachments));
        Ok(token)
    }

    pub(super) fn redeem(token: Token, count: usize) -> io::Result<Vec<Attachment>> {
        if let Some(remote) = REMOTE.get() {
            let req = encode_request(OP_REDEEM, token, 0, &[])?;
            let resp = remote.exchange(&req)?;
            let (_, raw_handles) = decode_response(OP_REDEEM, &resp)?;
            // SAFETY: The remote HandleBrokerServer duplicated each handle into our process before replying;
            // adopt them even on count mismatch so every duplicated handle is closed instead of leaked.
            #[allow(
                unsafe_code,
                reason = "adopting handles duplicated into this process by Hub's HandleBrokerServer"
            )]
            let adopted = unsafe { adopt_broker_handles(&raw_handles) }?;
            if adopted.len() != count {
                return Err(io::ErrorKind::InvalidData.into());
            }
            return Ok(adopted);
        }
        let (_, attachments) = lock(&PARKED)
            .remove(&token)
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        if attachments.len() != count {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(attachments)
    }

    pub(super) fn forget_channel(channel: Channel) {
        if let Some(remote) = REMOTE.get() {
            if let Ok(req) = encode_request(OP_FORGET_CHANNEL, 0, channel, &[]) {
                let _ = remote.exchange(&req);
            }
            return;
        }
        let forgotten: Vec<_> = {
            let mut parked = lock(&PARKED);
            let tokens: Vec<Token> = parked
                .iter()
                .filter(|(_, (owner, _))| *owner == channel)
                .map(|(token, _)| *token)
                .collect();
            tokens.into_iter().filter_map(|token| parked.remove(&token)).collect()
        };
        drop(forgotten);
    }

    pub(super) fn discard(token: Token) {
        if let Some(remote) = REMOTE.get() {
            if let Ok(req) = encode_request(OP_DISCARD, token, 0, &[]) {
                let _ = remote.exchange(&req);
            }
            return;
        }
        let discarded = lock(&PARKED).remove(&token);
        drop(discarded);
    }

    pub(super) fn make_duplex_pipe() -> io::Result<(OwnedDescriptor, OwnedDescriptor)> {
        let (ours, theirs) = crate::windows_io::duplex_pipe()?;
        Ok((
            OwnedDescriptor::from_overlapped_handle(ours),
            OwnedDescriptor::from_overlapped_handle(theirs),
        ))
    }

    #[cfg(test)]
    pub(crate) fn parked_count() -> usize {
        lock(&PARKED).len()
    }
}

#[cfg(any(test, feature = "local_handle_broker"))]
pub fn install_remote_broker(channel: OwnedDescriptor) -> io::Result<()> {
    broker::install_remote(channel)
}

#[cfg(test)]
pub(crate) use broker::parked_count;

pub(crate) fn park(channel: Channel, attachments: Vec<Attachment>) -> io::Result<Token> {
    broker::park(channel, attachments)
}

pub(crate) fn redeem(token: Token, count: usize) -> io::Result<Vec<Attachment>> {
    broker::redeem(token, count)
}

pub(crate) fn forget_channel(channel: Channel) {
    broker::forget_channel(channel);
}

pub(crate) fn discard(token: Token) {
    broker::discard(token);
}

/// The two ends of one connection. A pipe has a name while it is made, which a process in a sandbox may not give
/// anything, so the broker of the process makes it.
pub(crate) fn make_duplex_pipe() -> io::Result<(OwnedDescriptor, OwnedDescriptor)> {
    broker::make_duplex_pipe()
}
