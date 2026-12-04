// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The torrent service: one `librqbit` session behind the [`zendia_download_protocol::torrent`] messages. A library
//! so that lab tests can drive [`session::Torrents`] without the IPC around it.

pub mod bencode;
pub mod feed;
pub mod names;
pub mod service;
pub mod session;
pub mod storage;
