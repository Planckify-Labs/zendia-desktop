/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

// Local sockets (AF_UNIX) for Wine, which has none: they become loopback sockets, and their files hold the port. ../run.py
// has copies of the browser's programs load this library in the place of ws2_32.dll, which it hands everything else on to.

#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <winsock2.h>
typedef struct {
    USHORT family;
    char path[108];
} Local;
typedef SOCKET(WSAAPI* SocketW)(int, int, int, LPWSAPROTOCOL_INFOW, GROUP, DWORD);
typedef SOCKET(WSAAPI* SocketFn)(int, int, int);
typedef int(WSAAPI* NameFn)(SOCKET, const struct sockaddr*, int);
typedef int(WSAAPI* GetFn)(SOCKET, struct sockaddr*, int*);

static FARPROC real(char const* name) { return GetProcAddress(LoadLibraryW(L"ws2_32.dll"), name); }

__declspec(dllexport) SOCKET WSAAPI shim_WSASocketW(int family, int type, int protocol, LPWSAPROTOCOL_INFOW info, GROUP group, DWORD flags)
{
    return ((SocketW)real("WSASocketW"))(family == AF_UNIX ? AF_INET : family, type, protocol, info, group, flags);
}

__declspec(dllexport) SOCKET WSAAPI shim_socket(int family, int type, int protocol)
{
    return ((SocketFn)real("socket"))(family == AF_UNIX ? AF_INET : family, type, protocol);
}

static struct sockaddr_in loopback(USHORT port)
{
    struct sockaddr_in in = { 0 };
    in.sin_family = AF_INET;
    in.sin_port = port;
    in.sin_addr.s_addr = 0x0100007f;
    return in;
}

__declspec(dllexport) int WSAAPI shim_bind(SOCKET socket, const struct sockaddr* address, int size)
{
    NameFn bind_ = (NameFn)real("bind");
    if (address->sa_family != AF_UNIX)
        return bind_(socket, address, size);
    struct sockaddr_in in = loopback(0);
    int length = sizeof(in);
    int result = bind_(socket, (struct sockaddr*)&in, sizeof(in));
    if (result)
        return result;
    ((GetFn)real("getsockname"))(socket, (struct sockaddr*)&in, &length);
    HANDLE file = CreateFileA(((Local const*)address)->path, GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_DELETE, NULL, CREATE_ALWAYS, 0, NULL);
    DWORD written;
    if (file != INVALID_HANDLE_VALUE) {
        WriteFile(file, &in.sin_port, 2, &written, NULL);
        CloseHandle(file);
    }
    return 0;
}

__declspec(dllexport) int WSAAPI shim_connect(SOCKET socket, const struct sockaddr* address, int size)
{
    NameFn connect_ = (NameFn)real("connect");
    if (address->sa_family != AF_UNIX)
        return connect_(socket, address, size);
    USHORT port = 0;
    DWORD read = 0;
    HANDLE file = CreateFileA(((Local const*)address)->path, GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, NULL, OPEN_EXISTING, 0, NULL);
    if (file != INVALID_HANDLE_VALUE) {
        ReadFile(file, &port, 2, &read, NULL);
        CloseHandle(file);
    }
    if (read != 2) {
        SetLastError(10061);
        return -1;
    }
    struct sockaddr_in in = loopback(port);
    return connect_(socket, (struct sockaddr*)&in, sizeof(in));
}
