/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/LexicalPath.h>
#include <CdmServer/CdmHost.h>
#include <LibCore/Directory.h>
#include <LibCore/EventLoop.h>
#include <LibFileSystem/FileSystem.h>
#include <LibTest/TestCase.h>

TEST_CASE(cdm_host_sessions_decrypt_and_storage)
{
    Core::EventLoop loop;
    auto library = MUST(CdmServer::CdmLibrary::load(ByteString { ZENDIA_FAKE_CDM_PATH }));
    EXPECT_EQ(library->version(), "0.0.1-fake"_string);

    auto storage_dir = ByteString::formatted("/tmp/zendia-cdm-test-{}", getpid());
    (void)FileSystem::remove(storage_dir, FileSystem::RecursionMode::Allowed);
    MUST(Core::Directory::create(storage_dir, Core::Directory::CreateDirectories::Yes));

    bool initialized = false;
    String created_session;
    ByteBuffer last_message;
    u8 last_message_type = 255;
    bool saw_usable_key = false;
    bool saw_timer_message = false;
    double last_expiry = 0.0;
    u32 last_resolved = 0;
    u32 last_rejected = 0;
    String closed_session;

    auto instance = MUST(CdmServer::CdmInstance::create(
        *library,
        "com.widevine.alpha"sv,
        storage_dir,
        false,
        false,
        true,
        {
            .on_initialized = [&](bool ok) { initialized = ok; },
            .on_resolve_promise = [&](u32 pid) { last_resolved = pid; },
            .on_resolve_new_session_promise = [&](u32, String sid) { created_session = move(sid); },
            .on_reject_promise = [&](u32 pid, u8, u32, String) { last_rejected = pid; },
            .on_session_message = [&](String, u8 mt, ByteBuffer msg) {
                last_message_type = mt;
                last_message = move(msg);
                if (StringView { last_message.bytes() } == "TIMER_FIRED"sv) {
                    saw_timer_message = true;
                    loop.quit(0);
                }
            },
            .on_session_keys_change = [&](String, bool has_new, Vector<CdmServer::KeyInfo> keys) {
                if (has_new && keys.size() == 1 && keys[0].status == static_cast<u8>(cdm::kUsable))
                    saw_usable_key = true;
            },
            .on_expiration_change = [&](String, double exp) { last_expiry = exp; },
            .on_session_closed = [&](String sid) { closed_session = move(sid); },
        }));

    EXPECT(initialized);
    EXPECT_EQ(instance->interface_version(), 10);

    // Server certificate
    u8 cert[] = { 1, 2, 3, 4 };
    instance->set_server_certificate(10, ReadonlyBytes { cert, sizeof(cert) });
    EXPECT_EQ(last_resolved, 10u);

    // Empty server certificate rejects
    instance->set_server_certificate(11, {});
    EXPECT_EQ(last_rejected, 11u);

    // Create temporary session and verify license request
    u8 init_data[] = { 'P', 'S', 'S', 'H' };
    instance->create_session_and_generate_request(1, cdm::kTemporary, cdm::kCenc, ReadonlyBytes { init_data, sizeof(init_data) });
    EXPECT_EQ(created_session, "fake-session-1"_string);
    EXPECT_EQ(last_message_type, static_cast<u8>(cdm::kLicenseRequest));
    EXPECT_EQ(StringView { last_message.bytes() }, "REQ:PSSH"sv);

    // Decrypt before license -> kNoKey
    Array<u8, 16> kid { 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16 };
    Array<u8, 8> iv { 0, 0, 0, 0, 0, 0, 0, 1 };
    u8 sample[] = { 'A', 'B', 0x42 ^ 0x55, 0x43 ^ 0x55 };
    Vector<u32> clear_bytes { 2 };
    Vector<u32> protected_bytes { 2 };
    auto before_key = instance->decrypt(cdm::EncryptionScheme::kCenc, kid.span(), iv.span(), clear_bytes.span(), protected_bytes.span(), 0, 0, 1000, ReadonlyBytes { sample, sizeof(sample) });
    EXPECT_EQ(before_key.status, static_cast<u8>(cdm::kNoKey));

    // Update session with license (16-byte kid + 0x55 xor byte)
    ByteBuffer license;
    license.append(kid.span());
    license.append(0x55);
    instance->update_session(2, created_session.bytes_as_string_view(), license.bytes());
    EXPECT_EQ(last_resolved, 2u);
    EXPECT(saw_usable_key);
    EXPECT(last_expiry > 0.0);

    // Decrypt with subsamples -> kSuccess
    auto after_key = instance->decrypt(cdm::EncryptionScheme::kCenc, kid.span(), iv.span(), clear_bytes.span(), protected_bytes.span(), 0, 0, 1000, ReadonlyBytes { sample, sizeof(sample) });
    EXPECT_EQ(after_key.status, static_cast<u8>(cdm::kSuccess));
    EXPECT_EQ(after_key.decrypted_data.size(), 4u);
    EXPECT_EQ(after_key.decrypted_data[0], 'A');
    EXPECT_EQ(after_key.decrypted_data[1], 'B');
    EXPECT_EQ(after_key.decrypted_data[2], 0x42);
    EXPECT_EQ(after_key.decrypted_data[3], 0x43);

    // Exercise SetTimer -> TimerExpired on the event loop
    auto timeout = Core::Timer::create_single_shot(AK::Duration::from_milliseconds(2000), [&] { loop.quit(1); });
    timeout->start();
    loop.exec();
    timeout->stop();
    EXPECT(saw_timer_message);

    // Exercise persistent FileIO storage: write on persistent-license update, then load it back
    instance->create_session_and_generate_request(3, cdm::kPersistentLicense, cdm::kCenc, ReadonlyBytes { init_data, sizeof(init_data) });
    auto persistent_sid = created_session;
    last_resolved = 0;
    instance->update_session(4, persistent_sid.bytes_as_string_view(), license.bytes());
    // Pump deferred FileIO callbacks (Open -> Write -> OnWriteComplete)
    for (int i = 0; i < 10 && last_resolved != 4u; ++i)
        loop.pump(Core::EventLoop::WaitMode::PollForEvents);
    EXPECT_EQ(last_resolved, 4u);
    EXPECT(FileSystem::exists(LexicalPath::join(storage_dir, "session.dat"sv).string()));

    // Load session back from disk
    created_session = String {};
    last_message.clear();
    instance->load_session(5, cdm::kPersistentLicense, persistent_sid.bytes_as_string_view());
    for (int i = 0; i < 10 && created_session.is_empty(); ++i)
        loop.pump(Core::EventLoop::WaitMode::PollForEvents);
    EXPECT_EQ(created_session, persistent_sid);
    EXPECT_EQ(StringView { last_message.bytes() }, "SAVED"sv);

    // Close session
    instance->close_session(6, created_session.bytes_as_string_view());
    EXPECT_EQ(last_resolved, 6u);
    EXPECT_EQ(closed_session, persistent_sid);

    (void)FileSystem::remove(storage_dir, FileSystem::RecursionMode::Allowed);
}

