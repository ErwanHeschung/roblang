// What `runtime.c`, which comes after, needs on Windows: the functions of Linux and macOS that MinGW
// does not have, or that do not read UTF-8 there.

#define _GNU_SOURCE // for `memmem`, and for the numbers in `printf`
#define _WIN32_WINNT 0x0A00

#ifdef ROB_SERVER
#include <winsock2.h>
#include <ws2tcpip.h>
#endif
#include <windows.h>
#ifdef ROB_HTTP
#include <winhttp.h>
#endif

#include <errno.h>
#include <fcntl.h>
#include <io.h>
#include <shellapi.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <wchar.h>

// These names are for the program.
#undef near
#undef far
#undef small

// Before `main`.
__attribute__((constructor)) static void prepare_windows(void) {
    // Otherwise, each end of a line would change.
    _setmode(0, _O_BINARY);
    _setmode(1, _O_BINARY);
    _setmode(2, _O_BINARY);
    SetConsoleCP(CP_UTF8);
    SetConsoleOutputCP(CP_UTF8);
}

static void *some_memory(size_t size) {
    void *memory = malloc(size);
    if (memory == NULL) {
        fputs("panic: there is no memory left\n", stderr);
        exit(101);
    }
    return memory;
}

// The texts of Windows have 16 bits for each character.
static wchar_t *to_wide(const char *text) {
    int size = MultiByteToWideChar(CP_UTF8, 0, text, -1, NULL, 0);
    wchar_t *wide = some_memory((size_t)size * sizeof(wchar_t));
    MultiByteToWideChar(CP_UTF8, 0, text, -1, wide, size);
    return wide;
}

static char *from_wide(const wchar_t *wide) {
    int size = WideCharToMultiByte(CP_UTF8, 0, wide, -1, NULL, 0, NULL, NULL);
    char *text = some_memory((size_t)size);
    WideCharToMultiByte(CP_UTF8, 0, wide, -1, text, size, NULL, NULL);
    return text;
}

// `mode` is `r`, `w` or `a`. As on the other systems, an open file can still be deleted, which
// `_wfopen` refuses.
static FILE *open_wide(const char *path, const char *mode) {
    bool reads = mode[0] == 'r', adds = mode[0] == 'a';
    DWORD access = reads ? GENERIC_READ : adds ? FILE_APPEND_DATA : GENERIC_WRITE;
    DWORD how = reads ? OPEN_EXISTING : adds ? OPEN_ALWAYS : CREATE_ALWAYS;
    DWORD others = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    wchar_t *wide = to_wide(path);
    HANDLE handle = CreateFileW(wide, access, others, NULL, how, FILE_ATTRIBUTE_NORMAL, NULL);
    DWORD error = GetLastError();
    free(wide);
    if (handle == INVALID_HANDLE_VALUE) {
        switch (error) {
        case ERROR_FILE_NOT_FOUND:
        case ERROR_PATH_NOT_FOUND:
        case ERROR_INVALID_NAME:
        case ERROR_BAD_NETPATH:
            errno = ENOENT;
            break;
        case ERROR_ACCESS_DENIED:
        case ERROR_SHARING_VIOLATION:
            errno = EACCES;
            break;
        case ERROR_TOO_MANY_OPEN_FILES:
            errno = EMFILE;
            break;
        case ERROR_DISK_FULL:
            errno = ENOSPC;
            break;
        default:
            errno = EIO;
        }
        return NULL;
    }
    int flags = _O_BINARY | _O_NOINHERIT | (reads ? _O_RDONLY : adds ? _O_APPEND : 0);
    int number = _open_osfhandle((intptr_t)handle, flags);
    if (number < 0) {
        CloseHandle(handle);
        return NULL;
    }
    FILE *file = _fdopen(number, reads ? "rb" : adds ? "ab" : "wb");
    if (file == NULL) {
        _close(number);
    }
    return file;
}
#define fopen open_wide

static bool is_folder(const char *path) {
    wchar_t *wide = to_wide(path);
    DWORD about = GetFileAttributesW(wide);
    free(wide);
    return about != INVALID_FILE_ATTRIBUTES && (about & FILE_ATTRIBUTE_DIRECTORY) != 0;
}

static int delete_wide(const char *path) {
    wchar_t *wide = to_wide(path);
    int result = _wunlink(wide);
    free(wide);
    return result;
}
#define unlink delete_wide

static int access_wide(const char *path, int mode) {
    wchar_t *wide = to_wide(path);
    int result = _waccess(wide, mode);
    free(wide);
    return result;
}
#define access access_wide

// The caller gives the memory back.
static char *variable(const char *name) {
    wchar_t *wide = to_wide(name);
    const wchar_t *value = _wgetenv(wide);
    free(wide);
    return value == NULL ? NULL : from_wide(value);
}

