/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <LibSandbox/Policy.h>

namespace CdmServer {

inline Sandbox::Policy sandbox_policy()
{
    return {
        .name = "cdm"sv,
    };
}

}
