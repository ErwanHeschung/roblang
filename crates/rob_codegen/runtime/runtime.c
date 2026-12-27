// What every Rob program needs at run time. `rob build` compiles it with the program.
//
// A name that starts with `rob_` belongs to this file. The functions of the program start with
// `rob.`, which C cannot write.

//
// `ROB_THREADS` is defined if the program starts threads. Without them, nothing here waits, and no
// calculation is atomic. `ROB_HTTP` is defined if it reads web pages, `ROB_SERVER` if it is a
// server, and `ROB_REQUEST` if it reads the parts of a request.

// On Windows, `windows.c` comes before.

#ifndef _WIN32
#define _GNU_SOURCE // for `getline`, `fwrite_unlocked` and `memmem`
#endif

#include <errno.h>
#include <inttypes.h>
#include <math.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/types.h>
#include <time.h>
#include <unistd.h>

// The address sanitizer of the tests already watches the end of the stack.
#if defined(__has_feature)
#if __has_feature(address_sanitizer)
#define HAS_SANITIZER
#endif
#elif defined(__SANITIZE_ADDRESS__)
#define HAS_SANITIZER
#endif
#if !defined(_WIN32) && !defined(HAS_SANITIZER)
#include <signal.h> // on macOS, it also has `ucontext_t`
#ifdef __linux__
#include <ucontext.h>
#endif
#endif

#ifdef ROB_THREADS
#include <pthread.h>
#ifdef __linux__
#include <sched.h>
#endif
// Each thread has its own.
#define OWN _Thread_local
#else
#define OWN
#endif

#ifdef ROB_SERVER
#include <setjmp.h>
#include <strings.h>
// After a panic, the server goes on, or the program ends.
enum { PANIC_GOES_ON = 1, PANIC_ENDS = 2 };
// Where a panic goes while the program answers a request.
static OWN jmp_buf *answering = NULL;
// Whether this request took a value out of something that stays after it. If it stops before it puts
// another one there, that place has nothing.
OWN bool rob_has_taken = false;
// How many `Mutex` this thread has locked.
static OWN int32_t locks = 0;
static bool goes_on(void) { return answering != NULL && !rob_has_taken && locks == 0; }
#elif defined(ROB_THREADS)
static bool goes_on(void) { return false; }
#endif

#ifdef ROB_THREADS
// Two threads could stop the program at the same time. The first one never lets the other do it.
static pthread_mutex_t stop = PTHREAD_MUTEX_INITIALIZER;
static void stop_alone(void) {
    if (!goes_on()) {
        pthread_mutex_lock(&stop);
    }
}
#else
static void stop_alone(void) {}
#endif

// After the message of a panic of the program.
static _Noreturn void end_panic(void) {
#ifdef ROB_SERVER
    if (answering != NULL) {
        longjmp(*answering, goes_on() ? PANIC_GOES_ON : PANIC_ENDS);
    }
#endif
    exit(101);
}

// When a thread has no stack left, the system stops the program at once. This says why first, and
// writes what `println` kept in memory. Each thread calls `watch_stack` when it starts, and
// `leave_stack` when it ends.
#ifdef HAS_SANITIZER

#define watch_stack() ((void)0)
#define leave_stack() ((void)0)

#else

// What is needed to write the message, once there is no stack left.
enum { SPARE_STACK = 64 * 1024 };

static _Noreturn void end_deep(void) {
    static const char message[] = "panic: the calls are too deep: does a function call itself "
                                  "without end?\n";
    // Another thread can come here too. The first one ends the program.
    static int is_ending = 0;
    while (__atomic_exchange_n(&is_ending, 1, __ATOMIC_ACQUIRE) != 0) {
        sleep(1);
    }
#if defined(ROB_THREADS) && !defined(_WIN32)
    // One of those that wait above could be writing, and would never end.
    for (int tries = 0; tries < 100; tries++) {
        if (ftrylockfile(stdout) == 0) {
            fflush(stdout);
            break;
        }
        usleep(1000);
    }
#else
    fflush(stdout);
#endif
    ssize_t done = write(2, message, sizeof(message) - 1);
    (void)done;
    _exit(101);
}

#ifdef _WIN32

static LONG CALLBACK see_fault(EXCEPTION_POINTERS *fault) {
    if (fault->ExceptionRecord->ExceptionCode == EXCEPTION_STACK_OVERFLOW) {
        end_deep();
    }
    return EXCEPTION_CONTINUE_SEARCH;
}

static void watch_stack(void) {
    ULONG size = SPARE_STACK;
    SetThreadStackGuarantee(&size);
}
#define leave_stack() ((void)0)

__attribute__((constructor)) static void watch_faults(void) {
    AddVectoredExceptionHandler(1, see_fault);
    watch_stack();
}

#else

// Where the stack of the thread was.
static uintptr_t stack_of(const ucontext_t *context) {
#if defined(__APPLE__) && defined(__aarch64__)
    return (uintptr_t)__darwin_arm_thread_state64_get_sp(context->uc_mcontext->__ss);
#elif defined(__APPLE__)
    return (uintptr_t)context->uc_mcontext->__ss.__rsp;
#elif defined(__aarch64__)
    return (uintptr_t)context->uc_mcontext.sp;
#elif defined(__x86_64__)
    return (uintptr_t)context->uc_mcontext.gregs[REG_RSP];
#else
    return 0;
#endif
}

static void see_fault(int number, siginfo_t *fault, void *context) {
    // A function touches the memory just below the stack, or inside its own part of it. Another
    // place is a bug of the C code that the program calls.
    uintptr_t at = (uintptr_t)fault->si_addr;
    uintptr_t stack = stack_of(context);
    if (stack > SPARE_STACK && at > stack - SPARE_STACK && at - stack + SPARE_STACK < 1 << 24) {
        end_deep();
    }
    // The same instruction runs again, and the system stops the program.
    signal(number, SIG_DFL);
    if (fault->si_code <= 0) {
        raise(number); // from another program: there is no such instruction
    }
}

// The handler cannot use a stack that is full.
static void use_spare(void *memory) {
    stack_t spare = {.ss_sp = memory, .ss_size = SPARE_STACK};
    sigaltstack(&spare, NULL);
}

__attribute__((constructor)) static void watch_faults(void) {
    static char memory[SPARE_STACK];
    use_spare(memory);
    struct sigaction action = {.sa_sigaction = see_fault,
                               .sa_flags = SA_SIGINFO | SA_ONSTACK};
    sigemptyset(&action.sa_mask);
    sigaction(SIGSEGV, &action, NULL);
    sigaction(SIGBUS, &action, NULL); // macOS
}

#ifdef ROB_THREADS
static OWN void *spare_stack = NULL;
static void watch_stack(void) {
    spare_stack = malloc(SPARE_STACK);
    if (spare_stack != NULL) {
        use_spare(spare_stack);
    }
}
static void leave_stack(void) {
    stack_t none = {.ss_flags = SS_DISABLE, .ss_size = SPARE_STACK};
    sigaltstack(&none, NULL);
    free(spare_stack);
}
#endif

#endif
#endif

// A `String`. `rob_codegen` knows the order of the fields.
typedef struct {
    char *data; // UTF-8, without a zero at the end
    int64_t length;
    int64_t capacity; // 0 if `data` is a part of the program, which is never freed
} Text;

_Noreturn void rob_panic(const char *function, const Text *message) {
    stop_alone();
    fflush(stdout);
    fprintf(stderr, "panic in '%s': ", function);
    fwrite(message->data, 1, (size_t)message->length, stderr);
    fputc('\n', stderr);
    end_panic();
}

// The test that `rob test` asks for.
int32_t rob_test_number(int32_t count, char **args) { return count > 1 ? atoi(args[1]) : -1; }

static _Noreturn void no_memory(void) {
    stop_alone();
    fflush(stdout);
    fputs("panic: there is no memory left\n", stderr);
    exit(101);
}

// A place in a text: `characters` of them are in the first `bytes`.
typedef struct {
    const char *data;
    int64_t bytes;
    int64_t characters;
} Position;

// The last place that was read, and the last end that was counted. A program often reads a text from
// one place to the next, and would else count from the start each time. The start of a text does not
// change while it keeps its memory, so these are right until it is freed or moved.
static OWN Position last_place = {NULL, 0, 0};
static OWN Position last_end = {NULL, 0, 0};

static void forget(const char *data) {
    if (data == last_place.data) {
        last_place.data = NULL;
    }
    if (data == last_end.data) {
        last_end.data = NULL;
    }
}

// Small objects and small texts come and go often, so they do not use `malloc`. The memory of one that ends goes to
// the next one of the same size, and never back to the system.
enum { BLOCK = 16, SMALL_BLOCKS = 16, LARGEST_PIECE = 1 << 20 };

#ifdef __SANITIZE_ADDRESS__
static const bool has_pool = false; // it would hide the wrong uses of the memory
#else
static const bool has_pool = true;
#endif

typedef struct Free {
    struct Free *next;
} Free;

typedef struct Pool {
    // For each number of blocks, the memory that is free.
    Free *free_memory[SMALL_BLOCKS + 1];
    // The rest of the last piece that came from the system.
    char *piece;
    size_t piece_size;
    size_t next_size;
    // For the pools of the threads that ended.
    struct Pool *next;
} Pool;

static OWN Pool pool = {.next_size = 1 << 12};

static void *new_memory(size_t size) {
    if (pool.piece_size < size) {
        // At most 256 bytes of the old piece are lost. The next pieces are larger and larger, so a
        // small program stays small.
        pool.piece = malloc(pool.next_size);
        if (pool.piece == NULL) {
            no_memory();
        }
        pool.piece_size = pool.next_size;
        if (pool.next_size < LARGEST_PIECE) {
            pool.next_size *= 2;
        }
    }
    void *memory = pool.piece;
    pool.piece += size;
    pool.piece_size -= size;
    return memory;
}

// At most `SMALL_BLOCKS` blocks.
static void *take_blocks(size_t blocks) {
    Free *memory = pool.free_memory[blocks];
    if (memory == NULL) {
        return new_memory(blocks * BLOCK);
    }
    pool.free_memory[blocks] = memory->next;
    return memory;
}

static void give_blocks(void *data, size_t blocks) {
    Free *memory = data;
    memory->next = pool.free_memory[blocks];
    pool.free_memory[blocks] = memory;
}

static bool is_small(int64_t capacity) { return has_pool && capacity <= SMALL_BLOCKS * BLOCK; }

static void end_text(Text *text) {
    if (text->capacity == 0) {
        return;
    }
    forget(text->data);
    if (is_small(text->capacity)) {
        give_blocks(text->data, (size_t)text->capacity / BLOCK);
    } else {
        free(text->data);
    }
}

// Gives a text more memory.
static void grow_text(Text *text, int64_t length) {
    // A multiple of `BLOCK`.
    int64_t capacity = length <= BLOCK ? BLOCK : (length * 2 + BLOCK - 1) / BLOCK * BLOCK;
    char *data;
    if (text->capacity > 0 && !is_small(text->capacity)) {
        forget(text->data);
        data = realloc(text->data, (size_t)capacity);
    } else {
        data = is_small(capacity) ? take_blocks((size_t)capacity / BLOCK) : malloc((size_t)capacity);
        if (data != NULL && text->length > 0) {
            memcpy(data, text->data, (size_t)text->length);
        }
        end_text(text);
    }
    if (data == NULL) {
        no_memory();
    }
#ifdef ROB_THREADS
    // Another thread can have freed the text that this one read there.
    forget(data);
#endif
    text->data = data;
    text->capacity = capacity;
}

static __attribute__((noinline)) void grow_for(Text *text, int64_t more) {
    int64_t length;
    if (__builtin_add_overflow(text->length, more, &length) || length > INT64_MAX / 2) {
        no_memory();
    }
    grow_text(text, length);
}

// Makes a place for `more` bytes at the end, more than 0, and gives it.
static inline char *place_for(Text *text, int64_t more) {
    if (more > text->capacity - text->length) {
        grow_for(text, more);
    }
    return text->data + text->length;
}

char *rob_text_place(Text *text, int64_t more) { return place_for(text, more); }

void rob_text_add(Text *text, const Text *more) {
    if (more->length == 0) {
        return;
    }
    // `more` can be `text` itself, so its data is read after.
    char *place = place_for(text, more->length);
    int64_t length = more->length;
    memcpy(place, more->data, (size_t)length);
    text->length += length;
}

static void add_c(Text *text, char *more, int64_t length) {
    Text part = {more, length, 0};
    rob_text_add(text, &part);
}

void rob_text_add_int(Text *text, int64_t value) {
    char digits[20]; // enough for the smallest number and its sign
    char *start = digits + sizeof digits;
    // The opposite of the smallest number does not fit in an `int64_t`.
    uint64_t rest = value < 0 ? -(uint64_t)value : (uint64_t)value;
    do {
        *--start = (char)('0' + rest % 10);
        rest /= 10;
    } while (rest > 0);
    if (value < 0) {
        *--start = '-';
    }
    add_c(text, start, digits + sizeof digits - start);
}

void rob_text_add_char(Text *text, uint32_t c) {
    char bytes[4];
    int64_t length;
    if (c < 0x80) {
        bytes[0] = (char)c;
        length = 1;
    } else if (c < 0x800) {
        bytes[0] = (char)(0xC0 | c >> 6);
        bytes[1] = (char)(0x80 | (c & 0x3F));
        length = 2;
    } else if (c < 0x10000) {
        bytes[0] = (char)(0xE0 | c >> 12);
        bytes[1] = (char)(0x80 | (c >> 6 & 0x3F));
        bytes[2] = (char)(0x80 | (c & 0x3F));
        length = 3;
    } else {
        bytes[0] = (char)(0xF0 | c >> 18);
        bytes[1] = (char)(0x80 | (c >> 12 & 0x3F));
        bytes[2] = (char)(0x80 | (c >> 6 & 0x3F));
        bytes[3] = (char)(0x80 | (c & 0x3F));
        length = 4;
    }
    add_c(text, bytes, length);
}

// The fewest digits that give the same number when they are read again: `0.1`, `100.0`, `1.0e21`.
static void add_real(Text *text, double value, bool is_float) {
    if (isnan(value)) {
        add_c(text, "NaN", 3);
        return;
    }
    if (isinf(value)) {
        add_c(text, value < 0 ? "-Infinity" : "Infinity", value < 0 ? 9 : 8);
        return;
    }
    char digits[40];
    for (int count = 0; count < 17; count++) {
        snprintf(digits, sizeof digits, "%.*e", count, value);
        if (is_float ? strtof(digits, NULL) == (float)value : strtod(digits, NULL) == value) {
            break;
        }
    }
    // `digits` is like `-1.25e+02`.
    char *mark = strchr(digits, 'e');
    int power = atoi(mark + 1);
    char *first = digits;
    if (*first == '-') {
        add_c(text, "-", 1);
        first++;
    }
    int count = 0;
    char all[20];
    for (char *c = first; c < mark; c++) {
        if (*c != '.') {
            all[count++] = *c;
        }
    }
    if (power < -5 || power >= 16) {
        add_c(text, all, 1);
        add_c(text, ".", 1);
        add_c(text, count > 1 ? all + 1 : "0", count > 1 ? count - 1 : 1);
        add_c(text, "e", 1);
        rob_text_add_int(text, power);
        return;
    }
    if (power < 0) {
        add_c(text, "0.", 2);
        add_c(text, "0000", -power - 1);
        add_c(text, all, count);
        return;
    }
    for (int i = 0; i <= power; i++) {
        add_c(text, i < count ? &all[i] : "0", 1);
    }
    add_c(text, ".", 1);
    if (count > power + 1) {
        add_c(text, all + power + 1, count - power - 1);
    } else {
        add_c(text, "0", 1);
    }
}

