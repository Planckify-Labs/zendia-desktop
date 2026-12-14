/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/Error.h>
#include <AK/StringView.h>

namespace CdmServer {

ErrorOr<void> apply_sandbox(StringView mach_server_name, StringView cdm_directory, StringView storage_directory, bool is_private);

}
