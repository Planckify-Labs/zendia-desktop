/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

namespace Web {

// The largest width or height of a screenshot.
static constexpr int maximum_screenshot_dimension = 16384;

// Zendia: the largest width or height of a screenshot taken as a document, which holds no pixels. Beyond it, floats no
// longer place what is drawn to a sixteenth of a pixel.
static constexpr int maximum_vector_screenshot_dimension = 1 << 20;

}