void rob_text_add_double(Text *text, double value) { add_real(text, value, false); }

void rob_text_add_float(Text *text, float value) { add_real(text, value, true); }

void rob_text_free(Text *text) { end_text(text); }

// Negative if `a` comes first, 0 if they are the same. The order of UTF-8 bytes is the one of the
// characters.
int32_t rob_text_compare(const Text *a, const Text *b) {
    int64_t length = a->length < b->length ? a->length : b->length;
    int order = length == 0 ? 0 : memcmp(a->data, b->data, (size_t)length);
    if (order != 0) {
        return order < 0 ? -1 : 1;
    }
    return (a->length > b->length) - (a->length < b->length);
}

// Mixes a number with a hash.
void rob_hash_add(uint64_t *hash, int64_t value) {
    uint64_t mixed = (*hash ^ (uint64_t)value) * UINT64_C(0x9E3779B97F4A7C15);
    *hash = mixed ^ mixed >> 32;
}

void rob_hash_add_text(uint64_t *hash, const Text *text) {
    // 8 bytes at a time.
    int64_t done = 0;
    for (; text->length - done >= 8; done += 8) {
        int64_t part;
        memcpy(&part, text->data + done, 8);
        rob_hash_add(hash, part);
    }
    uint64_t rest = 0;
    for (; done < text->length; done++) {
        rest = rest << 8 | (unsigned char)text->data[done];
    }
    rob_hash_add(hash, (int64_t)rest);
    rob_hash_add(hash, text->length);
}

// Without another thread, nothing else writes at the same time.
#if defined(__GLIBC__) && !defined(ROB_THREADS)
#define write_bytes fwrite_unlocked
#else
#define write_bytes fwrite
#endif

void rob_print(const Text *text) {
    if (text->length > 0) {
        write_bytes(text->data, 1, (size_t)text->length, stdout);
    }
}

void rob_print_line(const Text *text) {
#ifdef ROB_THREADS
    // The lines of two threads do not mix.
    flockfile(stdout);
#endif
    rob_print(text);
    write_bytes("\n", 1, 1, stdout);
#ifdef ROB_THREADS
    funlockfile(stdout);
#endif
}

void rob_print_error(const Text *text) {
    // Both can go to the same place: they stay in their order.
    fflush(stdout);
#ifdef ROB_THREADS
    flockfile(stderr);
#endif
    fwrite(text->data, 1, (size_t)text->length, stderr);
    fputc('\n', stderr);
#ifdef ROB_THREADS
    funlockfile(stderr);
#endif
}

// Before each object that has its own memory: how many owners it has, and how many handles keep the
// memory. All the owners count for one handle, so the last one destroys the object, then lets the
// memory go. An object with a single owner never changes the first number.
typedef struct {
    int64_t owners;
    int32_t handles;
    // The number of blocks of 16 bytes, or 0 if the memory comes from `malloc`.
    int32_t blocks;
} Counts;

static Counts *counts_of(void *object) { return (Counts *)object - 1; }

void *rob_new(int64_t size) {
    size_t blocks = (sizeof(Counts) + (size_t)size + BLOCK - 1) / BLOCK;
    Counts *counts;
    if (!has_pool || blocks > SMALL_BLOCKS) {
        blocks = 0;
        counts = malloc(sizeof(Counts) + (size_t)size);
        if (counts == NULL) {
            no_memory();
        }
    } else {
        counts = take_blocks(blocks);
    }
    *counts = (Counts){.owners = 1, .handles = 1, .blocks = (int32_t)blocks};
    return counts + 1;
}

// One more `weak` handle.
void rob_watch(void *object) {
#ifdef ROB_THREADS
    int32_t before = __atomic_fetch_add(&counts_of(object)->handles, 1, __ATOMIC_RELAXED);
#else
    int32_t before = counts_of(object)->handles++;
#endif
    if (before == INT32_MAX) {
        no_memory();
    }
}

// Whether this handle was the last one.
static bool leaves_last(Counts *counts) {
#ifdef ROB_THREADS
    // Nobody can make another handle from the last one, except its owner.
    return __atomic_load_n(&counts->handles, __ATOMIC_ACQUIRE) == 1 ||
           __atomic_sub_fetch(&counts->handles, 1, __ATOMIC_ACQ_REL) == 0;
#else
    return --counts->handles == 0;
#endif
}

// Lets the memory go, once nothing in it can be used.
void rob_free(void *object) {
    if (object == NULL || !leaves_last(counts_of(object))) {
        return;
    }
    Counts *counts = counts_of(object);
    if (counts->blocks == 0) {
        free(counts);
        return;
    }
    give_blocks(counts, (size_t)counts->blocks);
}

// The memory of a field that contains the type of its own object. It has one owner, which knows its
// size, so nothing is written before it.
void *rob_new_field(int64_t size) {
    if (is_small(size)) {
        return take_blocks(((size_t)size + BLOCK - 1) / BLOCK);
    }
    void *field = malloc((size_t)size);
    if (field == NULL) {
        no_memory();
    }
    return field;
}

void rob_free_field(void *field, int64_t size) {
    if (is_small(size)) {
        give_blocks(field, ((size_t)size + BLOCK - 1) / BLOCK);
    } else {
        free(field);
    }
}

typedef struct {
    void *object;
    bool (*destroy)(void *object);
} Ending;

// The objects that wait for their end.
static OWN Ending *endings = NULL;
static OWN size_t ending_count = 0;
static OWN size_t ending_capacity = 0;
static OWN bool is_ending = false;

// Destroys an object. Those that it owns wait until it is done: a chain of a million objects would
// need too many calls inside each other.
void rob_end(void *object, bool (*destroy)(void *object)) {
    if (is_ending) {
        if (ending_count == ending_capacity) {
            ending_capacity = ending_capacity * 2 + 16;
            endings = realloc(endings, ending_capacity * sizeof(Ending));
            if (endings == NULL) {
                no_memory();
            }
        }
        endings[ending_count++] = (Ending){object, destroy};
        return;
    }
    is_ending = true;
    // The others wait for an object whose own `drop` is running.
    size_t before = ending_count;
    destroy(object);
    while (ending_count > before) {
        Ending next = endings[--ending_count];
        next.destroy(next.object);
    }
    is_ending = false;
}

// Before the `drop` that the program writes. What it destroys does not wait. After a panic in the
// middle of an end, a server cannot go on.
int32_t rob_drop_starts(void) {
    int32_t before = is_ending ? 1 : 0;
    is_ending = false;
#ifdef ROB_SERVER
    before |= rob_has_taken ? 2 : 0;
    rob_has_taken = true;
#endif
    return before;
}

#if defined(ROB_SERVER) && defined(_WIN32)
// LLVM and MinGW have two ways to give a variable to each thread.
void rob_take(void) { rob_has_taken = true; }
#endif

void rob_drop_ends(int32_t before) {
    is_ending = (before & 1) != 0;
#ifdef ROB_SERVER
    rob_has_taken = (before & 2) != 0;
#endif
}

// The start of a lambda. What it keeps follows.
typedef struct {
    void *code;
    // NULL if there is nothing to destroy.
    bool (*destroy)(void *lambda);
} Lambda;

void rob_lambda_end(Lambda *lambda) {
    if (lambda != NULL && lambda->destroy != NULL) {
        rob_end(lambda, lambda->destroy);
    }
}

// Threads

int64_t rob_time_after(int64_t millis) {
    struct timespec now;
    clock_gettime(CLOCK_MONOTONIC, &now);
    int64_t start = (int64_t)now.tv_sec * 1000000000 + now.tv_nsec;
    int64_t end;
    millis = millis > 0 ? millis : 0;
    if (__builtin_mul_overflow(millis, 1000000, &end) ||
        __builtin_add_overflow(start, end, &end)) {
        return INT64_MAX;
    }
    return end;
}

static struct timespec time_of(int64_t nanos) {
    return (struct timespec){.tv_sec = nanos / 1000000000, .tv_nsec = nanos % 1000000000};
}

// The end of a `Mutex`.
typedef struct {
    // 0 if it is free, 1 if a thread has it, 2 if others can wait for it.
    int32_t state;
    // How many threads wait for a change of the content. The one that has the lock changes it.
    int32_t watchers;
} Lock;

#ifdef ROB_THREADS

// A `Mutex` is small, and can move while nobody uses it. So the threads that wait are in these
// lists, by the address of the lock that they wait for. Nobody reads a lock from its address once
// it is free: its last owner could have destroyed it.
typedef struct Waiter {
    struct Waiter *next;
    const Lock *lock;
    bool is_for_change;
    bool is_awake;
    pthread_cond_t wake;
} Waiter;

typedef struct {
    pthread_mutex_t mutex;
    Waiter *first;
} Waiters;

enum { LISTS = 64, TRIES = 100 };

static Waiters lists[LISTS] = {[0 ... LISTS - 1] = {PTHREAD_MUTEX_INITIALIZER, NULL}};

static Waiters *list_of(const Lock *lock) {
    uint64_t hash = (uint64_t)(uintptr_t)lock * UINT64_C(0x9E3779B97F4A7C15);
    return &lists[hash >> 58];
}

// Waits in a list, which is locked. Negative: without a limit of time. False if it was too long.
static bool sleep_in(Waiters *list, const Lock *lock, bool is_for_change, int64_t end) {
    Waiter self = {.lock = lock, .is_for_change = is_for_change};
    pthread_condattr_t clock;
    pthread_condattr_init(&clock);
#if !defined(__APPLE__) && !defined(_WIN32)
    pthread_condattr_setclock(&clock, CLOCK_MONOTONIC);
#endif
    pthread_cond_init(&self.wake, &clock);
    pthread_condattr_destroy(&clock);
    Waiter **last = &list->first;
    while (*last != NULL) {
        last = &(*last)->next;
    }
    *last = &self;
    while (!self.is_awake) {
        if (end < 0) {
            pthread_cond_wait(&self.wake, &list->mutex);
            continue;
        }
        int64_t now = rob_time_after(0);
        if (now >= end) {
            break;
        }
#if defined(__APPLE__) || defined(_WIN32)
        struct timespec rest = time_of(end - now);
        pthread_cond_timedwait_relative_np(&self.wake, &list->mutex, &rest);
#else
        struct timespec until = time_of(end);
        pthread_cond_timedwait(&self.wake, &list->mutex, &until);
#endif
    }
    if (!self.is_awake) {
        Waiter **at = &list->first;
        while (*at != &self) {
            at = &(*at)->next;
        }
        *at = self.next;
    }
    pthread_cond_destroy(&self.wake);
    return self.is_awake;
}

// Wakes the first thread that waits for this, or all of them.
static void wake(Waiters *list, const Lock *lock, bool is_for_change, bool is_all) {
    Waiter **at = &list->first;
    while (*at != NULL) {
        Waiter *waiter = *at;
        if (waiter->lock != lock || waiter->is_for_change != is_for_change) {
            at = &waiter->next;
            continue;
        }
        *at = waiter->next;
        waiter->is_awake = true;
        // It cannot leave before the list is free.
        pthread_cond_signal(&waiter->wake);
        if (!is_all) {
            return;
        }
    }
}

static bool try_lock(Lock *lock) {
    int32_t is_free = 0;
    return __atomic_load_n(&lock->state, __ATOMIC_RELAXED) == 0 &&
           __atomic_compare_exchange_n(&lock->state, &is_free, 1, false, __ATOMIC_ACQUIRE,
                                       __ATOMIC_RELAXED);
}

// This thread can receive texts from the others.
static void see_others(void) {
    last_place.data = NULL;
    last_end.data = NULL;
}

static void count_lock(int32_t more) {
#ifdef ROB_SERVER
    locks += more;
#else
    (void)more;
#endif
}

void rob_lock(Lock *lock) {
    see_others();
    count_lock(1);
    // Most locks are free again very soon.
    for (int i = 0; i < TRIES; i++) {
        if (try_lock(lock)) {
            return;
        }
#if defined(__x86_64__) || defined(__i386__)
        __builtin_ia32_pause();
#elif defined(__aarch64__)
        __asm__ volatile("yield");
#endif
    }
    Waiters *list = list_of(lock);
    pthread_mutex_lock(&list->mutex);
    while (__atomic_exchange_n(&lock->state, 2, __ATOMIC_ACQUIRE) != 0) {
        sleep_in(list, lock, false, -1);
    }
    pthread_mutex_unlock(&list->mutex);
}

void rob_unlock(Lock *lock, bool has_changed) {
    count_lock(-1);
    bool is_watched = has_changed && lock->watchers > 0;
    bool is_wanted = __atomic_exchange_n(&lock->state, 0, __ATOMIC_RELEASE) == 2;
    if (!is_watched && !is_wanted) {
        return;
    }
    Waiters *list = list_of(lock);
    pthread_mutex_lock(&list->mutex);
    if (is_watched) {
        wake(list, lock, true, true);
    }
    if (is_wanted) {
        wake(list, lock, false, false);
    }
    pthread_mutex_unlock(&list->mutex);
}

// Unlocks until another thread changes the content. False once it is too late.
bool rob_wait(Lock *lock, int64_t end) {
    Waiters *list = list_of(lock);
    lock->watchers++;
    pthread_mutex_lock(&list->mutex);
    if (__atomic_exchange_n(&lock->state, 0, __ATOMIC_RELEASE) == 2) {
        wake(list, lock, false, false);
    }
    bool has_time = sleep_in(list, lock, true, end);
    pthread_mutex_unlock(&list->mutex);
    count_lock(-1);
    rob_lock(lock);
    lock->watchers--;
    return has_time;
}

// One owner more, if there is still one.
bool rob_join_owners(void *object) {
    int64_t *owners = &counts_of(object)->owners;
    int64_t count = __atomic_load_n(owners, __ATOMIC_RELAXED);
    while (count > 0) {
        if (__atomic_compare_exchange_n(owners, &count, count + 1, true, __ATOMIC_ACQUIRE,
                                        __ATOMIC_RELAXED)) {
            return true;
        }
    }
    return false;
}

typedef struct {
    pthread_t thread;
    Lambda *work;
    bool (*run)(Lambda *work, void *result);
    _Alignas(16) char result[];
} Task;

// What the threads that ended had, for the next ones.
static Pool *old_pools = NULL;
static pthread_mutex_t old_pools_mutex = PTHREAD_MUTEX_INITIALIZER;

static void take_pool(void) {
    pthread_mutex_lock(&old_pools_mutex);
    Pool *old = old_pools;
    if (old != NULL) {
        old_pools = old->next;
        pool = *old;
    }
    pthread_mutex_unlock(&old_pools_mutex);
    free(old);
}

static void give_pool(void) {
    Pool *old = malloc(sizeof(Pool));
    if (old == NULL) {
        return;
    }
    *old = pool;
    pthread_mutex_lock(&old_pools_mutex);
    old->next = old_pools;
    old_pools = old;
    pthread_mutex_unlock(&old_pools_mutex);
}

static void *run_task(void *data) {
    Task *task = data;
    watch_stack();
    take_pool();
    task->run(task->work, task->result);
    rob_lambda_end(task->work);
    free(endings);
    give_pool();
    leave_stack();
    return NULL;
}

Task *rob_spawn(Lambda *work, bool (*run)(Lambda *work, void *result), int64_t size) {
    Task *task = aligned_alloc(16, (sizeof(Task) + (size_t)size + 15) / 16 * 16);
    if (task == NULL) {
        no_memory();
    }
    task->work = work;
    task->run = run;
    int error = pthread_create(&task->thread, NULL, run_task, task);
    if (error != 0) {
        stop_alone();
        fflush(stdout);
        fprintf(stderr, "panic: cannot start a thread: %s\n", strerror(error));
        exit(101);
    }
    return task;
}

