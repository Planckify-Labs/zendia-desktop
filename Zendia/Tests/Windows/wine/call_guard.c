/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

// Control Flow Guard for Wine, which has none. Programs built with it hand each call through a pointer to a function that
// the system puts in their load configuration, and Windows ends the process with 0xc0000409 when the call goes to
// something that is no function. Wine leaves the program's own function there, which lets every call through, so code that
// crashes on Windows runs fine. This puts one there that looks, and that says who called what before it ends the process.

#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdio.h>

typedef struct {
    ULONG_PTR start, end;
    // Two bits for every 16 bytes, like on Windows: the start is a function, or something else in there is one.
    unsigned char* allowed;
    char name[48];
} Module;

typedef struct {
    ULONG flags;
    void *full_name, *base_name, *base;
    ULONG size;
} DllNotification;

enum { MAX_MODULES = 512 };
static Module s_modules[MAX_MODULES];
static volatile LONG s_module_count;
static SRWLOCK s_lock = SRWLOCK_INIT;

static Module* module_of(ULONG_PTR address)
{
    static __declspec(thread) Module* s_last;
    if (s_last && address >= s_last->start && address < s_last->end)
        return s_last;
    for (LONG i = s_module_count - 1; i >= 0; --i) {
        if (address >= s_modules[i].start && address < s_modules[i].end)
            return s_last = &s_modules[i];
    }
    return NULL;
}

static void describe(char* out, size_t size, ULONG_PTR address)
{
    Module* module = module_of(address);
    if (module)
        snprintf(out, size, "%s+0x%llx", module->name, (unsigned long long)(address - module->start));
    else
        snprintf(out, size, "0x%llx", (unsigned long long)address);
}

static void say(char const* text, int length)
{
    DWORD written;
    HANDLE file = CreateFileW(L"C:\\call_guard.txt", FILE_APPEND_DATA, FILE_SHARE_READ | FILE_SHARE_WRITE, NULL, OPEN_ALWAYS, 0, NULL);
    WriteFile(file, text, length, &written, NULL);
    CloseHandle(file);
}

static __declspec(noinline) void refuse(ULONG_PTR target, ULONG_PTR caller, char const* why)
{
    char text[512], where[96], from[96];
    describe(where, sizeof(where), target);
    describe(from, sizeof(from), caller);
    say(text, snprintf(text, sizeof(text), "CALL GUARD: a call to %s, %s, which returns to %s\n", where, why, from));
    TerminateProcess(GetCurrentProcess(), 0xC0000409);
}

void check_call(ULONG_PTR target, ULONG_PTR caller)
{
    Module* module = module_of(target);
    if (module) {
        if (!module->allowed)
            return;
        ULONG_PTR slot = (target - module->start) / 16;
        unsigned char bits = module->allowed[slot / 4] >> (slot % 4 * 2) & 3;
        if (!(bits & (target % 16 ? 2 : 1)))
            refuse(target, caller, "which is not on the list of its file");
        return;
    }
    // Code that was written while the program runs may be called anywhere, unless the program asked for something else.
    MEMORY_BASIC_INFORMATION info;
    if (!VirtualQuery((void*)target, &info, sizeof(info)) || info.State != MEM_COMMIT || !(info.Protect & 0xf0))
        refuse(target, caller, target ? "where no code is" : "a null pointer");
}

// The address to call is in rax, and everything else belongs to the call.
__asm__(".att_syntax\n"
        ".globl guarded_check\n"
        "guarded_check:\n"
        "    movq %rcx, %rax\n"
        "    callq guard_common\n"
        "    retq\n"
        ".globl guarded_dispatch\n"
        "guarded_dispatch:\n"
        "    callq guard_common\n"
        "    jmpq *%rax\n"
        "guard_common:\n"
        "    pushq %rbp\n"
        "    movq %rsp, %rbp\n"
        "    pushq %rax\n    pushq %rcx\n    pushq %rdx\n    pushq %r8\n    pushq %r9\n    pushq %r10\n    pushq %r11\n"
        "    andq $-32, %rsp\n"
        "    subq $224, %rsp\n"
        "    vmovups %ymm0, 32(%rsp)\n    vmovups %ymm1, 64(%rsp)\n    vmovups %ymm2, 96(%rsp)\n"
        "    vmovups %ymm3, 128(%rsp)\n    vmovups %ymm4, 160(%rsp)\n    vmovups %ymm5, 192(%rsp)\n"
        "    vzeroupper\n"
        "    movq %rax, %rcx\n"
        "    movq 16(%rbp), %rdx\n"
        "    callq check_call\n"
        "    vmovups 32(%rsp), %ymm0\n    vmovups 64(%rsp), %ymm1\n    vmovups 96(%rsp), %ymm2\n"
        "    vmovups 128(%rsp), %ymm3\n    vmovups 160(%rsp), %ymm4\n    vmovups 192(%rsp), %ymm5\n"
        "    leaq -56(%rbp), %rsp\n"
        "    popq %r11\n    popq %r10\n    popq %r9\n    popq %r8\n    popq %rdx\n    popq %rcx\n    popq %rax\n"
        "    popq %rbp\n"
        "    retq\n"
        ".intel_syntax noprefix\n");
