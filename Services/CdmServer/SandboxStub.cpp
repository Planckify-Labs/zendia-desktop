/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <CdmServer/Sandbox.h>
#include <CdmServer/SandboxPolicy.h>
#include <LibSandbox/Sandbox.h>

namespace CdmServer {

ErrorOr<void> apply_sandbox(StringView, StringView cdm_directory, StringView storage_directory, bool is_private)
{
#if defined(AK_OS_WINDOWS)
    return Sandbox::enter(sandbox_policy(cdm_directory, storage_directory, is_private));
#else
    (void)cdm_directory;
    (void)storage_directory;
    (void)is_private;
    return {};
#endif
}

}