void *rob_join(Task *task) {
    pthread_join(task->thread, NULL);
    see_others();
    return task->result;
}

void rob_task_free(Task *task) { free(task); }

// The threads of the parallel loops. They stay for the next loop, and each one that comes to a loop
// calls two others. So a loop that ends at once does not wait for them.

typedef struct Worker {
    // The turn that stopped it.
    int64_t stop;
    void *state;
    int64_t size;
    struct Worker *next;
} Worker;

// A loop that is running. The turns go out in their order, by packets: the first ones are large, and
// the last ones small, so that all the threads end together.
typedef struct {
    int64_t (*run)(void *state, int64_t first, int64_t end);
    void (*share)(void *state, const void *frame);
    const void *frame;
    int64_t size;
    // The workers that a turn stopped.
    Worker *stopped;
    // On their own lines of memory: all the threads change them.
    _Alignas(64) int64_t next;
    // The first turn that stopped the loop, or `end`.
    _Alignas(64) int64_t stop;
} Loop;

static struct {
    pthread_mutex_t mutex;
    pthread_cond_t called;
    pthread_cond_t left;
    // Each call wakes one thread.
    int32_t calls;
    int32_t idle;
    int32_t threads;
    // With the one that starts the loop. 0 if it is not known yet.
    int32_t most;
    int32_t inside;
    // Only one loop at a time uses the crew. The others do their turns alone.
    bool is_busy;
    Loop *loop;
} crew = {.mutex = PTHREAD_MUTEX_INITIALIZER,
          .called = PTHREAD_COND_INITIALIZER,
          .left = PTHREAD_COND_INITIALIZER};

// A loop inside a turn does its turns alone: all the threads already work.
static OWN bool is_in_turn = false;

static int32_t count_processors(void) {
#if defined(_WIN32)
    DWORD count = GetActiveProcessorCount(ALL_PROCESSOR_GROUPS);
    return count > 1 ? (int32_t)count : 1;
#else
#if defined(__linux__)
    // The program can be limited to some of them.
    cpu_set_t set;
    if (sched_getaffinity(0, sizeof(set), &set) == 0) {
        return CPU_COUNT(&set);
    }
#endif
    long count = sysconf(_SC_NPROCESSORS_ONLN);
    return count > 1 ? (int32_t)count : 1;
#endif
}

static bool take_turns(Loop *loop, int64_t *first, int64_t *end) {
    int64_t at = __atomic_load_n(&loop->next, __ATOMIC_RELAXED);
    int64_t size;
    do {
        // What comes after a turn that failed is of no use.
        int64_t rest = __atomic_load_n(&loop->stop, __ATOMIC_RELAXED) - at;
        if (rest <= 0) {
            return false;
        }
        size = rest / (4 * (int64_t)crew.most);
        size = size > 0 ? size : 1;
    } while (!__atomic_compare_exchange_n(&loop->next, &at, at + size, true, __ATOMIC_RELAXED,
                                          __ATOMIC_RELAXED));
    *first = at;
    *end = at + size;
    return true;
}

static void work(Loop *loop, Worker *self) {
    int64_t first, end;
    while (take_turns(loop, &first, &end)) {
        int64_t stop = loop->run(self->state, first, end);
        if (stop == end) {
            continue;
        }
        // The next packets are after this one. Those before are in the other threads, which end them:
        // so the loop always gives the error of the same turn.
        self->stop = stop;
        pthread_mutex_lock(&crew.mutex);
        self->next = loop->stopped;
        loop->stopped = self;
        if (stop < loop->stop) {
            __atomic_store_n(&loop->stop, stop, __ATOMIC_RELAXED);
        }
        pthread_mutex_unlock(&crew.mutex);
        return;
    }
}

static void *work_with_crew(void *data);

// The mutex is locked.
static void call_workers(int32_t count) {
    for (; count > 0; count--) {
        if (crew.idle > 0) {
            crew.idle--;
            crew.calls++;
            pthread_cond_signal(&crew.called);
            continue;
        }
        pthread_t thread;
        // If the system refuses, the others do the work.
        if (crew.threads + 1 >= crew.most ||
            pthread_create(&thread, NULL, work_with_crew, NULL) != 0) {
            return;
        }
        pthread_detach(thread);
        crew.threads++;
    }
}

static void *work_with_crew(void *data) {
    (void)data;
    static OWN Worker self;
    is_in_turn = true;
    watch_stack();
    pthread_mutex_lock(&crew.mutex);
    while (true) {
        Loop *loop = crew.loop;
        if (loop != NULL && __atomic_load_n(&loop->next, __ATOMIC_RELAXED) <
                                __atomic_load_n(&loop->stop, __ATOMIC_RELAXED)) {
            crew.inside++;
            call_workers(2);
            pthread_mutex_unlock(&crew.mutex);
            if (self.size < loop->size) {
                free(self.state);
                self.size = loop->size;
                self.state = malloc((size_t)self.size);
                if (self.state == NULL) {
                    no_memory();
                }
            }
            see_others();
            loop->share(self.state, loop->frame);
            work(loop, &self);
            pthread_mutex_lock(&crew.mutex);
            if (--crew.inside == 0) {
                pthread_cond_signal(&crew.left);
            }
        }
        crew.idle++;
        while (crew.calls == 0) {
            pthread_cond_wait(&crew.called, &crew.mutex);
        }
        crew.calls--;
    }
}

// Does the turns from `first` to `end`. `state` is the one of this thread. `rob_codegen` says what
// the three functions do.
void rob_parallel(int64_t first, int64_t end, void *frame, void *state, int64_t size,
                  int64_t (*run)(void *state, int64_t first, int64_t end),
                  void (*share)(void *state, const void *frame),
                  void (*settle)(void *state, void *frame, bool is_first)) {
    if (first >= end) {
        return;
    }
    bool has_crew = false;
    if (!is_in_turn && end - first > 1) {
        pthread_mutex_lock(&crew.mutex);
        if (crew.most == 0) {
            crew.most = count_processors();
        }
        has_crew = crew.most > 1 && !crew.is_busy;
        crew.is_busy |= has_crew;
        pthread_mutex_unlock(&crew.mutex);
    }
    bool was_in_turn = is_in_turn;
    is_in_turn = true;
    if (!has_crew) {
        run(frame, first, end);
        is_in_turn = was_in_turn;
        return;
    }
    Loop loop = {.run = run,
                 .share = share,
                 .frame = frame,
                 .size = size,
                 .next = first,
                 .stop = end};
    Worker self = {.state = state};
#ifdef ROB_SERVER
    // A panic must not leave this function while the others use its loop: it ends the program.
    jmp_buf *was_answering = answering;
    answering = NULL;
#endif
    share(state, frame);
    pthread_mutex_lock(&crew.mutex);
    crew.loop = &loop;
    call_workers(1);
    pthread_mutex_unlock(&crew.mutex);
    work(&loop, &self);
    pthread_mutex_lock(&crew.mutex);
    crew.loop = NULL;
    while (crew.inside > 0) {
        pthread_cond_wait(&crew.left, &crew.mutex);
    }
    pthread_mutex_unlock(&crew.mutex);
    see_others();
#ifdef ROB_SERVER
    answering = was_answering;
#endif
    for (Worker *worker = loop.stopped; worker != NULL; worker = worker->next) {
        settle(worker->state, frame, worker->stop == loop.stop);
    }
    pthread_mutex_lock(&crew.mutex);
    crew.is_busy = false;
    pthread_mutex_unlock(&crew.mutex);
    is_in_turn = was_in_turn;
}

#else

// Nobody else can change the content.
bool rob_wait(Lock *lock, int64_t end) {
    (void)lock;
    fflush(stdout);
    if (end < 0) {
        fputs("panic: this 'getMutWhen' waits without end: no other thread can change the content\n",
              stderr);
        exit(101);
    }
    int64_t rest;
    while ((rest = end - rob_time_after(0)) > 0) {
        struct timespec time = time_of(rest);
        nanosleep(&time, NULL);
    }
    return false;
}

#endif

// Texts. A position counts the characters before it.

static bool starts_character(char c) { return ((unsigned char)c & 0xC0) != 0x80; }

// Most texts only have characters of one byte, so many of them are read at once.
enum { STEP = 64 };

static int64_t count_step(const char *data) {
    uint64_t words[STEP / 8];
    memcpy(words, data, STEP);
    uint64_t all = 0;
    for (size_t i = 0; i < STEP / 8; i++) {
        all |= words[i];
    }
    if ((all & UINT64_C(0x8080808080808080)) == 0) {
        return STEP;
    }
    int64_t count = 0;
    for (size_t i = 0; i < STEP; i++) {
        count += starts_character(data[i]);
    }
    return count;
}

static int64_t count_characters(const char *data, int64_t length) {
    int64_t count = 0;
    int64_t i = 0;
    for (; length - i >= STEP; i += STEP) {
        count += count_step(data + i);
    }
    for (; i < length; i++) {
        count += starts_character(data[i]);
    }
    return count;
}

// Where the character at `wanted` starts, in bytes. The end of the text is after the last character.
// -1 if there is no such character.
static int64_t place_of_character(const Text *text, int64_t wanted) {
    const char *data = text->data;
    Position at = last_place;
    if (at.data != data || at.bytes > text->length || at.characters - wanted > wanted) {
        at = (Position){data, 0, 0};
    }
    while (at.characters > wanted) {
        // `at` starts a character, so the one before ends here.
        do {
            at.bytes--;
        } while (!starts_character(data[at.bytes]));
        at.characters--;
    }
    while (text->length - at.bytes >= STEP) {
        int64_t count = count_step(data + at.bytes);
        if (count > wanted - at.characters) {
            break;
        }
        at.bytes += STEP;
        at.characters += count;
    }
    // The last step can end inside a character, which was counted.
    while (at.bytes < text->length &&
           (at.characters < wanted || !starts_character(data[at.bytes]))) {
        at.characters += starts_character(data[at.bytes]);
        at.bytes++;
    }
    if (at.characters < wanted) {
        return -1;
    }
    if (text->length >= STEP) {
        last_place = at;
    }
    return at.bytes;
}

int64_t rob_text_length(const Text *text) {
    if (text->length < STEP) {
        return count_characters(text->data, text->length);
    }
    Position from = last_end;
    if (from.data != text->data || from.bytes > text->length) {
        from = (Position){text->data, 0, 0};
    }
    from.characters += count_characters(from.data + from.bytes, text->length - from.bytes);
    from.bytes = text->length;
    last_end = from;
    return from.characters;
}

// Where `part` starts from `from`, in bytes, or -1.
static int64_t find(const Text *text, const Text *part, int64_t from) {
    if (part->length == 0) {
        return from;
    }
    while (part->length <= text->length - from) {
        size_t rest = (size_t)(text->length - from - part->length + 1);
        char *found = memchr(text->data + from, part->data[0], rest);
        if (found == NULL) {
            return -1;
        }
        from = found - text->data;
        if (memcmp(found, part->data, (size_t)part->length) == 0) {
            return from;
        }
        from++;
    }
    return -1;
}

// -1 if it is not there.
int64_t rob_text_find(const Text *text, const Text *part) {
    int64_t found = find(text, part, 0);
    return found < 0 ? -1 : count_characters(text->data, found);
}

bool rob_text_starts(const Text *text, const Text *part) {
    return part->length == 0 ||
           (part->length <= text->length &&
            memcmp(text->data, part->data, (size_t)part->length) == 0);
}

bool rob_text_ends(const Text *text, const Text *part) {
    int64_t from = text->length - part->length;
    return part->length == 0 ||
           (from >= 0 && memcmp(text->data + from, part->data, (size_t)part->length) == 0);
}

// Adds a part of a text to `to`. False if there is no such part.
bool rob_text_part(Text *to, const Text *text, int32_t start, int32_t end) {
    if (start < 0 || end < start) {
        return false;
    }
    // If the last count found one byte for each character, the places are known.
    if (last_end.data == text->data && last_end.bytes == text->length &&
        last_end.characters == text->length && text->length > 0) {
        if (end > text->length) {
            return false;
        }
        add_c(to, text->data + start, end - start);
        return true;
    }
    int64_t first = place_of_character(text, start);
    int64_t last = first < 0 ? -1 : place_of_character(text, end);
    if (last < 0) {
        return false;
    }
    add_c(to, text->data + first, last - first);
    return true;
}

// Reads the character at `at`, and gives how many bytes it has.
static int64_t read_character(const char *at, uint32_t *c) {
    const unsigned char *bytes = (const unsigned char *)at;
    if (bytes[0] < 0x80) {
        *c = bytes[0];
        return 1;
    }
    int64_t size = bytes[0] < 0xE0 ? 2 : bytes[0] < 0xF0 ? 3 : 4;
    *c = bytes[0] & (0xFFu >> (size + 1));
    for (int64_t i = 1; i < size; i++) {
        *c = *c << 6 | (bytes[i] & 0x3F);
    }
    return size;
}

// The property `White_Space` of Unicode.
bool rob_char_is_space(uint32_t c) {
    if (c < 0x80) {
        return c == ' ' || (c >= 9 && c <= 13);
    }
    return c == 0x85 || c == 0xA0 || c == 0x1680 ||
           (c >= 0x2000 && c <= 0x200A) || c == 0x2028 || c == 0x2029 || c == 0x202F ||
           c == 0x205F || c == 0x3000;
}

void rob_text_trim(Text *to, const Text *text, bool at_start, bool at_end) {
    int64_t first = 0;
    int64_t end = text->length;
    uint32_t c;
    while (at_start && first < end) {
        int64_t size = read_character(text->data + first, &c);
        if (!rob_char_is_space(c)) {
            break;
        }
        first += size;
    }
    while (at_end && end > first) {
        int64_t last = end - 1;
        while (!starts_character(text->data[last])) {
            last--;
        }
        read_character(text->data + last, &c);
        if (!rob_char_is_space(c)) {
            break;
        }
        end = last;
    }
    add_c(to, text->data + first, end - first);
}

// An empty `old` is before each character and at the end, as in Java.
void rob_text_replace(Text *to, const Text *text, const Text *old, const Text *new) {
    int64_t from = 0;
    for (;;) {
        int64_t found = find(text, old, from);
        if (found < 0) {
            break;
        }
        add_c(to, text->data + from, found - from);
        rob_text_add(to, new);
        from = found + old->length;
        if (old->length == 0) {
            if (from == text->length) {
                break;
            }
            uint32_t c;
            int64_t size = read_character(text->data + from, &c);
            add_c(to, text->data + from, size);
            from += size;
        }
    }
    add_c(to, text->data + from, text->length - from);
}

void rob_text_repeat(Text *to, const Text *text, int32_t count) {
    for (int32_t i = 0; i < count && text->length > 0; i++) {
        rob_text_add(to, text);
    }
}

void rob_text_pad(Text *to, const Text *text, int32_t width, uint32_t fill, bool is_before) {
    int64_t missing = width - rob_text_length(text);
    if (!is_before) {
        rob_text_add(to, text);
    }
    for (int64_t i = 0; i < missing; i++) {
        rob_text_add_char(to, fill);
    }
    if (is_before) {
        rob_text_add(to, text);
    }
}

// Reads an integer of this number of bits. False if the text is something else.
bool rob_text_to_integer(const Text *text, int32_t bits, int64_t *result) {
    bool is_negative = text->length > 0 && text->data[0] == '-';
    int64_t i = text->length > 0 && (is_negative || text->data[0] == '+');
    if (i == text->length) {
        return false;
    }
    // The smallest number has no opposite, so all the numbers are negative here.
    int64_t value = 0;
    for (; i < text->length; i++) {
        char c = text->data[i];
        if (c < '0' || c > '9' || __builtin_mul_overflow(value, 10, &value) ||
            __builtin_sub_overflow(value, c - '0', &value)) {
            return false;
        }
    }
    if (!is_negative && __builtin_sub_overflow(0, value, &value)) {
        return false;
    }
    int64_t largest = bits == 64 ? INT64_MAX : (INT64_C(1) << (bits - 1)) - 1;
    *result = value;
    return value <= largest && value >= -largest - 1;
}