extern void guarded_check(void);
extern void guarded_dispatch(void);

static void put(ULONG_PTR place, void (*function)(void))
{
    DWORD before;
    if (place && VirtualProtect((void*)place, 8, PAGE_READWRITE, &before)) {
        *(void**)place = (void*)function;
        VirtualProtect((void*)place, 8, before, &before);
    }
}

static void add_module(char* base)
{
    IMAGE_NT_HEADERS64* headers = (void*)(base + ((IMAGE_DOS_HEADER*)base)->e_lfanew);
    if (headers->FileHeader.Machine != IMAGE_FILE_MACHINE_AMD64)
        return;
    IMAGE_LOAD_CONFIG_DIRECTORY64* config = NULL;
    IMAGE_DATA_DIRECTORY entry = headers->OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_LOAD_CONFIG];
    if (entry.VirtualAddress)
        config = (void*)(base + entry.VirtualAddress);
    AcquireSRWLockExclusive(&s_lock);
    LONG index = 0;
    // One that went away leaves its place to the next at the same address.
    while (index < s_module_count && s_modules[index].start != (ULONG_PTR)base)
        ++index;
    if (index < MAX_MODULES) {
        Module* module = &s_modules[index];
        module->end = 0;
        module->allowed = NULL;
        module->start = (ULONG_PTR)base;
        char path[MAX_PATH] = "";
        GetModuleFileNameA((HMODULE)base, path, sizeof(path));
        char const* name = strrchr(path, '\\');
        snprintf(module->name, sizeof(module->name), "%s", name ? name + 1 : path);
        BOOL guarded = config && config->Size >= 148 && headers->OptionalHeader.DllCharacteristics & IMAGE_DLLCHARACTERISTICS_GUARD_CF
            && config->GuardFlags & IMAGE_GUARD_CF_FUNCTION_TABLE_PRESENT;
        if (guarded) {
            unsigned char* allowed = VirtualAlloc(NULL, headers->OptionalHeader.SizeOfImage / 64 + 1, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE);
            ULONG stride = 4 + (config->GuardFlags >> 28);
            for (ULONGLONG i = 0; allowed && i < config->GuardCFFunctionCount; ++i) {
                ULONG function = *(ULONG*)(config->GuardCFFunctionTable + i * stride);
                allowed[function / 64] |= (function % 16 ? 3 : 1) << (function / 16 % 4 * 2);
            }
            module->allowed = allowed;
        }
        MemoryBarrier();
        module->end = module->start + headers->OptionalHeader.SizeOfImage;
        if (index == s_module_count)
            InterlockedIncrement(&s_module_count);
        if (guarded && module->allowed) {
            put(config->GuardCFCheckFunctionPointer, guarded_check);
            put(config->GuardCFDispatchFunctionPointer, guarded_dispatch);
        }
    }
    ReleaseSRWLockExclusive(&s_lock);
}

static void CALLBACK on_dll(ULONG reason, DllNotification const* dll, void* context)
{
    (void)context;
    if (reason == 1)
        add_module(dll->base);
}

typedef LONG(NTAPI* RegisterDllNotification)(ULONG, void*, void*, void**);
typedef BOOL(WINAPI* EnumModules)(HANDLE, HMODULE*, DWORD, DWORD*);

BOOL WINAPI DllMain(HINSTANCE self, DWORD reason, void* reserved)
{
    (void)self, (void)reserved;
    if (reason != DLL_PROCESS_ATTACH)
        return TRUE;
    // NB: What the program links with is all there by now, and none of it has run yet but what this library needs.
    HMODULE modules[MAX_MODULES];
    DWORD size = 0;
    EnumModules enumerate = (EnumModules)GetProcAddress(GetModuleHandleW(L"kernel32.dll"), "K32EnumProcessModules");
    if (enumerate && enumerate(GetCurrentProcess(), modules, sizeof(modules), &size)) {
        for (DWORD i = 0; i < size / sizeof(HMODULE) && i < MAX_MODULES; ++i)
            add_module((char*)modules[i]);
    }
    char path[MAX_PATH] = "", text[MAX_PATH + 100];
    GetModuleFileNameA(NULL, path, sizeof(path));
    LONG guarded = 0;
    for (LONG i = 0; i < s_module_count; ++i)
        guarded += s_modules[i].allowed != NULL;
    say(text, snprintf(text, sizeof(text), "guarding %ld of %ld files of %s\n", guarded, s_module_count, strrchr(path, '\\') + 1));
    void* cookie;
    ((RegisterDllNotification)GetProcAddress(GetModuleHandleW(L"ntdll.dll"), "LdrRegisterDllNotification"))(0, (void*)on_dll, NULL, &cookie);
    return TRUE;
}
