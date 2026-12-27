/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/StringView.h>
#include <AK/Types.h>
#include <LibCore/Export.h>

namespace Core::Platform {

// How short of memory the system as a whole is, as far as the operating system lets us tell.
enum class MemoryPressure : u8 {
    Normal,
    // The system is short of memory, and has started to compress or swap it out.
    Warning,
    // The system is about to run out of memory, and will soon end processes to get some back.
    Critical,
};

// NB: This is cheap enough to call every few seconds. Where the system can't tell, the pressure is always normal.
CORE_API MemoryPressure system_memory_pressure();

#ifdef AK_OS_LINUX
// Unmaps the code and constants of this process's program and libraries, or only of the libraries whose file name starts
// with `library_prefix`. The kernel maps what is used again. Processes that draw should only release what they are done
// with, as that costs the next frame some milliseconds.
CORE_API void release_program_pages(StringView library_prefix = {});
#endif

}
