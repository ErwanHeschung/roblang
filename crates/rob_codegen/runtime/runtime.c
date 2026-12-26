// What every Rob program needs at run time. `rob build` compiles it with the program.
//
// A name that starts with `rob_` belongs to this file. The functions of the program start with
// `rob.`, which C cannot write.

#include <inttypes.h>
#include <math.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

// A `String`. `rob_codegen` knows the order of the fields.
typedef struct {
    char *data; // UTF-8, without a zero at the end
    int64_t length;
    int64_t capacity; // 0 if `data` is a part of the program, which is never freed
} Text;

_Noreturn void rob_panic(const char *function, const Text *message) {
    fflush(stdout);
    fprintf(stderr, "panic in '%s': ", function);
    fwrite(message->data, 1, (size_t)message->length, stderr);
    fputc('\n', stderr);
    exit(101);
}

static _Noreturn void no_memory(void) {
    fflush(stdout);
    fputs("panic: there is no memory left\n", stderr);
    exit(101);
}

void rob_text_add(Text *text, const Text *more) {
    if (more->length == 0) {
        return;
    }
    int64_t length;
    if (__builtin_add_overflow(text->length, more->length, &length) || length > INT64_MAX / 2) {
        no_memory();
    }
    if (length > text->capacity) {
        int64_t capacity = length < 16 ? 16 : length * 2;
        char *data = realloc(text->capacity == 0 ? NULL : text->data, (size_t)capacity);
        if (data == NULL) {
            no_memory();
        }
        if (text->capacity == 0 && text->length > 0) {
            memcpy(data, text->data, (size_t)text->length);
        }
        text->data = data;
        text->capacity = capacity;
    }
    memcpy(text->data + text->length, more->data, (size_t)more->length);
    text->length = length;
}

static void add_c(Text *text, char *more, int64_t length) {
    Text part = {more, length, 0};
    rob_text_add(text, &part);
}

void rob_text_add_int(Text *text, int64_t value) {
    char digits[32];
    add_c(text, digits, snprintf(digits, sizeof digits, "%" PRId64, value));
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

void rob_text_free(Text *text) {
    if (text->capacity > 0) {
        free(text->data);
    }
}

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
    for (int64_t i = 0; i < text->length; i++) {
        rob_hash_add(hash, (unsigned char)text->data[i]);
    }
    rob_hash_add(hash, text->length);
}

void rob_print(const Text *text) { fwrite(text->data, 1, (size_t)text->length, stdout); }

// Before each object that has its own memory: how many owners it has, and how many handles keep the
// memory. All the owners count for one handle, so the last one destroys the object, then lets the
// memory go. An object with a single owner never changes the first number.
typedef struct {
    int64_t owners;
    int64_t handles;
} Counts;

static Counts *counts_of(void *object) { return (Counts *)object - 1; }

void *rob_new(int64_t size) {
    Counts *counts = malloc(sizeof(Counts) + (size_t)size);
    if (counts == NULL) {
        no_memory();
    }
    *counts = (Counts){.owners = 1, .handles = 1};
    return counts + 1;
}

// One more owner.
void rob_share(void *object) { counts_of(object)->owners++; }

// One owner less. Whether it was the last one, which must destroy the object.
bool rob_leave(void *object) {
    // A value that was given away is made of zeros.
    return object != NULL && --counts_of(object)->owners == 0;
}

// One more `weak` handle.
void rob_watch(void *object) { counts_of(object)->handles++; }

// Lets the memory go, once nothing in it can be used.
void rob_free(void *object) {
    if (object != NULL && --counts_of(object)->handles == 0) {
        free(counts_of(object));
    }
}

typedef struct {
    void *object;
    bool (*destroy)(void *object);
} Ending;

// The objects that wait for their end.
static Ending *endings = NULL;
static size_t ending_count = 0;
static size_t ending_capacity = 0;
static bool is_ending = false;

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
    destroy(object);
    while (ending_count > 0) {
        Ending next = endings[--ending_count];
        next.destroy(next.object);
    }
    is_ending = false;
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