static bool is(const char *data, int64_t length, const char *other) {
    return length == (int64_t)strlen(other) && memcmp(data, other, (size_t)length) == 0;
}

// Skips digits. False if there are none.
static bool skip_digits(const Text *text, int64_t *i) {
    int64_t first = *i;
    while (*i < text->length && text->data[*i] >= '0' && text->data[*i] <= '9') {
        ++*i;
    }
    return *i > first;
}

// Reads what `toString()` writes, and `12`, `+1.5` or `1e9`. `strtod` alone accepts more.
bool rob_text_to_double(const Text *text, double *result) {
    int64_t i = text->length > 0 && (text->data[0] == '-' || text->data[0] == '+');
    if (is(text->data, text->length, "NaN")) {
        *result = NAN;
        return true;
    }
    if (text->length > 0 && is(text->data + i, text->length - i, "Infinity")) {
        *result = text->data[0] == '-' ? -INFINITY : INFINITY;
        return true;
    }
    if (!skip_digits(text, &i)) {
        return false;
    }
    if (i < text->length && text->data[i] == '.') {
        i++;
        if (!skip_digits(text, &i)) {
            return false;
        }
    }
    if (i < text->length && (text->data[i] == 'e' || text->data[i] == 'E')) {
        i++;
        i += i < text->length && (text->data[i] == '-' || text->data[i] == '+');
        if (!skip_digits(text, &i)) {
            return false;
        }
    }
    if (i != text->length) {
        return false;
    }
    char *copy = malloc((size_t)text->length + 1);
    if (copy == NULL) {
        no_memory();
    }
    memcpy(copy, text->data, (size_t)text->length);
    copy[text->length] = 0;
    *result = strtod(copy, NULL);
    free(copy);
    return true;
}

// A number with this many digits after the point.
void rob_text_add_decimals(Text *text, double value, int32_t decimals) {
    if (isnan(value) || isinf(value)) {
        rob_text_add_double(text, value);
        return;
    }
    int length = snprintf(NULL, 0, "%.*f", decimals, value);
    char *digits = length < 0 ? NULL : malloc((size_t)length + 1);
    if (digits == NULL) {
        no_memory();
    }
    snprintf(digits, (size_t)length + 1, "%.*f", decimals, value);
    add_c(text, digits, length);
    free(digits);
}

// Lists.

// A `List`. `rob_codegen` knows the order of the fields.
typedef struct {
    char *data;
    int64_t size;
    int64_t capacity; // 0 if there is no memory
} List;

// Before the elements.
typedef struct {
    // Those that `rob_end` must destroy.
    int32_t first;
    int32_t end;
    // The number of blocks of 16 bytes, or 0 if the memory comes from `malloc`.
    int64_t blocks;
} Elements;

static Elements *new_elements(size_t bytes) {
    size_t size = sizeof(Elements) + bytes;
    size_t blocks = has_pool && size <= SMALL_BLOCKS * BLOCK ? (size + BLOCK - 1) / BLOCK : 0;
    Elements *elements = blocks > 0 ? take_blocks(blocks) : malloc(size);
    if (elements == NULL) {
        no_memory();
    }
    elements->blocks = (int64_t)blocks;
    return elements;
}

void rob_list_free(void *data) {
    Elements *elements = (Elements *)data - 1;
    if (elements->blocks > 0) {
        give_blocks(elements, (size_t)elements->blocks);
    } else {
        free(elements);
    }
}

static _Noreturn void too_many(void) {
    stop_alone();
    fflush(stdout);
    fputs("panic: a collection has too many elements\n", stderr);
    exit(101);
}

// Makes room for more elements, of `width` bytes each.
void rob_list_grow(List *list, int64_t width, int64_t more) {
    int64_t size = list->size + more;
    if (size > INT32_MAX) {
        too_many();
    }
    if (size <= list->capacity) {
        return;
    }
    int64_t capacity = list->capacity * 2;
    capacity = capacity < size ? size : capacity;
    capacity = capacity < 4 && more == 1 ? 4 : capacity;
    capacity = capacity > INT32_MAX ? INT32_MAX : capacity;
    int64_t bytes;
    if (__builtin_mul_overflow(capacity, width, &bytes) || bytes > INT64_MAX / 2) {
        no_memory();
    }
    Elements *old = list->capacity == 0 ? NULL : (Elements *)(void *)list->data - 1;
    Elements *elements;
    if (old != NULL && old->blocks == 0) {
        elements = realloc(old, sizeof(Elements) + (size_t)bytes);
        if (elements == NULL) {
            no_memory();
        }
    } else {
        elements = new_elements((size_t)bytes);
        if (old != NULL) {
            memcpy(elements + 1, list->data, (size_t)(list->size * width));
            rob_list_free(list->data);
        }
    }
    list->data = (char *)(elements + 1);
    list->capacity = capacity;
}

// Destroys the elements of a list from `first`, then its memory. A list of lists of lists... does
// not need a call inside another for each of them.
void rob_list_end(List *list, int64_t first, bool (*destroy)(void *data)) {
    if (list->capacity == 0) {
        return;
    }
    if (destroy == NULL) {
        rob_list_free(list->data);
        return;
    }
    Elements *elements = (Elements *)(void *)list->data - 1;
    elements->first = (int32_t)first;
    elements->end = (int32_t)list->size;
    rob_end(list->data, destroy);
}

// Moves the elements from `at`, to make a place there or to remove one.
void rob_list_shift(List *list, int64_t width, int64_t at, bool is_new) {
    char *from = list->data + at * width;
    int64_t rest = list->size - at;
    if (is_new) {
        memmove(from + width, from, (size_t)(rest * width));
        list->size++;
    } else {
        memmove(from, from + width, (size_t)((rest - 1) * width));
        list->size--;
    }
}

// The characters of a text, in an empty list.
void rob_text_characters(List *to, const Text *text) {
    if (text->length == 0) {
        return;
    }
    rob_list_grow(to, sizeof(uint32_t), rob_text_length(text));
    uint32_t *characters = (uint32_t *)(void *)to->data;
    for (int64_t from = 0; from < text->length;) {
        from += read_character(text->data + from, &characters[to->size]);
        to->size++;
    }
}

// Moves the elements of a list to the end of another one.
void rob_list_join(List *list, List *other, int64_t width) {
    if (other->size > 0) {
        rob_list_grow(list, width, other->size);
        memcpy(list->data + list->size * width, other->data, (size_t)(other->size * width));
        list->size += other->size;
    }
    if (other->capacity > 0) {
        rob_list_free(other->data);
    }
}

_Noreturn void rob_panic_index(const char *function, int64_t index, int64_t size) {
    stop_alone();
    fflush(stdout);
    const char *plural = size == 1 ? "" : "s";
    fprintf(stderr, "panic in '%s': there is no element %" PRId64 " in a list of %" PRId64
                    " element%s\n", function, index, size, plural);
    end_panic();
}

// What a key is. `rob_codegen` uses the same numbers.
enum { KEY_OTHER = 0, KEY_TEXT = 1, KEY_INTEGER = 2, KEY_DECIMAL = 3 };

// A key to sort: a number in the same order, and where the key is. The number says everything if the
// key is one. For a text, it is made of its first bytes. So most comparisons do not read the keys.
typedef struct {
    uint64_t number;
    int32_t at;
} Key;

typedef struct {
    const char *keys;
    int64_t width;
    int32_t kind;
    int32_t (*compare)(const void *a, const void *b);
} Sort;

static uint64_t number_of(const Sort *sort, const char *key) {
    const uint64_t sign = UINT64_C(1) << 63;
    if (sort->kind == KEY_TEXT) {
        const Text *text = (const void *)key;
        uint64_t number = 0;
        for (int64_t i = 0; i < 8; i++) {
            uint8_t byte = i < text->length ? (uint8_t)text->data[i] : 0;
            number = number << 8 | byte;
        }
        return number;
    }
    if (sort->kind == KEY_INTEGER) {
        int64_t number;
        if (sort->width == 8) {
            memcpy(&number, key, 8);
        } else if (sort->width == 4) {
            int32_t small;
            memcpy(&small, key, 4);
            number = small;
        } else if (sort->width == 2) {
            int16_t small;
            memcpy(&small, key, 2);
            number = small;
        } else {
            number = *(const int8_t *)key;
        }
        return (uint64_t)number ^ sign;
    }
    if (sort->kind == KEY_DECIMAL) {
        double number;
        if (sort->width == 8) {
            memcpy(&number, key, 8);
        } else {
            float small;
            memcpy(&small, key, 4);
            number = small;
        }
        if (isnan(number)) {
            return UINT64_MAX; // after the others
        }
        number = number == 0 ? 0 : number; // -0.0 is equal to 0.0
        uint64_t bits;
        memcpy(&bits, &number, 8);
        // A negative number is before if it is larger without its sign.
        return (bits & sign) != 0 ? ~bits : bits | sign;
    }
    return 0;
}

// Whether `a`, which comes before `b` in the list, stays before.
static inline bool stays_before(const Sort *sort, const Key *a, const Key *b) {
    if (a->number != b->number) {
        return a->number < b->number;
    }
    return sort->kind >= KEY_INTEGER ||
           sort->compare(sort->keys + a->at * sort->width, sort->keys + b->at * sort->width) <= 0;
}

// Sorts each half, then puts them together. `other` is as large as `keys`.
static void sort_keys(const Sort *sort, Key *keys, Key *other, int64_t count) {
    if (count <= 16) {
        for (int64_t i = 1; i < count; i++) {
            Key key = keys[i];
            int64_t to = i;
            for (; to > 0 && !stays_before(sort, &keys[to - 1], &key); to--) {
                keys[to] = keys[to - 1];
            }
            keys[to] = key;
        }
        return;
    }
    int64_t half = count / 2;
    sort_keys(sort, keys, other, half);
    sort_keys(sort, keys + half, other, count - half);
    if (stays_before(sort, &keys[half - 1], &keys[half])) {
        return;
    }
    memcpy(other, keys, (size_t)half * sizeof(Key));
    const Key *a = other;
    const Key *b = keys + half;
    Key *to = keys;
    while (a < other + half && b < keys + count) {
        // Without a jump, that the processor could not guess.
        bool is_first = stays_before(sort, a, b);
        *to++ = is_first ? *a : *b;
        a += is_first;
        b += !is_first;
    }
    // The rest of the second half is already there.
    memcpy(to, a, (size_t)(other + half - a) * sizeof(Key));
}

// Sorts numbers without comparing them: puts them in the order of their last byte, then of the one
// before... Equal bytes keep the order of the last time. Gives the one of the two that has the result.
static Key *sort_numbers(Key *keys, Key *other, int64_t count) {
    int32_t starts[8][256] = {0};
    bool is_sorted = true;
    for (int64_t i = 0; i < count; i++) {
        is_sorted &= i == 0 || keys[i - 1].number <= keys[i].number;
        for (int byte = 0; byte < 8; byte++) {
            starts[byte][keys[i].number >> (8 * byte) & 255]++;
        }
    }
    for (int byte = 0; byte < 8 && !is_sorted; byte++) {
        int32_t *start = starts[byte];
        // All the numbers can have the same one.
        if (start[keys[0].number >> (8 * byte) & 255] == count) {
            continue;
        }
        int32_t sum = 0;
        for (int value = 0; value < 256; value++) {
            int32_t size = start[value];
            start[value] = sum;
            sum += size;
        }
        for (int64_t i = 0; i < count; i++) {
            other[start[keys[i].number >> (8 * byte) & 255]++] = keys[i];
        }
        Key *sorted = other;
        other = keys;
        keys = sorted;
    }
    return keys;
}

// The order of `count` keys, from the smallest one. Equal keys stay in the same order.
int32_t *rob_sort(const char *keys, int64_t width, int64_t count, int32_t kind,
                  int32_t (*compare)(const void *a, const void *b)) {
    Sort sort = {keys, width, kind, compare};
    size_t size = (size_t)(count > 0 ? count : 1);
    Key *from = malloc(size * sizeof(Key));
    Key *other = malloc(size * sizeof(Key));
    int32_t *order = malloc(size * sizeof(int32_t));
    if (from == NULL || other == NULL || order == NULL) {
        no_memory();
    }
    for (int64_t i = 0; i < count; i++) {
        from[i] = (Key){number_of(&sort, keys + i * width), (int32_t)i};
    }
    Key *sorted = from;
    // Under this size, counting the bytes takes more time than comparing.
    if (kind >= KEY_INTEGER && count >= 1024) {
        sorted = sort_numbers(from, other, count);
    } else {
        sort_keys(&sort, from, other, count);
    }
    for (int64_t i = 0; i < count; i++) {
        order[i] = sorted[i].at;
    }
    free(from);
    free(other);
    return order;
}

void rob_sort_end(int32_t *order) { free(order); }

static void add_part(List *to, const char *data, int64_t length) {
    Text part = {NULL, 0, 0};
    add_c(&part, (char *)data, length);
    rob_list_grow(to, sizeof(Text), 1);
    ((Text *)(void *)to->data)[to->size++] = part;
}

// With an empty separator, each part is a character.
void rob_text_split(List *to, const Text *text, const Text *separator) {
    int64_t from = 0;
    if (separator->length == 0) {
        while (from < text->length) {
            uint32_t c;
            int64_t size = read_character(text->data + from, &c);
            add_part(to, text->data + from, size);
            from += size;
        }
        return;
    }
    int64_t found;
    while ((found = find(text, separator, from)) >= 0) {
        add_part(to, text->data + from, found - from);
        from = found + separator->length;
    }
    add_part(to, text->data + from, text->length - from);
}

// The character at `*at`, which goes to the next one.
uint32_t rob_text_next(const char *data, int64_t *at) {
    uint32_t c;
    *at += read_character(data + *at, &c);
    return c;
}

// Queues. The elements are in the middle of the memory. `capacity` is the number of places, plus
// 2^32 for each free place before the first element. So a list without free places before it is
// also a queue.

#define PLACE_BEFORE (INT64_C(1) << 32)

static int64_t places_before(const List *queue) { return queue->capacity / PLACE_BEFORE; }

static char *start_of(const List *queue, int64_t width) {
    return queue->data - places_before(queue) * width;
}

// Puts the elements in the middle, in a larger memory if this one is more than half full.
static void center(List *queue, int64_t width) {
    int64_t places = queue->capacity % PLACE_BEFORE;
    if (places < 4 || queue->size * 2 > places) {
        int64_t more = places < 4 ? 8 : places * 2;
        if (more > INT32_MAX) {
            too_many();
        }
        int64_t before = (more - queue->size) / 2;
        List larger = {NULL, 0, 0};
        rob_list_grow(&larger, width, more);
        larger.data += before * width;
        if (queue->capacity > 0) {
            memcpy(larger.data, queue->data, (size_t)(queue->size * width));
            rob_list_free(start_of(queue, width));
        }
        queue->data = larger.data;
        queue->capacity = more + before * PLACE_BEFORE;
        return;
    }
    int64_t before = (places - queue->size) / 2;
    char *to = start_of(queue, width) + before * width;
    memmove(to, queue->data, (size_t)(queue->size * width));
    queue->data = to;
    queue->capacity = places + before * PLACE_BEFORE;
}

// Makes a place for an element at one end.
void rob_queue_add(List *queue, int64_t width, bool at_start) {
    int64_t before = places_before(queue);
    if (at_start ? before == 0 : before + queue->size == queue->capacity % PLACE_BEFORE) {
        center(queue, width);
    }
    if (at_start) {
        queue->data -= width;
        queue->capacity -= PLACE_BEFORE;
    }
    queue->size++;
}

