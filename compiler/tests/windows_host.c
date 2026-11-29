#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef NAVIARY_DLL_BRIDGE
int32_t host_callback(int32_t depth) {
    HMODULE dll;
    if (!GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                            (LPCWSTR)&host_callback, &dll)) return -100;
    bool (*shutdown)(void) = (void *)GetProcAddress(dll, "na_library_shutdown");
    int32_t (*reenter)(int32_t) = (void *)GetProcAddress(dll, "bird_reenter");
    if (!shutdown || !reenter || shutdown()) return -100;
    return reenter(depth);
}
#else
#include "birds.h"

struct CallBatch {
    __typeof__(&bird_add) add;
    HANDLE start;
};

static DWORD WINAPI count_calls(void *argument) {
    struct CallBatch *batch = argument;
    if (WaitForSingleObject(batch->start, 5000) != WAIT_OBJECT_0) return 1;
    for (int i = 0; i < 100; ++i) {
        if (batch->add(1) < 1) return 1;
    }
    return 0;
}

static DWORD WINAPI serve_pipe(void *argument) {
    HANDLE pipe = argument;
    if (!ConnectNamedPipe(pipe, NULL) && GetLastError() != ERROR_PIPE_CONNECTED) return 1;
    DWORD sent;
    if (!WriteFile(pipe, "x", 1, &sent, NULL) || sent != 1) return 1;
    // Flush completes after the reading client consumes the byte. The server remains open.
    return !FlushFileBuffers(pipe);
}

