/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/LexicalPath.h>
#include <CdmServer/Sandbox.h>
#include <LibCore/System.h>
#include <LibSandbox/Sandbox.h>
#include <LibSandbox/Seccomp.h>

namespace CdmServer {

ErrorOr<void> apply_sandbox(StringView, StringView cdm_directory, StringView storage_directory, bool is_private)
{
    TRY(Sandbox::install_no_new_privileges());
    TRY(Sandbox::configure_runtime());

    auto executable_path = TRY(Core::System::current_executable_path());
    auto build_root = LexicalPath::dirname(LexicalPath::dirname(executable_path));

    Vector<Sandbox::PathRule> paths;
    TRY(Sandbox::add_path_if_exists(paths, executable_path, Sandbox::PathRule::Access::ReadOnly));
    TRY(Sandbox::add_path_if_exists(paths, LexicalPath::join(build_root, "lib"sv).string(), Sandbox::PathRule::Access::ReadOnly));
    TRY(Sandbox::add_loaded_library_directories(paths, build_root));
    TRY(Sandbox::add_path_if_exists(paths, "/proc/self"sv, Sandbox::PathRule::Access::ReadOnly));

    if (!cdm_directory.is_empty())
        TRY(Sandbox::add_path_if_exists(paths, cdm_directory, Sandbox::PathRule::Access::ReadOnly));

    if (!is_private && !storage_directory.is_empty())
        TRY(Sandbox::add_path_if_exists(paths, storage_directory, Sandbox::PathRule::Access::ReadWrite));

    TRY(Sandbox::restrict_filesystem(paths.span()));

    // No network access; filesystem access is restricted above by Landlock to the CDM directory (RO) and this
    // origin's storage folder (RW, non-private only).
    Sandbox::SeccompPolicy policy;
    policy.allow_readonly_file_opens();
    policy.allow_filesystem_metadata_queries();
    if (!is_private && !storage_directory.is_empty())
        policy.allow_filesystem_writes();
    policy.allow_file_descriptor_operations();
    policy.allow_ipc();
    policy.allow_socket_pairs();
    policy.allow_common_runtime();
    policy.allow_executable_memory_mappings();
    TRY(policy.install());

    return {};
}

}