void rob_queue_remove(List *queue, int64_t width, bool at_start) {
    if (at_start) {
        queue->data += width;
        queue->capacity += PLACE_BEFORE;
    }
    queue->size--;
}

void rob_queue_end(List *queue, int64_t first, bool (*destroy)(void *data), int64_t width) {
    if (queue->capacity > 0) {
        int64_t before = places_before(queue);
        List list = {start_of(queue, width), before + queue->size, queue->capacity};
        rob_list_end(&list, before + first, destroy);
    }
}

// Maps and sets: a list of elements, then the hash of each one, then a table. A place of the table
// has the number of an element, from 1, or 0 if it is free. It is the place that the hash says, or
// one of the next ones. There are twice as many places as elements, and always a power of two.
// Reading a few hashes is faster than a table, so a small map has none.
enum { WITHOUT_TABLE = 8 };

typedef struct {
    uint32_t *hashes;
    uint32_t *places;
    uint32_t mask;
} Table;

// After the elements, at an address that is right for the numbers.
static int64_t table_start(int64_t width, int64_t capacity) {
    return (width * capacity + 3) / 4 * 4;
}

static Table table_of(const List *map, int64_t width) {
    uint32_t *hashes = (uint32_t *)(void *)(map->data + table_start(width, map->capacity));
    return (Table){hashes, hashes + map->capacity, (uint32_t)(map->capacity * 2 - 1)};
}

static bool has_table(const List *map) { return map->capacity > WITHOUT_TABLE; }

static uint32_t short_hash(uint64_t hash) { return (uint32_t)(hash ^ hash >> 32); }

static void new_map(List *map, int64_t width, int64_t capacity) {
    int64_t start = table_start(width, capacity);
    int64_t numbers = capacity > WITHOUT_TABLE ? 12 : 4;
    Elements *elements = new_elements((size_t)(start + capacity * numbers));
    *map = (List){(char *)(elements + 1), 0, capacity};
}

static void add_place(const Table *table, uint32_t hash, int64_t index) {
    uint32_t place = hash & table->mask;
    while (table->places[place] != 0) {
        place = (place + 1) & table->mask;
    }
    table->places[place] = (uint32_t)index + 1;
}

// Where the table says that an element is.
static uint32_t place_of(const Table *table, int64_t index) {
    uint32_t place = table->hashes[index] & table->mask;
    while (table->places[place] != (uint32_t)index + 1) {
        place = (place + 1) & table->mask;
    }
    return place;
}

void rob_map_clear(List *map, int64_t width) {
    if (has_table(map)) {
        memset(table_of(map, width).places, 0, (size_t)map->capacity * 8);
    }
}

// Makes a place for an element at the end.
void rob_map_add(List *map, int64_t width, uint64_t hash) {
    if (map->size == map->capacity) {
        List larger;
        if (map->capacity > INT32_MAX / 2) {
            too_many();
        }
        new_map(&larger, width, map->capacity == 0 ? 4 : map->capacity * 2);
        rob_map_clear(&larger, width);
        if (map->capacity > 0) {
            Table from = table_of(map, width);
            Table to = table_of(&larger, width);
            memcpy(larger.data, map->data, (size_t)(map->size * width));
            memcpy(to.hashes, from.hashes, (size_t)map->size * 4);
            for (int64_t i = 0; has_table(&larger) && i < map->size; i++) {
                add_place(&to, to.hashes[i], i);
            }
            rob_list_free(map->data);
        }
        larger.size = map->size;
        *map = larger;
    }
    Table table = table_of(map, width);
    table.hashes[map->size] = short_hash(hash);
    if (has_table(map)) {
        add_place(&table, short_hash(hash), map->size);
    }
    map->size++;
}

// The next element with this hash, or -1. `tries` starts at 0.
int64_t rob_map_next(const List *map, int64_t width, uint64_t hash, int64_t *tries) {
    if (map->size == 0) {
        return -1;
    }
    Table table = table_of(map, width);
    if (!has_table(map)) {
        while (*tries < map->size) {
            int64_t index = (*tries)++;
            if (table.hashes[index] == short_hash(hash)) {
                return index;
            }
        }
        return -1;
    }
    for (;;) {
        uint32_t found = table.places[(short_hash(hash) + (uint32_t)*tries) & table.mask];
        ++*tries;
        if (found == 0) {
            return -1;
        }
        if (table.hashes[found - 1] == short_hash(hash)) {
            return found - 1;
        }
    }
}

// Removes the place of an element. The last one takes its number.
static void remove_place(const Table *table, int64_t index, int64_t last) {
    uint32_t hole = place_of(table, index);
    // The next ones could have been here.
    for (uint32_t next = (hole + 1) & table->mask; table->places[next] != 0;
         next = (next + 1) & table->mask) {
        uint32_t wanted = table->hashes[table->places[next] - 1];
        if (((next - wanted) & table->mask) >= ((next - hole) & table->mask)) {
            table->places[hole] = table->places[next];
            hole = next;
        }
    }
    table->places[hole] = 0;
    if (index != last) {
        table->places[place_of(table, last)] = (uint32_t)index + 1;
    }
}

// Removes an element, and puts the last one there.
void rob_map_remove(List *map, int64_t width, int64_t index) {
    Table table = table_of(map, width);
    int64_t last = map->size - 1;
    if (has_table(map)) {
        remove_place(&table, index, last);
    }
    if (index != last) {
        table.hashes[index] = table.hashes[last];
        memcpy(map->data + index * width, map->data + last * width, (size_t)width);
    }
    map->size = last;
}

// Copies the table. The program copies the elements.
void rob_map_copy(List *to, const List *map, int64_t width) {
    if (map->size == 0) {
        return;
    }
    new_map(to, width, map->capacity);
    Table from = table_of(map, width);
    Table table = table_of(to, width);
    memcpy(table.hashes, from.hashes, (size_t)map->size * 4);
    if (has_table(map)) {
        memcpy(table.places, from.places, (size_t)map->capacity * 8);
    }
}

// Files.

typedef struct {
    FILE *stream;
    char *path; // for the errors
} File;

// A text with a zero at the end, for C. NULL if it already has one inside.
static char *c_text(const Text *text) {
    if (text->length > 0 && memchr(text->data, 0, (size_t)text->length) != NULL) {
        return NULL;
    }
    char *copy = malloc((size_t)text->length + 1);
    if (copy == NULL) {
        no_memory();
    }
    if (text->length > 0) {
        memcpy(copy, text->data, (size_t)text->length);
    }
    copy[text->length] = 0;
    return copy;
}

static void add_words(Text *text, const char *words) {
    add_c(text, (char *)words, (int64_t)strlen(words));
}

// Always false, for the functions that fail.
static bool io_error(Text *error, const char *what, const char *path, const char *why) {
    add_words(error, "cannot ");
    add_words(error, what);
    add_words(error, " '");
    add_words(error, path);
    add_words(error, "': ");
    add_words(error, why);
    return false;
}

bool rob_file_exists(const Text *path) {
    char *name = c_text(path);
    bool exists = name != NULL && access(name, F_OK) == 0;
    free(name);
    return exists;
}

bool rob_file_delete(const Text *path, Text *error) {
    char *name = c_text(path);
    if (name == NULL) {
        add_words(error, "cannot delete a path that contains a zero");
        return false;
    }
    bool is_right = unlink(name) == 0;
    if (!is_right) {
        io_error(error, "delete", name, strerror(errno));
    }
    free(name);
    return is_right;
}

bool rob_file_open(const Text *path, int32_t mode, File **result, Text *error) {
    char *name = c_text(path);
    if (name == NULL) {
        add_words(error, "cannot open a path that contains a zero");
        return false;
    }
    char modes[] = {(char)mode, 0};
    FILE *stream = fopen(name, modes);
    if (stream == NULL) {
#ifdef _WIN32
        errno = is_folder(name) ? EISDIR : errno;
#endif
        io_error(error, mode == 'r' ? "open" : "create", name, strerror(errno));
        free(name);
        return false;
    }
    File *file = malloc(sizeof(File));
    if (file == NULL) {
        no_memory();
    }
    *file = (File){stream, name};
    *result = file;
    return true;
}

void rob_file_close(File *file) {
    fclose(file->stream);
    free(file->path);
    free(file);
}

bool rob_file_write(File *file, const Text *text, bool is_line, Text *error) {
    size_t length = (size_t)text->length;
    bool is_right = length == 0 || fwrite(text->data, 1, length, file->stream) == length;
    if (is_right && is_line) {
        is_right = fputc('\n', file->stream) != EOF;
    }
    return is_right || io_error(error, "write in", file->path, strerror(errno));
}

bool rob_file_flush(File *file, Text *error) {
    return fflush(file->stream) == 0 ||
           io_error(error, "write in", file->path, strerror(errno));
}

// The number of bytes of the character at `at`, or 0 if it is not UTF-8.
static int64_t check_character(const unsigned char *at, int64_t length) {
    if (at[0] < 0x80) {
        return 1;
    }
    int64_t size = at[0] < 0xC2 ? 0 : at[0] < 0xE0 ? 2 : at[0] < 0xF0 ? 3 : at[0] < 0xF5 ? 4 : 0;
    if (size == 0 || size > length) {
        return 0;
    }
    for (int64_t i = 1; i < size; i++) {
        if ((at[i] & 0xC0) != 0x80) {
            return 0;
        }
    }
    // Written with too many bytes, a half of a pair, or too large.
    if ((at[0] == 0xE0 && at[1] < 0xA0) || (at[0] == 0xED && at[1] > 0x9F) ||
        (at[0] == 0xF0 && at[1] < 0x90) || (at[0] == 0xF4 && at[1] > 0x8F)) {
        return 0;
    }
    return size;
}

static bool is_text(const char *data, int64_t length) {
    for (int64_t i = 0; i < length;) {
        // Most texts have long parts in ASCII, where the first bit of each byte is 0.
        uint64_t bytes;
        if (length - i >= (int64_t)sizeof bytes) {
            memcpy(&bytes, data + i, sizeof bytes);
            bytes &= 0x8080808080808080u;
            if (bytes == 0) {
                i += sizeof bytes;
                continue;
            }
#if __BYTE_ORDER__ == __ORDER_LITTLE_ENDIAN__
            i += __builtin_ctzll(bytes) / 8;
#endif
        }
        int64_t size = check_character((const unsigned char *)data + i, length - i);
        if (size == 0) {
            return false;
        }
        i += size;
    }
    return true;
}

// The length of a line without its end.
static int64_t without_end(const char *line, int64_t length) {
    if (length > 0 && line[length - 1] == '\n') {
        length--;
        if (length > 0 && line[length - 1] == '\r') {
            length--;
        }
    }
    return length;
}

static const char not_text[] = "it is not UTF-8 text";

// `line` and `size` belong to `getline`.
static bool read_line(File *file, char **line, size_t *size, Text *to, bool *is_there,
                      Text *error) {
    errno = 0;
    ssize_t length = getline(line, size, file->stream);
    *is_there = length >= 0;
    if (length < 0) {
        return feof(file->stream) || io_error(error, "read", file->path, strerror(errno));
    }
    if (!is_text(*line, length)) {
        return io_error(error, "read", file->path, not_text);
    }
    add_c(to, *line, without_end(*line, length));
    return true;
}

bool rob_file_line(File *file, Text *to, bool *is_there, Text *error) {
    char *line = NULL;
    size_t size = 0;
    bool is_right = read_line(file, &line, &size, to, is_there, error);
    free(line);
    return is_right;
}

bool rob_file_lines(File *file, List *to, Text *error) {
    char *line = NULL;
    size_t size = 0;
    bool is_there = true;
    bool is_right = true;
    while (is_right) {
        Text text = {NULL, 0, 0};
        is_right = read_line(file, &line, &size, &text, &is_there, error);
        if (!is_right || !is_there) {
            break;
        }
        rob_list_grow(to, sizeof(Text), 1);
        ((Text *)(void *)to->data)[to->size++] = text;
    }
    free(line);
    if (!is_right && to->capacity > 0) {
        for (int64_t i = 0; i < to->size; i++) {
            rob_text_free(&((Text *)(void *)to->data)[i]);
        }
        rob_list_free(to->data);
    }
    return is_right;
}

bool rob_file_read(File *file, Text *to, Text *error) {
    char part[4096];
    size_t length;
    while ((length = fread(part, 1, sizeof(part), file->stream)) > 0) {
        add_c(to, part, (int64_t)length);
    }
    const char *why = ferror(file->stream) ? strerror(errno) : NULL;
    if (why == NULL && !is_text(to->data, to->length)) {
        why = not_text;
    }
    if (why != NULL) {
        rob_text_free(to);
        return io_error(error, "read", file->path, why);
    }
    return true;
}

#ifdef ROB_HTTP

// Web pages. The program finds libcurl when it runs, so that it starts without it.

#ifndef _WIN32

#include <dlfcn.h>

// From `curl.h`, where these numbers never change.
enum {
    CURL_WRITE_DATA = 10001,
    CURL_URL = 10002,
    CURL_ERROR_BUFFER = 10010,
    CURL_USER_AGENT = 10018,
    CURL_ACCEPT_ENCODING = 10102,
    CURL_WRITE_FUNCTION = 20011,
    CURL_LOW_SPEED_LIMIT = 19,
    CURL_LOW_SPEED_TIME = 20,
    CURL_FOLLOW_LOCATION = 52,
    CURL_MAX_REDIRECTS = 68,
    CURL_CONNECT_TIMEOUT = 78,
    CURL_NO_SIGNAL = 99,
    CURL_PROTOCOLS = 181,
    CURL_REDIRECT_PROTOCOLS = 182,
    CURL_HTTP_AND_HTTPS = 3,
    CURL_RESPONSE_CODE = 0x200002,
    CURL_ALL = 3,
    CURL_ERROR_SIZE = 256,
};

static struct {
    void *(*start)(void);
    int (*set)(void *curl, int option, ...);
    int (*run)(void *curl);
    int (*get)(void *curl, int info, ...);
    void (*end)(void *curl);
    const char *(*explain)(int error);
    bool is_there;
} curl;

static void find_curl(void) {
#ifdef __APPLE__
    // It is a part of the system.
    void *library = dlopen("/usr/lib/libcurl.4.dylib", RTLD_NOW | RTLD_LOCAL);
#else
    // Debian has two versions: the second one uses another library for `https`.
    void *library = dlopen("libcurl.so.4", RTLD_NOW | RTLD_LOCAL);
    if (library == NULL) {
        library = dlopen("libcurl-gnutls.so.4", RTLD_NOW | RTLD_LOCAL);
    }
#endif
    if (library == NULL) {
        return;
    }
    int (*prepare)(long);
    // C has no other way to make a function from an address.
    *(void **)&prepare = dlsym(library, "curl_global_init");
    *(void **)&curl.start = dlsym(library, "curl_easy_init");
    *(void **)&curl.set = dlsym(library, "curl_easy_setopt");
    *(void **)&curl.run = dlsym(library, "curl_easy_perform");
    *(void **)&curl.get = dlsym(library, "curl_easy_getinfo");
    *(void **)&curl.end = dlsym(library, "curl_easy_cleanup");
    *(void **)&curl.explain = dlsym(library, "curl_easy_strerror");
    curl.is_there = prepare != NULL && curl.start != NULL && curl.set != NULL &&
                    curl.run != NULL && curl.get != NULL && curl.end != NULL &&
                    curl.explain != NULL && prepare(CURL_ALL) == 0;
}

