/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/LexicalPath.h>
#include <CdmServer/CdmHost.h>
#include <CdmServer/ConnectionFromClient.h>
#include <CdmServer/Sandbox.h>
#include <LibCore/ArgsParser.h>
#include <LibCore/CrashHandler.h>
#include <LibCore/Directory.h>
#include <LibCore/EventLoop.h>
#include <LibCore/InheritedHandles.h>
#include <LibCore/Process.h>
#include <LibCore/System.h>
#include <LibIPC/SingleServer.h>
#include <LibMain/Main.h>
#include <signal.h>

ErrorOr<int> ladybird_main(Main::Arguments arguments)
{
#if !defined(AK_OS_WINDOWS)
    MUST(Core::System::signal(SIGPIPE, SIG_IGN));
#endif

    AK::set_rich_debug_enabled(true);

    int crash_report_fd = -1;
    StringView mach_server_name;
    StringView cdm_path;
    StringView storage_dir;
    StringView stats_log_directory;
    bool is_private = false;
    bool wait_for_debugger = false;
    bool disable_sandbox = false;

    Core::ArgsParser args_parser;
    args_parser.add_option(stats_log_directory, "Directory for process statistics", "stats-log-dir", 0, "path");
    args_parser.add_option(crash_report_fd, "Descriptor for anonymous crash diagnostics", "crash-report-fd", 0, "fd");
    args_parser.add_option(mach_server_name, "Mach server name", "mach-server-name", 0, "mach_server_name");
    args_parser.add_option(cdm_path, "Path to the CDM shared library", "cdm-path", 0, "path");
    args_parser.add_option(storage_dir, "Per-origin CDM storage directory", "storage-dir", 0, "path");
    args_parser.add_option(is_private, "Run with memory-only storage (private window)", "private");
    args_parser.add_option(wait_for_debugger, "Wait for debugger", "wait-for-debugger");
    args_parser.add_option(disable_sandbox, "Disable process sandboxing", "disable-sandbox");
    args_parser.parse(arguments);

#if defined(AK_OS_WINDOWS)
    if (auto crash_report = Core::take_inherited_handle("crash-report"sv); !crash_report.is_error()) {
        if (auto result = Core::CrashHandler::initialize(crash_report.value()); result.is_error())
            warnln("CdmServer: could not install crash report handler: {}", result.error());
        (void)crash_report.release_value().release();
    }
#else
    if (crash_report_fd >= 0) {
        if (auto result = Core::CrashHandler::initialize(crash_report_fd); result.is_error())
            warnln("CdmServer: could not install crash report handler: {}", result.error());
    }
#endif

    if (wait_for_debugger)
        Core::Process::wait_for_debugger_and_break();

    if (cdm_path.is_empty())
        return Error::from_string_literal("CdmServer requires --cdm-path");

    if (!is_private && !storage_dir.is_empty())
        TRY(Core::Directory::create(ByteString { storage_dir }, Core::Directory::CreateDirectories::Yes));

    auto& event_loop = Core::EventLoop::initialize_for_current_thread();

    // Map the CDM shared library before entering Landlock so dlopen can resolve system libraries while still
    // single-threaded, then apply the sandbox BEFORE InitializeCdmModule_4() runs (which may spawn worker threads).
    auto library = TRY(CdmServer::CdmLibrary::load(ByteString { cdm_path }, /* initialize_now */ false));

    Core::CrashHandler::refresh_loaded_images();

    if (!disable_sandbox) {
        auto cdm_dir = LexicalPath::dirname(cdm_path);
        TRY(CdmServer::apply_sandbox(mach_server_name, cdm_dir, storage_dir, is_private));
    }

    library->initialize_module();

    CdmServer::ServerState state(move(library), ByteString { storage_dir }, is_private);
    auto client = TRY(IPC::take_over_accepted_client_from_system_server<CdmServer::ConnectionFromClient>(
        mach_server_name, CdmServer::ConnectionFromClient::Role::Controller, state));

    return event_loop.exec();
}
