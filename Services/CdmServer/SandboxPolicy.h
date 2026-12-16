/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <LibSandbox/Policy.h>

namespace CdmServer {

inline Sandbox::Policy sandbox_policy(StringView cdm_directory = {}, StringView storage_directory = {}, bool is_private = false)
{
    Sandbox::Policy policy {
        .name = "cdm"sv,
        // Widevine's whitebox crypto/decryption module requires dynamic code execution and file access
        // to the CDM directory (RX) and per-origin storage directory (RW when non-private).
        .system_services = Sandbox::SystemService::AudioDecoding,
    };
    if (!cdm_directory.is_empty())
        policy.allow(cdm_directory, Sandbox::Access::ReadAndExecute);
    if (!is_private && !storage_directory.is_empty())
        policy.allow(storage_directory, Sandbox::Access::ReadWrite);
    return policy;
}

}
