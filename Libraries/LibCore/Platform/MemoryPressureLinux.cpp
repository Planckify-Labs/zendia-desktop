/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/Array.h>
#include <AK/CharacterTypes.h>
#include <AK/Checked.h>
#include <AK/GenericLexer.h>
#include <AK/Optional.h>
#include <LibCore/File.h>
#include <LibCore/Platform/MemoryPressure.h>
#include <elf.h>
#include <link.h>
#include <sys/mman.h>
#include <unistd.h>

namespace Core::Platform {

// Linux tells how much memory it could hand out without swapping, but not how short of it the system is. It is under
// warning pressure once available memory drops to 15% (clamped 512 MiB..2 GiB), and critical at 5% (200 MiB..1 GiB).
static constexpr u64 warning_available_memory_percent = 15;
static constexpr u64 minimum_warning_available_memory_in_kib = 512 * MiB / KiB;
static constexpr u64 maximum_warning_available_memory_in_kib = 2 * GiB / KiB;
static constexpr u64 critical_available_memory_percent = 5;
static constexpr u64 minimum_critical_available_memory_in_kib = 200 * MiB / KiB;
static constexpr u64 maximum_critical_available_memory_in_kib = 1 * GiB / KiB;

MemoryPressure system_memory_pressure()
{
    auto file = Core::File::open("/proc/meminfo"sv, Core::File::OpenMode::Read);
    if (file.is_error())
        return MemoryPressure::Normal;
    auto contents = file.value()->read_until_eof();
    if (contents.is_error())
        return MemoryPressure::Normal;

    Optional<u64> total_in_kib;
    Optional<u64> available_in_kib;
    for (auto line : StringView { contents.value() }.lines()) {
        GenericLexer lexer { line };
        auto name = lexer.consume_until(':');
        lexer.consume_specific(':');
        lexer.ignore_while(is_ascii_space);
        auto value = lexer.consume_while(is_ascii_digit).to_number<u64>();
        if (name == "MemTotal"sv)
            total_in_kib = value;
        else if (name == "MemAvailable"sv)
            available_in_kib = value;
    }

    // NB: Kernels older than 3.14 don't report the available memory.
    if (!total_in_kib.has_value() || !available_in_kib.has_value() || *total_in_kib == 0)
        return MemoryPressure::Normal;

    auto critical_available_memory_in_kib = clamp(*total_in_kib / 100 * critical_available_memory_percent, minimum_critical_available_memory_in_kib, maximum_critical_available_memory_in_kib);
    if (*available_in_kib <= critical_available_memory_in_kib)
        return MemoryPressure::Critical;
    auto warning_available_memory_in_kib = clamp(*total_in_kib / 100 * warning_available_memory_percent, minimum_warning_available_memory_in_kib, maximum_warning_available_memory_in_kib);
    if (*available_in_kib <= warning_available_memory_in_kib)
        return MemoryPressure::Warning;
    return MemoryPressure::Normal;
}

namespace {

struct ReleasePagesContext {
    StringView library_prefix;
    FlatPtr page_size { 0 };
};

static bool dso_has_text_relocations(FlatPtr base, ReadonlySpan<ElfW(Phdr)> headers)
{
    for (auto const& header : headers) {
        if (header.p_type != PT_DYNAMIC || header.p_memsz == 0)
            continue;
        Checked<FlatPtr> dyn_addr { base };
        dyn_addr += static_cast<FlatPtr>(header.p_vaddr);
        if (dyn_addr.has_overflow())
            return true;
        auto const max_entries = static_cast<size_t>(header.p_memsz) / sizeof(ElfW(Dyn));
        auto const* entries = reinterpret_cast<ElfW(Dyn) const*>(dyn_addr.value());
        for (size_t i = 0; i < max_entries; ++i) {
            if (entries[i].d_tag == DT_NULL)
                break;
            if (entries[i].d_tag == DT_TEXTREL || (entries[i].d_tag == DT_FLAGS && (entries[i].d_un.d_val & DF_TEXTREL) != 0))
                return true;
        }
    }
    return false;
}

}

void release_program_pages(StringView library_prefix)
{
    auto raw_page_size = sysconf(_SC_PAGESIZE);
    if (raw_page_size <= 0)
        return;
    auto page_size = static_cast<FlatPtr>(raw_page_size);
    if ((page_size & (page_size - 1)) != 0)
        return;

    ReleasePagesContext context { library_prefix, page_size };
    // NB: Nothing is loaded or unloaded while this runs.
    dl_iterate_phdr([](dl_phdr_info* info, size_t, void* data) {
        if (!info || !info->dlpi_phdr || info->dlpi_phnum == 0 || !data)
            return 0;
        auto const& context = *static_cast<ReleasePagesContext const*>(data);
        StringView path { info->dlpi_name, info->dlpi_name ? strlen(info->dlpi_name) : 0 };
        if (path.contains("linux-vdso"sv))
            return 0;
        if (!context.library_prefix.is_empty()) {
            auto last_slash = path.find_last('/');
            if (!path.substring_view(last_slash.has_value() ? *last_slash + 1 : 0).starts_with(context.library_prefix))
                return 0;
        }
        ReadonlySpan<ElfW(Phdr)> headers { info->dlpi_phdr, info->dlpi_phnum };
        auto base = static_cast<FlatPtr>(info->dlpi_addr);
        if (dso_has_text_relocations(base, headers))
            return 0;

        auto page_size = context.page_size;
        struct Range {
            FlatPtr start { 0 };
            FlatPtr end { 0 };
        };
        Array<Range, 16> excluded {};
        size_t excluded_count = 0;
        for (auto const& header : headers) {
            bool is_writable_load = header.p_type == PT_LOAD && (header.p_flags & PF_W) != 0;
            bool is_relro = header.p_type == PT_GNU_RELRO;
            if ((!is_writable_load && !is_relro) || header.p_memsz == 0)
                continue;
            Checked<FlatPtr> seg_start { base };
            seg_start += static_cast<FlatPtr>(header.p_vaddr);
            Checked<FlatPtr> seg_end = seg_start;
            seg_end += static_cast<FlatPtr>(header.p_memsz);
            if (seg_start.has_overflow() || seg_end.has_overflow())
                return 0;
            Checked<FlatPtr> ex_end = seg_end;
            ex_end += page_size - 1;
            if (ex_end.has_overflow() || excluded_count >= excluded.size())
                return 0;
            excluded[excluded_count++] = {
                align_down_to(seg_start.value(), page_size),
                align_down_to(ex_end.value(), page_size),
            };
        }

        for (auto const& header : headers) {
            // NB: Only whole OS pages strictly inside file-backed, read-only PT_LOAD segments may be discarded.
            if (header.p_type != PT_LOAD || (header.p_flags & PF_W) != 0 || header.p_filesz == 0)
                continue;
            Checked<FlatPtr> seg_start { base };
            seg_start += static_cast<FlatPtr>(header.p_vaddr);
            Checked<FlatPtr> seg_file_end = seg_start;
            seg_file_end += static_cast<FlatPtr>(header.p_filesz);
            if (seg_start.has_overflow() || seg_file_end.has_overflow())
                continue;
            Checked<FlatPtr> start_up = seg_start;
            start_up += page_size - 1;
            if (start_up.has_overflow())
                continue;
            auto start = align_down_to(start_up.value(), page_size);
            auto end = align_down_to(seg_file_end.value(), page_size);
            if (end <= start)
                continue;

            Array<Range, 16> pieces {};
            size_t piece_count = 1;
            pieces[0] = { start, end };
            for (size_t e = 0; e < excluded_count && piece_count > 0; ++e) {
                auto const ex = excluded[e];
                if (ex.start >= ex.end)
                    continue;
                Array<Range, 16> next {};
                size_t next_count = 0;
                for (size_t p = 0; p < piece_count; ++p) {
                    auto const cur = pieces[p];
                    if (ex.end <= cur.start || ex.start >= cur.end) {
                        if (next_count < next.size())
                            next[next_count++] = cur;
                        continue;
                    }
                    if (cur.start < ex.start && next_count < next.size())
                        next[next_count++] = { cur.start, ex.start };
                    if (ex.end < cur.end && next_count < next.size())
                        next[next_count++] = { ex.end, cur.end };
                }
                pieces = next;
                piece_count = next_count;
            }
            for (size_t p = 0; p < piece_count; ++p) {
                if (pieces[p].end > pieces[p].start)
                    (void)madvise(reinterpret_cast<void*>(pieces[p].start), pieces[p].end - pieces[p].start, MADV_DONTNEED);
            }
        }
        return 0; }, &context);
}

}