static void find_curl_once(void) {
#ifdef ROB_THREADS
    static pthread_once_t once = PTHREAD_ONCE_INIT;
    pthread_once(&once, find_curl);
#else
    static bool is_done = false;
    if (!is_done) {
        is_done = true;
        find_curl();
    }
#endif
}

static size_t receive(char *data, size_t size, size_t count, void *to) {
    if (count > 0) {
        add_c(to, data, (int64_t)(size * count));
    }
    return size * count;
}

bool rob_http_get(const Text *url, Text *to, Text *error) {
    char *name = c_text(url);
    if (name == NULL) {
        add_words(error, "cannot get an address that contains a zero");
        return false;
    }
    find_curl_once();
    void *request = curl.is_there ? curl.start() : NULL;
    if (request == NULL) {
        io_error(error, "get", name, "libcurl is not installed");
        free(name);
        return false;
    }
    char details[CURL_ERROR_SIZE] = "";
    curl.set(request, CURL_URL, name);
    curl.set(request, CURL_WRITE_FUNCTION, receive);
    curl.set(request, CURL_WRITE_DATA, (void *)to);
    curl.set(request, CURL_ERROR_BUFFER, details);
    curl.set(request, CURL_USER_AGENT, "rob");
    curl.set(request, CURL_ACCEPT_ENCODING, ""); // all those that it can read
    curl.set(request, CURL_PROTOCOLS, (long)CURL_HTTP_AND_HTTPS);
    curl.set(request, CURL_REDIRECT_PROTOCOLS, (long)CURL_HTTP_AND_HTTPS);
    curl.set(request, CURL_FOLLOW_LOCATION, 1L);
    curl.set(request, CURL_MAX_REDIRECTS, 10L);
    curl.set(request, CURL_NO_SIGNAL, 1L); // for the threads
    curl.set(request, CURL_CONNECT_TIMEOUT, 30L);
    // It stops after a minute without anything.
    curl.set(request, CURL_LOW_SPEED_LIMIT, 1L);
    curl.set(request, CURL_LOW_SPEED_TIME, 60L);
    int failure = curl.run(request);
    long code = 0;
    curl.get(request, CURL_RESPONSE_CODE, &code);
    char answer[64];
    const char *why = NULL;
    if (failure != 0) {
        why = details[0] != 0 ? details : curl.explain(failure);
    } else if (code >= 400) {
        snprintf(answer, sizeof(answer), "the server answered %ld", code);
        why = answer;
    } else if (!is_text(to->data, to->length)) {
        why = not_text;
    }
    curl.end(request);
    if (why != NULL) {
        rob_text_free(to);
        io_error(error, "get", name, why);
    }
    free(name);
    return why == NULL;
}

#else

// Windows has its own functions, so nothing has to be installed.

typedef struct {
    HINTERNET session, connection, request;
} Handles;

static void close_handles(const Handles *handles) {
    HINTERNET all[] = {handles->request, handles->connection, handles->session};
    for (int i = 0; i < 3; i++) {
        if (all[i] != NULL) {
            WinHttpCloseHandle(all[i]);
        }
    }
}

// False if Windows has an error. `status` is what the server answered.
static bool get_all(const wchar_t *url, Handles *handles, Text *to, DWORD *status) {
    wchar_t host[256];
    URL_COMPONENTS parts = {.dwStructSize = sizeof parts};
    parts.lpszHostName = host;
    parts.dwHostNameLength = sizeof host / sizeof host[0];
    // These two are only places in `url`: the path, then the query.
    parts.dwUrlPathLength = (DWORD)-1;
    parts.dwExtraInfoLength = (DWORD)-1;
    if (!WinHttpCrackUrl(url, 0, 0, &parts)) {
        return false;
    }
    // The same variables as on the other systems, or else the settings of Windows.
    bool is_safe = parts.nScheme == INTERNET_SCHEME_HTTPS;
    wchar_t *proxy = wide_variable(is_safe ? "https_proxy" : "http_proxy");
    wchar_t *without = proxy == NULL ? NULL : wide_variable("no_proxy");
    for (wchar_t *at = without; at != NULL && *at != 0; at++) {
        *at = *at == L',' ? L';' : *at;
    }
    DWORD access = proxy == NULL ? WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY
                                 : WINHTTP_ACCESS_TYPE_NAMED_PROXY;
    handles->session = WinHttpOpen(L"rob", access, proxy, without, 0);
    free(proxy);
    free(without);
    if (handles->session == NULL) {
        return false;
    }
    // To find the address, to connect, to send and to receive, in milliseconds.
    WinHttpSetTimeouts(handles->session, 30000, 30000, 60000, 60000);
    handles->connection = WinHttpConnect(handles->session, host, parts.nPort, 0);
    if (handles->connection == NULL) {
        return false;
    }
    // What follows `#` is not for the server.
    wchar_t *path = to_wide("/");
    if (parts.dwUrlPathLength + parts.dwExtraInfoLength > 0) {
        size_t length = wcscspn(parts.lpszUrlPath, L"#");
        bool has_start = parts.lpszUrlPath[0] == L'/';
        free(path);
        path = some_memory((length + 2) * sizeof(wchar_t));
        path[0] = L'/';
        memcpy(path + (has_start ? 0 : 1), parts.lpszUrlPath, length * sizeof(wchar_t));
        path[length + (has_start ? 0 : 1)] = 0;
    }
    DWORD flags = is_safe ? WINHTTP_FLAG_SECURE : 0;
    handles->request = WinHttpOpenRequest(handles->connection, L"GET", path, NULL,
                                          WINHTTP_NO_REFERER, WINHTTP_DEFAULT_ACCEPT_TYPES, flags);
    free(path);
    if (handles->request == NULL) {
        return false;
    }
    DWORD all = 3; // gzip and deflate
    WinHttpSetOption(handles->request, 118 /* DECOMPRESSION */, &all, sizeof all);
    DWORD size = sizeof *status;
    if (!WinHttpSendRequest(handles->request, WINHTTP_NO_ADDITIONAL_HEADERS, 0,
                            WINHTTP_NO_REQUEST_DATA, 0, 0, 0) ||
        !WinHttpReceiveResponse(handles->request, NULL) ||
        !WinHttpQueryHeaders(handles->request,
                             WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                             WINHTTP_HEADER_NAME_BY_INDEX, status, &size,
                             WINHTTP_NO_HEADER_INDEX)) {
        return false;
    }
    char buffer[8192];
    DWORD count = 0;
    do {
        if (!WinHttpReadData(handles->request, buffer, sizeof buffer, &count)) {
            return false;
        }
        if (count > 0) {
            add_c(to, buffer, count);
        }
    } while (count > 0);
    return true;
}

static const char *explain_http(DWORD error, char *other, size_t size) {
    switch (error) {
    case ERROR_WINHTTP_NAME_NOT_RESOLVED:
        return "the server was not found";
    case ERROR_WINHTTP_CANNOT_CONNECT:
        return "cannot connect to the server";
    case ERROR_WINHTTP_TIMEOUT:
        return "the server took too long";
    case ERROR_WINHTTP_INVALID_URL:
        return "the address is not valid";
    case ERROR_WINHTTP_UNRECOGNIZED_SCHEME:
        return "the address must start with http:// or https://";
    case ERROR_WINHTTP_SECURE_FAILURE:
        return "the certificate of the server is not valid";
    case ERROR_WINHTTP_CONNECTION_ERROR:
        return "the connection stopped";
    default:
        snprintf(other, size, "error %lu of Windows", error);
        return other;
    }
}

bool rob_http_get(const Text *url, Text *to, Text *error) {
    char *name = c_text(url);
    if (name == NULL) {
        add_words(error, "cannot get an address that contains a zero");
        return false;
    }
    wchar_t *wide = to_wide(name);
    Handles handles = {NULL, NULL, NULL};
    DWORD status = 0;
    char answer[64];
    const char *why = NULL;
    if (!get_all(wide, &handles, to, &status)) {
        why = explain_http(GetLastError(), answer, sizeof answer);
    } else if (status >= 400) {
        snprintf(answer, sizeof answer, "the server answered %lu", status);
        why = answer;
    } else if (!is_text(to->data, to->length)) {
        why = not_text;
    }
    close_handles(&handles);
    free(wide);
    if (why != NULL) {
        rob_text_free(to);
        io_error(error, "get", name, why);
    }
    free(name);
    return why == NULL;
}

#endif

#endif

#ifdef ROB_SERVER

// The HTTP server. One thread does everything: it waits for all the clients at the same time, and
// answers one request after the other. So a slow client never stops the others, and the code that
// answers can change values without a `Mutex`.

#include <ctype.h>
#ifndef _WIN32
#include <fcntl.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#ifdef __linux__
#include <sys/epoll.h>
#else
#include <poll.h>
#endif
#include <sys/socket.h>
#endif

#ifndef MSG_NOSIGNAL
#define MSG_NOSIGNAL 0
#endif

enum {
    MOST_CLIENTS = 10000,
    MOST_EVENTS = 256, // read at the same time
    LARGEST_HEAD = 1 << 16,
    LARGEST_BODY = 10 << 20,
    LARGEST_READ = 1 << 16,
    // In seconds.
    REQUEST_TIME = 30, // to receive a whole request, or to take a part of the answer
    REST_TIME = 60,    // between two requests
    END_TIME = 2,
};

// `rob_codegen` knows the order of the fields of these two.
typedef struct {
    Text method, path, body, query, headers;
} Request;

typedef struct {
    int32_t status;
    Text body, type, headers;
} Response;

typedef void (*Answer)(Lambda *work, const Request *request, Response *response);

typedef enum { HEAD, BODY, CHUNK_SIZE, CHUNK, CHUNK_END, TRAILER, ANSWER, END } Phase;

typedef struct {
    int file; // -1 if this place is free
    bool is_writing; // what the server waits for
    Phase phase;
    int64_t limit; // when the server stops waiting for this client
    Text in;       // what is received, and not read yet
    int64_t rest;  // of the body, or of the chunk
    Request request;
    bool is_old;  // HTTP/1.0
    bool is_last; // the connection ends after the answer
    Text out;
    int64_t sent;
} Client;

static int64_t after_seconds(int64_t seconds) { return rob_time_after(seconds * 1000); }

static void end_request(Request *request) {
    rob_text_free(&request->method);
    rob_text_free(&request->path);
    rob_text_free(&request->body);
    rob_text_free(&request->query);
    rob_text_free(&request->headers);
    memset(request, 0, sizeof *request);
}

static void end_client(Client *client) {
    close(client->file);
    client->file = -1;
    rob_text_free(&client->in);
    rob_text_free(&client->out);
    end_request(&client->request);
}

// Removes what is read.
static void skip(Text *text, int64_t length) {
    if (length == 0) {
        return;
    }
    text->length -= length;
    memmove(text->data, text->data + length, (size_t)text->length);
}

// What a name of HTTP can contain.
static bool is_name(const char *data, int64_t length) {
    for (int64_t i = 0; i < length; i++) {
        unsigned char c = (unsigned char)data[i];
        if (c >= 0x80 || (!isalnum(c) && (c == 0 || strchr("!#$%&'*+-.^_`|~", c) == NULL))) {
            return false;
        }
    }
    return length > 0;
}

static bool is_same_name(const char *data, int64_t length, const char *name, int64_t name_length) {
    return length == name_length && strncasecmp(data, name, (size_t)length) == 0;
}

static bool is_word(const char *data, int64_t length, const char *word) {
    return is_same_name(data, length, word, (int64_t)strlen(word));
}

static void trim(const char **data, int64_t *length) {
    while (*length > 0 && (**data == ' ' || **data == '\t')) {
        ++*data;
        --*length;
    }
    while (*length > 0 && ((*data)[*length - 1] == ' ' || (*data)[*length - 1] == '\t')) {
        --*length;
    }
}

// The end of a line, or -1.
static int64_t line_end(const char *data, int64_t length) {
    const char *end = data == NULL || length < 2 ? NULL : memmem(data, (size_t)length, "\r\n", 2);
    return end == NULL ? -1 : end - data;
}

// The functions that read a request give the status of the error, or 0.

// `GET /path?query HTTP/1.1`
static int read_first_line(Client *client, const char *line, int64_t length) {
    const char *end = line + length;
    const char *target = memchr(line, ' ', (size_t)length);
    if (target == NULL || !is_name(line, target - line)) {
        return 400;
    }
    add_c(&client->request.method, (char *)line, target - line);
    target++;
    const char *version = memchr(target, ' ', (size_t)(end - target));
    if (version == NULL || end - version != 9 || memcmp(version + 1, "HTTP/", 5) != 0) {
        return 400;
    }
    if (memcmp(version + 6, "1.", 2) != 0) {
        return 505;
    }
    client->is_old = version[8] == '0';
    client->is_last = client->is_old;
    // For a proxy: the name of the server comes first.
    if (version - target > 7 && strncasecmp(target, "http://", 7) == 0) {
        target += 7;
        while (target < version && *target != '/' && *target != '?') {
            target++;
        }
    } else if (*target != '/' && !(version - target == 1 && *target == '*')) {
        return 400;
    }
    const char *query = memchr(target, '?', (size_t)(version - target));
    const char *path_end = query == NULL ? version : query;
    if (path_end == target) {
        add_words(&client->request.path, "/");
    }
    add_c(&client->request.path, (char *)target, path_end - target);
    if (query != NULL) {
        add_c(&client->request.query, (char *)query + 1, version - query - 1);
    }
    return 0;
}

static int read_length(const char *data, int64_t length, int64_t *result) {
    *result = 0;
    for (int64_t i = 0; i < length; i++) {
        if (data[i] < '0' || data[i] > '9') {
            return 400;
        }
        *result = *result * 10 + (data[i] - '0');
        if (*result > LARGEST_BODY) {
            return 413;
        }
    }
    return length > 0 ? 0 : 400;
}

static void read_connection(Client *client, const char *data, int64_t length) {
    const char *end = data + length;
    while (data < end) {
        const char *comma = memchr(data, ',', (size_t)(end - data));
        const char *stop = comma == NULL ? end : comma;
        const char *word = data;
        int64_t size = stop - data;
        trim(&word, &size);
        if (is_word(word, size, "close")) {
            client->is_last = true;
        } else if (is_word(word, size, "keep-alive") && client->is_old) {
            client->is_last = false;
        }
        data = stop + 1;
    }
}

// The first line and the headers, once they are all there.
static int read_head(Client *client) {
    Text *in = &client->in;
    int64_t empty = 0;
    // Some clients send an empty line after a body.
    while (in->length - empty >= 2 && memcmp(in->data + empty, "\r\n", 2) == 0) {
        empty += 2;
    }
    skip(in, empty);
    const char *end = in->length < 4 ? NULL : memmem(in->data, (size_t)in->length, "\r\n\r\n", 4);
    int64_t size = end == NULL ? in->length : end - in->data + 4;
    if (size > LARGEST_HEAD) {
        return 431;
    }
    if (end == NULL) {
        return 0;
    }
    if (!is_text(in->data, size)) {
        return 400;
    }
    const char *line = in->data;
    int64_t length = line_end(line, size);
    int error = read_first_line(client, line, length);
    int hosts = 0, lengths = 0, codings = 0;
    bool is_waiting = false;
    while (error == 0) {
        line += length + 2;
        length = line_end(line, in->data + size - line);
        if (length == 0) {
            break;
        }
        for (int64_t i = 0; i < length; i++) {
            if (((unsigned char)line[i] < ' ' && line[i] != '\t') || line[i] == 0x7F) {
                return 400;
            }
        }
        const char *colon = memchr(line, ':', (size_t)length);
        if (colon == NULL || !is_name(line, colon - line)) {
            return 400; // also a line that continues the previous one
        }
        int64_t name = colon - line;
        const char *value = colon + 1;
        int64_t value_length = length - name - 1;
        trim(&value, &value_length);
        Text *headers = &client->request.headers;
        add_c(headers, (char *)line, name);
        add_words(headers, ": ");
        add_c(headers, (char *)value, value_length);
        add_words(headers, "\n");
        if (is_word(line, name, "host")) {
            hosts++;
        } else if (is_word(line, name, "content-length")) {
            lengths++;
            error = read_length(value, value_length, &client->rest);
        } else if (is_word(line, name, "transfer-encoding")) {
            codings++;
            error = is_word(value, value_length, "chunked") ? 0 : 501;
        } else if (is_word(line, name, "connection")) {
            read_connection(client, value, value_length);
        } else if (is_word(line, name, "expect")) {
            is_waiting = is_word(value, value_length, "100-continue");
        }
    }
    if (error != 0) {
        return error;
    }
    // Two servers that read a doubtful length differently would not see the same requests.
    if (hosts > 1 || (hosts == 0 && !client->is_old) || lengths + codings > 1 ||
        (codings > 0 && client->is_old)) {
        return 400;
    }
    skip(in, size);
    client->phase = codings > 0 ? CHUNK_SIZE : BODY;
    if (is_waiting && !client->is_old && (codings > 0 || client->rest > in->length)) {
        add_words(&client->out, "HTTP/1.1 100 Continue\r\n\r\n");
    }
    return 0;
}

