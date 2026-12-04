// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The services' endpoints that need no account, against the real services: the sign-in codes and the host lists.
//! Run with `--ignored` (uses the network).

use zendia_download_engine::EngineOptions;
use zendia_download_engine::unlock::{self, DevicePoll, Service};

#[tokio::test]
#[ignore = "uses the network"]
async fn real_public_endpoints_answer_as_expected() {
    let opts = EngineOptions::default();
    for s in [Service::RealDebrid, Service::AllDebrid, Service::TorBox] {
        match unlock::device_start(s, &opts).await {
            Ok(code) => {
                eprintln!(
                    "{}: code {} at {} (every {}s, {}s)",
                    s.name(),
                    if code.user_code.is_empty() { "<none>" } else { "<given>" },
                    code.verification_url,
                    code.interval_secs,
                    code.expires_in_secs
                );
                assert!(
                    !code.user_code.is_empty() && !code.poll.is_empty(),
                    "{}: no code",
                    s.name()
                );
                let poll = unlock::device_poll(s, &code, &opts).await;
                eprintln!(
                    "{}: first poll {:?}",
                    s.name(),
                    poll.as_ref().map(|p| matches!(p, DevicePoll::Pending))
                );
            }
            Err(e) => eprintln!("{}: device start failed: {}", s.name(), e.message),
        }
    }
    for s in [Service::RealDebrid, Service::MegaDebrid] {
        match unlock::hosts(s, "", &opts).await {
            Ok(h) => eprintln!(
                "{}: {} hosts, e.g. {:?}",
                s.name(),
                h.len(),
                h.iter().take(3).collect::<Vec<_>>()
            ),
            Err(e) => eprintln!("{}: hosts failed: {}", s.name(), e.message),
        }
    }
}
