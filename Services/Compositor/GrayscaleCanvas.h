/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <memory>

class SkCanvas;

namespace Compositor {

// Zendia: a canvas that draws into the one given, with every color made gray. Text and shapes stay what they are.
std::unique_ptr<SkCanvas> create_grayscale_canvas(SkCanvas&);

}
