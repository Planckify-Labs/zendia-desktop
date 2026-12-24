/*
 * Copyright (c) 2026, Aliaksandr Kalenik <kalenik.aliaksandr@gmail.com>
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/Error.h>
#include <AK/Noncopyable.h>
#include <AK/Variant.h>
#include <LibGfx/Bitmap.h>
#include <LibGfx/Forward.h>
#include <LibGfx/LinuxDmaBufHandle.h>
#include <LibGfx/ShareableBitmap.h>
#include <LibIPC/File.h>
#include <LibIPC/Forward.h>

#ifdef AK_OS_MACOS
#    include <LibCore/MachPort.h>
#endif

namespace Gfx {

class SharedImageBuffer;

// A Direct3D 12 shared RGBA8 render-target texture exported via an NT HANDLE for zero-copy GPU presentation
// across processes (e.g. Compositor D3D12 -> UI ANGLE D3D11 on Windows).
struct D3DSharedTextureHandle {
    IntSize size;
    IPC::File handle;
};

#ifdef USE_VULKAN_DMABUF_IMAGES
struct VulkanImage;
SharedImage duplicate_shared_image(VulkanImage const&);
LinuxDmaBufHandle duplicate_linux_dmabuf_handle(VulkanImage const&);
#endif

#ifdef USE_DIRECTX
class D3DSharedTexture;
ErrorOr<SharedImage> duplicate_shared_image(D3DSharedTexture const&);
#endif

class SharedImage {
    AK_MAKE_NONCOPYABLE(SharedImage);

public:
    SharedImage(SharedImage&&) = default;
    SharedImage& operator=(SharedImage&&) = default;
    ~SharedImage() = default;

#ifdef AK_OS_MACOS
    explicit SharedImage(Core::MachPort&&);
#else
    explicit SharedImage(ShareableBitmap);
    explicit SharedImage(LinuxDmaBufHandle&&);
    explicit SharedImage(D3DSharedTextureHandle&&);
#endif

private:
#ifdef AK_OS_MACOS
    Core::MachPort m_port;
#else
    Variant<ShareableBitmap, LinuxDmaBufHandle, D3DSharedTextureHandle> m_data;
#endif

    friend class SharedImageBuffer;

    template<typename U>
    friend ErrorOr<void> IPC::encode(IPC::Encoder&, U const&);

    template<typename U>
    friend ErrorOr<U> IPC::decode(IPC::Decoder&);
};

}

namespace IPC {

template<>
ErrorOr<void> encode(Encoder&, Gfx::D3DSharedTextureHandle const&);

template<>
ErrorOr<Gfx::D3DSharedTextureHandle> decode(Decoder&);

template<>
ErrorOr<void> encode(Encoder&, Gfx::SharedImage const&);

template<>
ErrorOr<Gfx::SharedImage> decode(Decoder&);

}
