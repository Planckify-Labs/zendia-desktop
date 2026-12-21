ladybird_test_suite(LibMedia)

set(TEST_SOURCES
    LoadBundledFFmpeg.cpp
    TestCICP.cpp
    TestFFmpegAudioConverter.cpp
    TestFFmpegHelpers.cpp
    TestVideoEncoder.cpp
    TestVideoFramePool.cpp
)

if (LINUX AND NOT ANDROID)
    # Loads the bundled libavcodec in place of a system one, which needs it to be a shared library.
    find_library(LADYBIRD_BUNDLED_LIBAVCODEC NAMES ${AVCODEC_LIBRARIES} PATHS ${AVCODEC_LIBRARY_DIRS} NO_DEFAULT_PATH REQUIRED)
    if (LADYBIRD_BUNDLED_LIBAVCODEC MATCHES "\\${CMAKE_SHARED_LIBRARY_SUFFIX}$")
        list(APPEND TEST_SOURCES TestSystemFFmpeg.cpp)
    endif()
endif()

target_sources(TestLibMedia PRIVATE ${TEST_SOURCES})

# The Rust Vulkan decoder, through which TestCompositor decodes the frames it draws.
if (LINUX AND USE_VULKAN_DMABUF_IMAGES)
    import_rust_crate(MANIFEST_PATH RustDemuxer/Cargo.toml CRATE_NAME libmedia_test_demuxer FEATURES allocator)
    target_link_libraries(libmedia_test_demuxer INTERFACE LibAudio LibCore LibIPC LibMediaCodecs)
endif()

target_link_libraries(TestLibMedia PRIVATE LibAudio LibFileSystem LibGfx LibIPC LibMedia LibMediaCodecs LibThreading)
# The header of FFmpegChannelLayout includes FFmpeg's headers.
if (LINUX AND NOT ANDROID)
    ladybird_use_bundled_ffmpeg_headers(TestLibMedia)
else()
    target_link_libraries(TestLibMedia PRIVATE PkgConfig::AVCODEC PkgConfig::AVUTIL)
endif()

if (WIN32)
    target_link_libraries(TestLibMedia PRIVATE LibPlatformFeatures dxguid)
endif()

if ("TestSystemFFmpeg.cpp" IN_LIST TEST_SOURCES)
    set_property(SOURCE TestSystemFFmpeg.cpp APPEND PROPERTY COMPILE_DEFINITIONS LADYBIRD_BUNDLED_LIBAVCODEC_PATH="${LADYBIRD_BUNDLED_LIBAVCODEC}")
endif()

if (ZENDIA_WIDEVINE)
    add_library(zendia_fake_cdm SHARED FakeCdm.cpp)
    target_include_directories(zendia_fake_cdm PRIVATE ${LADYBIRD_SOURCE_DIR}/Services ${LADYBIRD_SOURCE_DIR}/AK/..)
    target_link_libraries(zendia_fake_cdm PRIVATE AK)
    target_sources(TestLibMedia PRIVATE TestCdmHost.cpp)
    target_include_directories(TestLibMedia PRIVATE ${LADYBIRD_SOURCE_DIR}/Services ${CMAKE_BINARY_DIR})
    target_link_libraries(TestLibMedia PRIVATE cdmserverservice)
    add_dependencies(TestLibMedia zendia_fake_cdm)
    set_property(SOURCE TestCdmHost.cpp APPEND PROPERTY COMPILE_DEFINITIONS ZENDIA_FAKE_CDM_PATH="$<TARGET_FILE:zendia_fake_cdm>")
endif()