TEST_CASE(cdm_host_private_mode_disallows_disk_writes)
{
    Core::EventLoop loop;
    auto library = MUST(CdmServer::CdmLibrary::load(ByteString { ZENDIA_FAKE_CDM_PATH }));
    auto storage_dir = ByteString::formatted("/tmp/zendia-cdm-priv-{}", getpid());
    (void)FileSystem::remove(storage_dir, FileSystem::RecursionMode::Allowed);
    MUST(Core::Directory::create(storage_dir, Core::Directory::CreateDirectories::Yes));

    u32 last_rejected = 0;
    auto instance = MUST(CdmServer::CdmInstance::create(
        *library,
        "com.widevine.alpha"sv,
        storage_dir,
        true,
        false,
        false,
        {
            .on_reject_promise = [&](u32 pid, u8, u32, String) { last_rejected = pid; },
        }));

    u8 init_data[] = { 'P', 'S', 'S', 'H' };
    instance->create_session_and_generate_request(1, cdm::kPersistentLicense, cdm::kCenc, ReadonlyBytes { init_data, sizeof(init_data) });
    EXPECT_EQ(last_rejected, 1u);
    EXPECT(!FileSystem::exists(LexicalPath::join(storage_dir, "session.dat"sv).string()));
    EXPECT(!FileSystem::exists(LexicalPath::join(storage_dir, ".storage_salt"sv).string()));

    (void)FileSystem::remove(storage_dir, FileSystem::RecursionMode::Allowed);
}