// Takes what is there of the body, or of a chunk.
static void take_body(Client *client) {
    int64_t length = client->in.length < client->rest ? client->in.length : client->rest;
    if (length > 0) {
        add_c(&client->request.body, client->in.data, length);
        skip(&client->in, length);
        client->rest -= length;
    }
}

// `1a3; name=value`
static int read_chunk_size(Client *client, const char *line, int64_t length) {
    int64_t size = 0;
    int64_t i = 0;
    for (; i < length && isxdigit((unsigned char)line[i]); i++) {
        int c = tolower((unsigned char)line[i]);
        size = size * 16 + (c <= '9' ? c - '0' : c - 'a' + 10);
        if (size + client->request.body.length > LARGEST_BODY) {
            return 413;
        }
    }
    if (i == 0 || (i < length && strchr("; \t", line[i]) == NULL)) {
        return 400;
    }
    client->rest = size;
    client->phase = size == 0 ? TRAILER : CHUNK;
    return 0;
}

// Reads what it can. The phase is `ANSWER` once the request is complete.
static int read_request(Client *client) {
    while (true) {
        Phase phase = client->phase;
        int64_t before = client->in.length;
        int error = 0;
        if (phase == HEAD) {
            error = read_head(client);
        } else if (phase == BODY || phase == CHUNK) {
            take_body(client);
            if (client->rest == 0) {
                client->phase = phase == BODY ? ANSWER : CHUNK_END;
            }
        } else {
            int64_t length = line_end(client->in.data, client->in.length);
            if (length > 4096 || (length < 0 && client->in.length > 4096)) {
                return 400;
            }
            if (length < 0) {
                return 0;
            }
            if (phase == CHUNK_SIZE) {
                error = read_chunk_size(client, client->in.data, length);
            } else if (phase == CHUNK_END) {
                error = length == 0 ? 0 : 400;
                client->phase = CHUNK_SIZE;
            } else if (length == 0) {
                client->phase = ANSWER;
            }
            skip(&client->in, length + 2);
        }
        if (error != 0) {
            return error;
        }
        if (client->phase == ANSWER) {
            return is_text(client->request.body.data, client->request.body.length) ? 0 : 400;
        }
        if (client->phase == phase && client->in.length == before) {
            return 0;
        }
    }
}

static const char *reason_of(int32_t status) {
    switch (status) {
    case 200: return "OK";
    case 201: return "Created";
    case 202: return "Accepted";
    case 204: return "No Content";
    case 301: return "Moved Permanently";
    case 302: return "Found";
    case 303: return "See Other";
    case 304: return "Not Modified";
    case 307: return "Temporary Redirect";
    case 308: return "Permanent Redirect";
    case 400: return "Bad Request";
    case 401: return "Unauthorized";
    case 403: return "Forbidden";
    case 404: return "Not Found";
    case 405: return "Method Not Allowed";
    case 408: return "Request Timeout";
    case 409: return "Conflict";
    case 413: return "Content Too Large";
    case 415: return "Unsupported Media Type";
    case 422: return "Unprocessable Content";
    case 429: return "Too Many Requests";
    case 431: return "Request Header Fields Too Large";
    case 500: return "Internal Server Error";
    case 501: return "Not Implemented";
    case 503: return "Service Unavailable";
    case 505: return "HTTP Version Not Supported";
    default: return "Status";
    }
}

// Adds a value of the program, which could contain the end of a line.
static void add_value(Text *out, const char *data, int64_t length) {
    int64_t from = 0;
    for (int64_t i = 0; i <= length; i++) {
        if (i == length || (unsigned char)data[i] < ' ' || data[i] == 0x7F) {
            if (i > from) {
                add_c(out, (char *)data + from, i - from);
            }
            if (i < length) {
                add_words(out, " ");
            }
            from = i + 1;
        }
    }
}

// Those that the program writes, except the ones that belong to the server.
static void add_headers(Text *out, const Text *headers) {
    static const char *const mine[] = {"connection", "content-length", "content-type", "date",
                                       "transfer-encoding"};
    const char *line = headers->data;
    const char *end = headers->length > 0 ? line + headers->length : line;
    while (line < end) {
        const char *stop = memchr(line, '\n', (size_t)(end - line));
        stop = stop == NULL ? end : stop;
        const char *colon = memchr(line, ':', (size_t)(stop - line));
        bool is_right = colon != NULL && is_name(line, colon - line);
        for (size_t i = 0; is_right && i < sizeof mine / sizeof *mine; i++) {
            is_right = !is_word(line, colon - line, mine[i]);
        }
        if (is_right) {
            const char *value = colon + 1;
            int64_t length = stop - value;
            trim(&value, &length);
            add_c(out, (char *)line, colon - line);
            add_words(out, ": ");
            add_value(out, value, length);
            add_words(out, "\r\n");
        }
        line = stop + 1;
    }
}

static void add_response(Client *client, const Response *response) {
    Text *out = &client->out;
    int32_t status = response->status;
    add_words(out, "HTTP/1.1 ");
    rob_text_add_int(out, status);
    add_words(out, " ");
    add_words(out, reason_of(status));
    add_words(out, "\r\n");
    static time_t second = 0;
    static char date[64];
    time_t now = time(NULL);
    if (now != second) {
        // `strftime` would use the language of the system.
        static const char days[] = "SunMonTueWedThuFriSat";
        static const char months[] = "JanFebMarAprMayJunJulAugSepOctNovDec";
        struct tm at;
        gmtime_r(&now, &at);
        snprintf(date, sizeof date, "date: %.3s, %02d %.3s %d %02d:%02d:%02d GMT\r\n",
                 days + 3 * at.tm_wday, at.tm_mday, months + 3 * at.tm_mon, at.tm_year + 1900,
                 at.tm_hour, at.tm_min, at.tm_sec);
        second = now;
    }
    add_words(out, date);
    bool has_body = status != 204 && status != 304;
    if (has_body) {
        add_words(out, "content-type: ");
        add_value(out, response->type.data, response->type.length);
        add_words(out, "\r\ncontent-length: ");
        rob_text_add_int(out, response->body.length);
        add_words(out, "\r\n");
    }
    add_headers(out, &response->headers);
    if (client->is_last) {
        add_words(out, "connection: close\r\n");
    } else if (client->is_old) {
        add_words(out, "connection: keep-alive\r\n");
    }
    add_words(out, "\r\n");
    const Text *method = &client->request.method;
    if (has_body && !(method->length == 4 && memcmp(method->data, "HEAD", 4) == 0)) {
        rob_text_add(out, &response->body);
    }
}

// An answer that the program did not write.
static void add_failure(Client *client, int32_t status) {
    const char *reason = reason_of(status);
    Response response = {.status = status};
    response.body = (Text){(char *)reason, (int64_t)strlen(reason), 0};
    response.type = (Text){"text/plain; charset=utf-8", 25, 0};
    add_response(client, &response);
}

#ifndef _WIN32
// Whether a function waits until this file has something to say.
static bool set_waits(int file, bool waits) {
    int flags = fcntl(file, F_GETFL);
    flags = waits ? flags & ~O_NONBLOCK : flags | O_NONBLOCK;
    return fcntl(file, F_SETFL, flags) == 0 && fcntl(file, F_SETFD, FD_CLOEXEC) == 0;
}
#endif

// Runs the code of the program. Gives 0, or why it did not end.
static int run_answer(Answer answer, Lambda *work, const Request *request, Response *response) {
    jmp_buf place;
    int stop = setjmp(place);
    if (stop == 0) {
        rob_has_taken = false;
        answering = &place;
        answer(work, request, response);
    }
    answering = NULL;
    last_place.data = NULL;
    last_end.data = NULL;
    return stop;
}

static void answer_request(Client *client, Answer answer, Lambda *work) {
    Response response = {0};
    int stop = run_answer(answer, work, &client->request, &response);
    if (stop != 0) {
        // The memory of the request is lost: nobody knows what was still used.
        client->is_last = client->is_last || stop == PANIC_ENDS;
        add_failure(client, 500);
        if (stop == PANIC_ENDS) {
            // The other parts of the program could have lost a value.
            set_waits(client->file, true);
#ifdef _WIN32
            DWORD time = END_TIME * 1000;
#else
            struct timeval time = {.tv_sec = END_TIME};
#endif
            setsockopt(client->file, SOL_SOCKET, SO_SNDTIMEO, &time, sizeof time);
            setsockopt(client->file, SOL_SOCKET, SO_RCVTIMEO, &time, sizeof time);
            (void)!send(client->file, client->out.data, (size_t)client->out.length, MSG_NOSIGNAL);
            // Closing now could destroy the answer before the client reads it.
            shutdown(client->file, SHUT_WR);
            int64_t end = after_seconds(END_TIME);
            char rest[256];
            while (recv(client->file, rest, sizeof rest, 0) > 0 && rob_time_after(0) < end) {
            }
            exit(101);
        }
    } else {
        if (response.status < 200 || response.status > 599) {
            fprintf(stderr, "the status %" PRId32 " does not exist: the client receives 500\n",
                    response.status);
            add_failure(client, 500);
        } else {
            add_response(client, &response);
        }
        rob_text_free(&response.body);
        rob_text_free(&response.type);
        rob_text_free(&response.headers);
    }
    end_request(&client->request);
    client->rest = 0;
}

// Sends what waits. False if the client is gone.
static bool send_out(Client *client) {
    while (client->sent < client->out.length) {
        ssize_t count = send(client->file, client->out.data + client->sent,
                             (size_t)(client->out.length - client->sent), MSG_NOSIGNAL);
        if (count < 0) {
            return errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR;
        }
        client->sent += count;
        client->limit = after_seconds(REQUEST_TIME);
    }
    rob_text_free(&client->out);
    client->out = (Text){0};
    client->sent = 0;
    return true;
}

// Answers the requests that are complete. False if the client is gone.
static bool work_for(Client *client, Answer answer, Lambda *work) {
    while (client->phase != END) {
        if (!send_out(client)) {
            return false;
        }
        if (client->out.length > 0) {
            return true; // the client has to read first
        }
        if (client->phase == ANSWER) { // this answer is sent
            client->phase = HEAD;
            if (client->is_last) {
                // Closing now could destroy the answer before the client reads it.
                shutdown(client->file, SHUT_WR);
                client->phase = END;
                client->limit = after_seconds(END_TIME);
                return true;
            }
            client->limit = after_seconds(client->in.length > 0 ? REQUEST_TIME : REST_TIME);
        }
        int error = read_request(client);
        if (error != 0) {
            client->is_last = true;
            client->phase = ANSWER;
            add_failure(client, error);
            end_request(&client->request);
        } else if (client->phase == ANSWER) {
            answer_request(client, answer, work);
        } else if (client->out.length == 0) {
            return true; // the rest of the request is not there yet
        }
    }
    return true;
}

// Reads what a client sent, then answers. False if the client is gone.
static bool receive_from(Client *client, Answer answer, Lambda *work) {
    static char buffer[LARGEST_READ];
    ssize_t count = recv(client->file, buffer, sizeof buffer, 0);
    if (count < 0) {
        return errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR;
    }
    if (count == 0) {
        return false;
    }
    if (client->phase == END) {
        return true;
    }
    if (client->phase == HEAD && client->in.length == 0) {
        client->limit = after_seconds(REQUEST_TIME);
    }
    add_c(&client->in, buffer, count);
    return work_for(client, answer, work);
}

// Opens the port on every address of the computer. Gives -1 if it cannot.
static int open_port(int32_t port) {
    int yes = 1, no = 0;
    int file = socket(AF_INET6, SOCK_STREAM, 0);
    if (file >= 0) {
        struct sockaddr_in6 address = {.sin6_family = AF_INET6, .sin6_port = htons((uint16_t)port)};
        setsockopt(file, SOL_SOCKET, SO_REUSEADDR, &yes, sizeof yes);
        // Also for the addresses of IPv4.
        setsockopt(file, IPPROTO_IPV6, IPV6_V6ONLY, &no, sizeof no);
        if (bind(file, (struct sockaddr *)&address, sizeof address) == 0) {
            return file;
        }
        int error = errno;
        close(file);
        errno = error;
        if (error == EADDRINUSE || error == EACCES) {
            return -1;
        }
    }
    file = socket(AF_INET, SOCK_STREAM, 0);
    if (file < 0) {
        return -1;
    }
    struct sockaddr_in address = {.sin_family = AF_INET, .sin_port = htons((uint16_t)port)};
    address.sin_addr.s_addr = htonl(INADDR_ANY);
    setsockopt(file, SOL_SOCKET, SO_REUSEADDR, &yes, sizeof yes);
    if (bind(file, (struct sockaddr *)&address, sizeof address) != 0) {
        int error = errno;
        close(file);
        errno = error;
        return -1;
    }
    return file;
}

// What the server waits for. Each file has a number, chosen by the server.
typedef enum { NOTHING, TO_READ, TO_WRITE } Wish;

typedef struct {
    int number;
    bool is_ready; // else the file has an error, or is closed
} Event;

#ifdef __linux__
// The system only gives the files that have something to say, so the others cost nothing.
static int waiter = -1;

static bool open_waiter(void) {
    waiter = epoll_create1(EPOLL_CLOEXEC);
    return waiter >= 0;
}

static bool wait_for(int file, int number, Wish wish, bool is_new) {
    struct epoll_event event = {.data.fd = number};
    event.events = wish == TO_READ ? EPOLLIN : wish == TO_WRITE ? EPOLLOUT : 0;
    return epoll_ctl(waiter, is_new ? EPOLL_CTL_ADD : EPOLL_CTL_MOD, file, &event) == 0;
}

// Closing a file is enough.
static void forget_file(int number) { (void)number; }

static int next_events(Event *events, int millis) {
    struct epoll_event found[MOST_EVENTS];
    int count = epoll_wait(waiter, found, MOST_EVENTS, millis);
    for (int i = 0; i < count; i++) {
        events[i].number = found[i].data.fd;
        events[i].is_ready = (found[i].events & (EPOLLIN | EPOLLOUT)) != 0;
    }
    return count;
}
#else
// At the place of its number.
static struct pollfd *files = NULL;
static int *numbers = NULL; // of each file
static int *places = NULL;  // of each number, in the two others
static int file_count = 0;

static bool open_waiter(void) {
    files = malloc((MOST_CLIENTS + 1) * sizeof *files);
    numbers = malloc((MOST_CLIENTS + 1) * sizeof *numbers);
    places = malloc((MOST_CLIENTS + 1) * sizeof *places);
    return files != NULL && numbers != NULL && places != NULL;
}