int main(int argc, char **argv) {
    if (argc == 1) {
        wchar_t path[MAX_PATH], args[] = L"windows_host.exe child";
        STARTUPINFOW startup = { .cb = sizeof startup };
        PROCESS_INFORMATION child = {0};
        DWORD length = GetModuleFileNameW(NULL, path, MAX_PATH);
        if (!length || length == MAX_PATH || !CreateProcessW(path, args, NULL, NULL, FALSE, 0, NULL, NULL, &startup, &child)) return 1;
        CloseHandle(child.hThread);
        DWORD result = 1;
        if (WaitForSingleObject(child.hProcess, 30000) == WAIT_OBJECT_0) {
            if (!GetExitCodeProcess(child.hProcess, &result)) result = 1;
        } else {
            fputs("Windows DLL host exceeded 30 seconds\n", stderr);
            TerminateProcess(child.hProcess, 124);
            WaitForSingleObject(child.hProcess, 5000);
            result = 124;
        }
        CloseHandle(child.hProcess);
        const char *const failed[] = {"", "watchdog", "arguments", "LoadLibrary", "DLL exports", "recursive callback",
            "host threads", "shared counter", "module pin", "host fiber", "UTF-8 file", "pipe server",
            "pending pipe read", "shutdown", "client handle close", "reinitialization", "FreeLibrary"};
        if (result && result < sizeof failed / sizeof *failed) fprintf(stderr, "Windows DLL host failed at %s (%lu)\n", failed[result], (unsigned long)result);
        return (int)result;
    }
    if (argc != 2 || strcmp(argv[1], "child")) return 2;
    const char filename[] = u8"앵무새-🦜.txt", contents[] = u8"Rio · 초록 🦜";
    const wchar_t wide_name[] = L"앵무새-🦜.txt";
    for (unsigned cycle = 0; cycle < 3; ++cycle) {
        HMODULE dll = LoadLibraryW(L".\\birds.dll");
        if (!dll) return 3;
        __typeof__(&bird_add) add = (void *)GetProcAddress(dll, "bird_add");
        __typeof__(&bird_reenter) reenter = (void *)GetProcAddress(dll, "bird_reenter");
        __typeof__(&bird_file) file = (void *)GetProcAddress(dll, "bird_file");
        __typeof__(&bird_start_pipe) start_pipe = (void *)GetProcAddress(dll, "bird_start_pipe");
        __typeof__(&bird_pipe_finished) finished = (void *)GetProcAddress(dll, "bird_pipe_finished");
        __typeof__(&na_library_shutdown) shutdown = (void *)GetProcAddress(dll, "na_library_shutdown");
        if (!add || !reenter || !file || !start_pipe || !finished || !shutdown) return 4;
        if (!shutdown() || add(0) != 0 || reenter(6) != 6) return 5;

        struct CallBatch batch = {add, CreateEventW(NULL, TRUE, FALSE, NULL)};
        if (!batch.start) return 6;
        HANDLE callers[4];
        for (unsigned i = 0; i < 4; ++i) {
            callers[i] = CreateThread(NULL, 0, count_calls, &batch, 0, NULL);
            if (!callers[i]) return 6;
        }
        if (!SetEvent(batch.start) || WaitForMultipleObjects(4, callers, TRUE, 5000) != WAIT_OBJECT_0) return 6;
        for (unsigned i = 0; i < 4; ++i) {
            DWORD code;
            if (!GetExitCodeThread(callers[i], &code) || code != 0) return 6;
            CloseHandle(callers[i]);
        }
        CloseHandle(batch.start);
        if (add(0) != 400) return 7;
        if (!FreeLibrary(dll) || !GetModuleHandleW(L"birds.dll")) return 8;
        dll = LoadLibraryW(L".\\birds.dll");
        if (!dll || add(0) != 400) return 8;

        // A caller may already own a fiber. Runtime task switches must restore it.
        if (IsThreadAFiber()) return 9;
        void *fiber = cycle == 1 ? ConvertThreadToFiberEx(NULL, FIBER_FLAG_FLOAT_SWITCH) : NULL;
        if (cycle == 1 && !fiber) return 9;
        char *text = file(filename, contents);
        if (!text || strcmp(text, contents)) return 10;
        free(text);
        if (fiber) {
            if (!IsThreadAFiber() || GetCurrentFiber() != fiber || !ConvertFiberToThread()) return 9;
        } else if (IsThreadAFiber()) return 9;
        HANDLE written = CreateFileW(wide_name, GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, NULL);
        char data[sizeof contents];
        DWORD bytes;
        if (written == INVALID_HANDLE_VALUE || !ReadFile(written, data, sizeof data, &bytes, NULL) ||
            bytes != sizeof contents - 1 || memcmp(data, contents, bytes)) return 10;
        CloseHandle(written);
        if (!DeleteFileW(wide_name)) return 10;

        char pipe_name[100];
        snprintf(pipe_name, sizeof pipe_name, "\\\\.\\pipe\\naviary-%lu-%u", (unsigned long)GetCurrentProcessId(), cycle);
        HANDLE pipe = CreateNamedPipeA(pipe_name, PIPE_ACCESS_OUTBOUND, PIPE_TYPE_BYTE | PIPE_WAIT, 1, 4096, 4096, 0, NULL);
        if (pipe == INVALID_HANDLE_VALUE) return 11;
        HANDLE server = CreateThread(NULL, 0, serve_pipe, pipe, 0, NULL);
        if (!server) return 11;
        start_pipe(pipe_name);
        DWORD wait;
        ULONGLONG until = GetTickCount64() + 5000;
        do {
            if (finished()) return 12;
            wait = WaitForSingleObject(server, 1);
        } while (wait == WAIT_TIMEOUT && GetTickCount64() < until);
        DWORD server_result;
        if (wait != WAIT_OBJECT_0 || !GetExitCodeThread(server, &server_result) || server_result != 0 || finished()) return 12;
        CloseHandle(server);
        if (!shutdown() || !shutdown()) return 13;
        DWORD sent;
        if (WriteFile(pipe, "y", 1, &sent, NULL)) return 14;
        DWORD error = GetLastError();
        if (error != ERROR_BROKEN_PIPE && error != ERROR_NO_DATA && error != ERROR_PIPE_NOT_CONNECTED) return 14;
        CloseHandle(pipe);
        if (add(0) != 0 || finished() || !shutdown()) return 15;
        if (!FreeLibrary(dll) || GetModuleHandleW(L"birds.dll")) return 16;
    }
    puts("Windows DLL passed 3 unloads, 1200 concurrent calls, recursive callbacks, UTF-8 file round trips and 3 connected pipe cancellations.");
    return 0;
}
#endif
