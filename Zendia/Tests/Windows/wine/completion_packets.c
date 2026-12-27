/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

// The wait completion packets of Windows 8, for Wine, which has none. ../run.py has copies of the browser's programs load
// this library in the place of ntdll.dll, which it hands everything else on to.

#define WIN32_LEAN_AND_MEAN
#include <windows.h>
typedef struct {
    HANDLE port, wait;
    void *key, *apc;
    ULONG_PTR info;
    volatile LONG state;
} Packet;

enum { IDLE,
    WAITING,
    FIRED };
static Packet s_packets[1 << 16];
static SRWLOCK s_lock = SRWLOCK_INIT;

static Packet* packet_of(HANDLE handle) { return &s_packets[((ULONG_PTR)handle >> 2) & 0xffff]; }

static VOID CALLBACK fired(PVOID context, BOOLEAN timed_out)
{
    Packet* packet = context;
    (void)timed_out;
    if (InterlockedCompareExchange(&packet->state, FIRED, WAITING) == WAITING)
        PostQueuedCompletionStatus(packet->port, (DWORD)packet->info, (ULONG_PTR)packet->key, packet->apc);
}

static void stop_waiting(Packet* packet)
{
    HANDLE wait = packet->wait;
    packet->wait = NULL;
    if (wait)
        UnregisterWaitEx(wait, INVALID_HANDLE_VALUE);
}

__declspec(dllexport) LONG NTAPI NtCreateWaitCompletionPacket(HANDLE* handle, ACCESS_MASK access, void* attributes)
{
    (void)access, (void)attributes;
    HANDLE event = CreateEventW(NULL, TRUE, FALSE, NULL);
    if (!event)
        return (LONG)0xC000009A;
    Packet* packet = packet_of(event);
    stop_waiting(packet);
    packet->state = IDLE;
    *handle = event;
    return 0;
}

__declspec(dllexport) LONG NTAPI NtAssociateWaitCompletionPacket(HANDLE handle, HANDLE port, HANDLE target, void* key, void* apc, LONG status, ULONG_PTR information, BOOLEAN* already_signaled)
{
    (void)status;
    Packet* packet = packet_of(handle);
    if (packet->state == WAITING)
        return (LONG)0xC0000001;
    stop_waiting(packet);
    packet->port = port, packet->key = key, packet->apc = apc, packet->info = information;
    packet->state = WAITING;
    if (already_signaled)
        *already_signaled = FALSE;
    if (!RegisterWaitForSingleObject(&packet->wait, target, fired, packet, INFINITE, WT_EXECUTEONLYONCE | WT_EXECUTEINWAITTHREAD)) {
        packet->state = IDLE;
        return (LONG)0xC0000008;
    }
    return 0;
}

__declspec(dllexport) LONG NTAPI NtCancelWaitCompletionPacket(HANDLE handle, BOOLEAN remove_signaled)
{
    Packet* packet = packet_of(handle);
    if (InterlockedCompareExchange(&packet->state, IDLE, WAITING) == WAITING) {
        stop_waiting(packet);
        return 0;
    }
    stop_waiting(packet);
    if (packet->state == IDLE)
        return 0x120;
    packet->state = IDLE;
    if (!remove_signaled)
        return 0x103;
    // What fired may still be in the port: take everything out and put the rest back in its order.
    OVERLAPPED_ENTRY entries[256];
    ULONG count = 0;
    LONG result = 0x103;
    AcquireSRWLockExclusive(&s_lock);
    if (GetQueuedCompletionStatusEx(packet->port, entries, 256, &count, 0, FALSE)) {
        for (ULONG i = 0; i < count; ++i) {
            if (result && entries[i].lpCompletionKey == (ULONG_PTR)packet->key && (void*)entries[i].lpOverlapped == packet->apc)
                result = 0;
            else
                PostQueuedCompletionStatus(packet->port, entries[i].dwNumberOfBytesTransferred, entries[i].lpCompletionKey, entries[i].lpOverlapped);
        }
    }
    ReleaseSRWLockExclusive(&s_lock);
    return result;
}