// NULL if it is empty.
__attribute__((unused)) static wchar_t *wide_variable(const char *name) {
    char *value = variable(name);
    wchar_t *wide = value == NULL || value[0] == 0 ? NULL : to_wide(value);
    free(value);
    return wide;
}

static ssize_t getline(char **line, size_t *size, FILE *file) {
    size_t length = 0;
    int c = 0;
    _lock_file(file);
    while (c != '\n' && (c = _getc_nolock(file)) != EOF) {
        if (length + 1 >= *size) {
            *size = *size < 64 ? 128 : *size * 2;
            char *larger = realloc(*line, *size);
            if (larger == NULL) {
                errno = ENOMEM;
                length = 0;
                break;
            }
            *line = larger;
        }
        (*line)[length++] = (char)c;
    }
    bool is_wrong = ferror(file) != 0;
    _unlock_file(file);
    if (length == 0 || is_wrong) {
        return -1;
    }
    (*line)[length] = 0;
    return (ssize_t)length;
}

#define flockfile _lock_file
#define funlockfile _unlock_file
// Any memory starts at a multiple of 16.
#define aligned_alloc(start, size) malloc(size)

// Without the library of the threads.
static void read_clock(struct timespec *now) {
    LARGE_INTEGER ticks, each_second;
    QueryPerformanceCounter(&ticks);
    QueryPerformanceFrequency(&each_second);
    int64_t rest = ticks.QuadPart % each_second.QuadPart;
    now->tv_sec = ticks.QuadPart / each_second.QuadPart;
    now->tv_nsec = (long)(rest * 1000000000 / each_second.QuadPart);
}
#define clock_gettime(clock, now) read_clock(now)

#ifdef ROB_SERVER

// `longjmp` would read what each function says about its place in the stack, which those of Rob do
// not have.
#include <setjmp.h>
#undef setjmp
#define setjmp(place) _setjmp((place), NULL)

// The errors of the network have other numbers.
static int keep_error(int result) {
    if (result >= 0) {
        return result;
    }
    switch (WSAGetLastError()) {
    case WSAEWOULDBLOCK:
        errno = EWOULDBLOCK;
        break;
    case WSAEINTR:
        errno = EINTR;
        break;
    case WSAEADDRINUSE:
        errno = EADDRINUSE;
        break;
    case WSAEACCES:
        errno = EACCES;
        break;
    case WSAEMFILE:
        errno = EMFILE;
        break;
    case WSAENOBUFS:
        errno = ENOBUFS;
        break;
    default:
        errno = EIO;
    }
    return -1;
}

// The number of a socket always fits in 32 bits.
static int new_socket(int family, int type, int protocol) {
    static bool is_ready = false;
    WSADATA about;
    if (!is_ready && WSAStartup(MAKEWORD(2, 2), &about) == 0) {
        is_ready = true;
    }
    return keep_error((int)socket(family, type, protocol));
}
#define socket new_socket
#define accept(door, address, size) keep_error((int)accept((SOCKET)(door), address, size))
#define bind(file, address, size) keep_error(bind((SOCKET)(file), address, size))
#define listen(file, count) keep_error(listen((SOCKET)(file), count))
#define send(file, data, size, flags) keep_error(send((SOCKET)(file), data, (int)(size), flags))
#define recv(file, data, size, flags) keep_error(recv((SOCKET)(file), data, (int)(size), flags))
#define setsockopt(file, level, name, value, size)                                                 \
    setsockopt((SOCKET)(file), level, name, (const char *)(value), size)
#define poll(files, count, millis) keep_error(WSAPoll(files, count, millis))
#define close(file) closesocket((SOCKET)(file))

// With `SO_REUSEADDR`, two programs could have the same port on Windows.
enum { ALONE = SO_EXCLUSIVEADDRUSE };
#undef SO_REUSEADDR
#define SO_REUSEADDR ALONE
#define SHUT_WR SD_SEND

static bool set_waits(int file, bool waits) {
    u_long is_free = !waits;
    return ioctlsocket((SOCKET)file, (long)FIONBIO, &is_free) == 0;
}

#define gmtime_r(time, to) gmtime_s(to, time)

static void *memmem(const void *data, size_t length, const void *part, size_t size) {
    const char *at = data, *end = at + length;
    if (size == 0) {
        return (void *)at;
    }
    while ((size_t)(end - at) >= size) {
        at = memchr(at, *(const char *)part, (size_t)(end - at) - size + 1);
        if (at == NULL) {
            return NULL;
        }
        if (memcmp(at, part, size) == 0) {
            return (void *)at;
        }
        at++;
    }
    return NULL;
}

#endif