static bool wait_for(int file, int number, Wish wish, bool is_new) {
    if (is_new) {
        places[number] = file_count;
        numbers[file_count++] = number;
    }
    short events = wish == TO_READ ? POLLIN : wish == TO_WRITE ? POLLOUT : 0;
    files[places[number]] = (struct pollfd){.fd = file, .events = events};
    return true;
}

// The last one takes its place.
static void forget_file(int number) {
    int place = places[number];
    file_count--;
    files[place] = files[file_count];
    numbers[place] = numbers[file_count];
    places[numbers[place]] = place;
}

static int next_events(Event *events, int millis) {
    static int first = 0; // so that each file has its turn
    int left = poll(files, file_count, millis);
    if (left < 0) {
        return -1;
    }
    int start = first % file_count, count = 0; // the door is always there
    for (int i = 0; i < file_count && left > 0 && count < MOST_EVENTS; i++) {
        int place = (start + i) % file_count;
        if (files[place].revents != 0) {
            bool is_ready = (files[place].revents & (POLLIN | POLLOUT)) != 0;
            events[count++] = (Event){.number = numbers[place], .is_ready = is_ready};
            left--;
            first = place + 1;
        }
    }
    return count;
}
#endif

// The clients, each one always at the same place, and the places that are free.
static Client *clients;
static int *free_places;
static int free_count = 0;

static void remove_client(int number) {
    forget_file(number);
    end_client(&clients[number]);
    free_places[free_count++] = number;
}

// Answers a client that has something to say.
static void work_on(Event event, Answer answer, Lambda *work) {
    Client *client = &clients[event.number];
    bool stays;
    if (client->is_writing) {
        stays = event.is_ready && work_for(client, answer, work);
    } else {
        stays = receive_from(client, answer, work);
    }
    bool is_writing = client->out.length > 0;
    if (stays && is_writing != client->is_writing) {
        client->is_writing = is_writing;
        stays = wait_for(client->file, event.number, is_writing ? TO_WRITE : TO_READ, false);
    }
    if (!stays) {
        remove_client(event.number);
    }
}

// Takes the clients that arrive. False if the system has no place for another one.
static bool take_clients(int door) {
    while (free_count > 0) {
        int file = accept(door, NULL, NULL);
        if (file < 0) {
            return errno != EMFILE && errno != ENFILE && errno != ENOBUFS && errno != ENOMEM;
        }
        int number = free_places[free_count - 1];
        if (!set_waits(file, false) || !wait_for(file, number, TO_READ, true)) {
            close(file);
            continue;
        }
        int yes = 1;
        setsockopt(file, IPPROTO_TCP, TCP_NODELAY, &yes, sizeof yes);
#ifdef SO_NOSIGPIPE
        setsockopt(file, SOL_SOCKET, SO_NOSIGPIPE, &yes, sizeof yes);
#endif
        clients[number] = (Client){.file = file, .limit = after_seconds(REQUEST_TIME)};
        free_count--;
    }
    return true;
}

// Only ends if the port cannot be opened.
void rob_serve(int32_t port, Lambda *work, Answer answer, Text *error) {
    char name[16];
    snprintf(name, sizeof name, "%" PRId32, port);
    if (port < 1 || port > 65535) {
        io_error(error, "use the port", name, "it must be between 1 and 65535");
        return;
    }
    int door = open_port(port);
    if (door < 0 || listen(door, SOMAXCONN) != 0 || !set_waits(door, false)) {
        io_error(error, "use the port", name, strerror(errno));
        if (door >= 0) {
            close(door);
        }
        return;
    }
    // The memory of a client that never comes is not used.
    clients = calloc(MOST_CLIENTS, sizeof(Client));
    free_places = calloc(MOST_CLIENTS, sizeof(int));
    if (clients == NULL || free_places == NULL || !open_waiter() ||
        !wait_for(door, MOST_CLIENTS, TO_READ, true)) {
        no_memory();
    }
    // The first places are the last ones of the list, so they are used first.
    while (free_count < MOST_CLIENTS) {
        free_places[free_count] = MOST_CLIENTS - 1 - free_count;
        free_count++;
    }
    int used = 0; // no client was ever after this place
    bool is_open = true;
    int64_t next_look = 0;
    while (true) {
        fflush(stdout); // what the program writes would else wait for a long time
        Event events[MOST_EVENTS];
        bool is_calm = free_count == MOST_CLIENTS && is_open;
        int count = next_events(events, is_calm ? -1 : 1000);
        if (count < 0 && errno != EINTR) {
            no_memory();
        }
        bool is_wanted = false, is_full = false;
        for (int i = 0; i < count; i++) {
            if (events[i].number == MOST_CLIENTS) {
                is_wanted = true;
            } else {
                work_on(events[i], answer, work);
            }
        }
        // After the others: a place that was free in this turn could still have an event.
        if (is_wanted) {
            is_full = !take_clients(door);
            while (used < MOST_CLIENTS && clients[used].limit != 0) {
                used++;
            }
        }
        // Each second is enough for those that are too slow.
        int64_t now = rob_time_after(0);
        bool is_time = now >= next_look;
        if (is_time) {
            next_look = now + INT64_C(1000000000);
            for (int i = 0; i < used; i++) {
                if (clients[i].file >= 0 && now >= clients[i].limit) {
                    remove_client(i);
                }
            }
        }
        // Without a place, the door would wake the server up for nothing.
        bool opens = free_count > 0 && !is_full && (is_open || is_time);
        if (opens != is_open) {
            is_open = opens;
            wait_for(door, MOST_CLIENTS, opens ? TO_READ : NOTHING, false);
        }
    }
}

#endif

#ifdef ROB_REQUEST

#include <strings.h>

static int hex_digit(char c) {
    return c >= '0' && c <= '9'   ? c - '0'
           : c >= 'a' && c <= 'f' ? c - 'a' + 10
           : c >= 'A' && c <= 'F' ? c - 'A' + 10
                                  : -1;
}

// `a%20b` is `a b`. A text that would not be UTF-8 stays as it is.
static Text decoded(const char *data, int64_t length, bool has_plus) {
    Text text = {NULL, 0, 0};
    for (int64_t i = 0; i < length; i++) {
        char c = data[i];
        if (c == '%' && i + 2 < length && hex_digit(data[i + 1]) >= 0 &&
            hex_digit(data[i + 2]) >= 0) {
            c = (char)(hex_digit(data[i + 1]) * 16 + hex_digit(data[i + 2]));
            i += 2;
        } else if (c == '+' && has_plus) {
            c = ' ';
        }
        add_c(&text, &c, 1);
    }
    if (!is_text(text.data, text.length)) {
        rob_text_free(&text);
        text = (Text){NULL, 0, 0};
        add_c(&text, (char *)data, length);
    }
    return text;
}

// The value of a header, one `name: value` on each line. `A` and `a` are the same in a name.
bool rob_request_header(const Text *headers, const Text *name, Text *to) {
    const char *line = headers->data;
    const char *end = headers->length > 0 ? line + headers->length : line;
    while (line < end) {
        const char *stop = memchr(line, '\n', (size_t)(end - line));
        stop = stop == NULL ? end : stop;
        const char *colon = memchr(line, ':', (size_t)(stop - line));
        if (colon != NULL && colon - line == name->length &&
            strncasecmp(line, name->data, (size_t)name->length) == 0) {
            const char *value = colon + 1;
            while (value < stop && *value == ' ') {
                value++;
            }
            add_c(to, (char *)value, stop - value);
            return true;
        }
        line = stop + 1;
    }
    return false;
}

// The value of `name` in `a=1&name=2`.
bool rob_request_param(const Text *query, const Text *name, Text *to) {
    const char *pair = query->data;
    const char *end = pair + query->length;
    while (pair < end) {
        const char *stop = memchr(pair, '&', (size_t)(end - pair));
        stop = stop == NULL ? end : stop;
        const char *equal = memchr(pair, '=', (size_t)(stop - pair));
        const char *name_end = equal == NULL ? stop : equal;
        Text found = decoded(pair, name_end - pair, true);
        bool is_it = rob_text_compare(&found, name) == 0;
        rob_text_free(&found);
        if (is_it) {
            *to = equal == NULL ? (Text){NULL, 0, 0} : decoded(equal + 1, stop - equal - 1, true);
            return true;
        }
        pair = stop + 1;
    }
    return false;
}

// `/tasks/a%20b` has two parts.
void rob_request_parts(const Text *path, List *to) {
    const char *part = path->data;
    const char *end = part + path->length;
    while (part < end) {
        const char *stop = memchr(part, '/', (size_t)(end - part));
        stop = stop == NULL ? end : stop;
        if (stop > part) {
            Text text = decoded(part, stop - part, false);
            rob_list_grow(to, sizeof(Text), 1);
            ((Text *)(void *)to->data)[to->size++] = text;
        }
        part = stop + 1;
    }
}

#endif

// Adds a text that comes from the system: what is not UTF-8 becomes U+FFFD.
static void add_unknown(Text *to, char *data, int64_t length) {
    for (int64_t i = 0; i < length;) {
        int64_t bytes = check_character((unsigned char *)data + i, length - i);
        if (bytes == 0) {
            add_words(to, "\xEF\xBF\xBD");
            bytes = 1;
        } else {
            add_c(to, data + i, bytes);
        }
        i += bytes;
    }
}

// The same text for a `native` function, with the zero that ends it in C. C stops at the first zero.
char *rob_native_text(const Text *text) {
    if (text == NULL) {
        return NULL; // a `String?` without a value
    }
    char *copy = malloc((size_t)text->length + 1);
    if (copy == NULL) {
        no_memory();
    }
    if (text->length > 0) {
        memcpy(copy, text->data, (size_t)text->length);
    }
    copy[text->length] = 0;
    return copy;
}

void rob_native_free(char *text) {
    free(text);
}

#ifdef ROB_SERVER
// A panic never goes from a lambda back to the server through the code of C, which would not finish
// its work: the program ends.
void rob_native_begin(void) { locks++; }
void rob_native_end(void) { locks--; }
#endif

// Copies what C gives. False if there is nothing.
bool rob_native_result(char *text, Text *to) {
    if (text != NULL) {
        add_unknown(to, text, (int64_t)strlen(text));
    }
    return text != NULL;
}

// What `main` received. The first one is the name of the program.
static int argument_count = 0;
static char **all_arguments = NULL;

void rob_keep_arguments(int32_t count, char **arguments) {
    argument_count = count;
    all_arguments = arguments;
}

void rob_arguments(List *to) {
#ifdef _WIN32
    if (argument_count == 0) {
        return; // a test
    }
    // Those that `main` receives have lost the characters of the other languages.
    wchar_t **wide = CommandLineToArgvW(GetCommandLineW(), &argument_count);
    if (wide == NULL) {
        no_memory();
    }
    all_arguments = some_memory((size_t)argument_count * sizeof(char *));
    for (int i = 0; i < argument_count; i++) {
        all_arguments[i] = from_wide(wide[i]);
    }
    LocalFree(wide);
#endif
    for (int i = 1; i < argument_count; i++) {
        Text text = {NULL, 0, 0};
        add_unknown(&text, all_arguments[i], (int64_t)strlen(all_arguments[i]));
        rob_list_grow(to, sizeof(Text), 1);
        ((Text *)(void *)to->data)[to->size++] = text;
    }
#ifdef _WIN32
    for (int i = 0; i < argument_count; i++) {
        free(all_arguments[i]);
    }
    free(all_arguments);
#endif
}

// False if it does not exist.
bool rob_env(const Text *name, Text *to) {
    // Some systems would only read the start of such a name.
    size_t length = (size_t)name->length;
    if (length == 0 || memchr(name->data, 0, length) || memchr(name->data, '=', length)) {
        return false;
    }
    Text end = {NULL, 0, 0};
    rob_text_add(&end, name);
    add_c(&end, "", 1);
#ifdef _WIN32
    char *value = variable(end.data);
#else
    char *value = getenv(end.data);
#endif
    rob_text_free(&end);
    if (value == NULL) {
        return false;
    }
    add_unknown(to, value, (int64_t)strlen(value));
#ifdef _WIN32
    free(value);
#endif
    return true;
}

static const char *const log_names[] = {"debug", "info", "warn", "error"};

// The lowest rank to write, from a value such as `warn` or `35`. False if it is something else.
static bool read_rank(const char *value, int32_t *rank) {
    for (int32_t level = 0; level < 4; level++) {
        const char *name = log_names[level];
        size_t at = 0;
        while (name[at] != 0 && (value[at] | 32) == name[at]) {
            at++;
        }
        if (name[at] == 0 && value[at] == 0) {
            *rank = (level + 1) * 10;
            return true;
        }
    }
    char *end;
    errno = 0;
    long number = strtol(value, &end, 10);
    *rank = (int32_t)number;
    return end != value && *end == 0 && errno == 0 && number >= INT32_MIN && number <= INT32_MAX;
}

static int32_t lowest_rank(void) {
    int32_t rank = 20;
#ifdef _WIN32
    char *value = variable("LOG_LEVEL");
#else
    const char *value = getenv("LOG_LEVEL");
#endif
    if (value != NULL && value[0] != 0 && !read_rank(value, &rank)) {
        rank = 20;
        fprintf(stderr, "LOG_LEVEL is '%s': write debug, info, warn, error or a number\n", value);
    }
#ifdef _WIN32
    free(value);
#endif
    return rank;
}

// Whether to write the messages of this rank.
bool rob_wants_log(int32_t rank) {
    // 0: nobody read the variable yet. 1: a thread does. 2: `lowest` is ready.
    static int state = 0;
    static int32_t lowest;
    if (__atomic_load_n(&state, __ATOMIC_ACQUIRE) != 2) {
        int unread = 0;
        if (__atomic_compare_exchange_n(&state, &unread, 1, false, __ATOMIC_ACQUIRE,
                                        __ATOMIC_ACQUIRE)) {
            lowest = lowest_rank();
            __atomic_store_n(&state, 2, __ATOMIC_RELEASE);
        }
        while (__atomic_load_n(&state, __ATOMIC_ACQUIRE) != 2) {
        }
    }
    return rank >= lowest;
}

// `2026-12-27T15:04:07Z INFO  listening on 8080`
void rob_log(const Text *level, const Text *message) {
    time_t now = time(NULL);
    struct tm at;
    gmtime_r(&now, &at);
    char date[80];
    snprintf(date, sizeof date, "%04d-%02d-%02dT%02d:%02d:%02dZ ", at.tm_year + 1900,
             at.tm_mon + 1, at.tm_mday, at.tm_hour, at.tm_min, at.tm_sec);
    Text line = {NULL, 0, 0};
    add_words(&line, date);
    rob_text_add(&line, level);
    for (int64_t size = level->length; size < 6; size++) {
        add_c(&line, " ", 1);
    }
    if (level->length >= 6) {
        add_c(&line, " ", 1);
    }
    // The next lines of a message start with spaces: none of them can look like another message.
    int64_t start = 0;
    for (int64_t index = 0; index < message->length; index++) {
        if (message->data[index] == '\n') {
            add_c(&line, message->data + start, index + 1 - start);
            add_c(&line, "  ", 2);
            start = index + 1;
        }
    }
    add_c(&line, message->data + start, message->length - start);
    rob_print_error(&line);
    rob_text_free(&line);
}

// A line that the user types. False at the end.
bool rob_read_line(Text *to) {
    fflush(stdout); // the question
    char *line = NULL;
    size_t size = 0;
    ssize_t length = getline(&line, &size, stdin);
    if (length >= 0) {
        int64_t end = without_end(line, length);
        add_unknown(to, line, end);
    }
    free(line);
    return length >= 0;
}
