// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! What a grabber request to the download server was for, so that its answer finds its place.

/// A pending grabber request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GrabRequest {
    /// Looking up the item with this id.
    LookUp { item: u64 },
    /// Listing the folder or site set of the package with this id.
    Expand { package: u64 },
    /// Listing a ZIP on a server.
    Zip,
}
