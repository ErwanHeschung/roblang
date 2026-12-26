// What every Rob program needs at run time. `rob build` compiles it with the program.
//
// A name that starts with `rob_` belongs to this file. The functions of the program start with
// `rob.`, which C cannot write.

#define _DEFAULT_SOURCE // for `getline` and `fwrite_unlocked`

#include <errno.h>
#include <inttypes.h>
#include <math.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/types.h>
#include <unistd.h>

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

// The test that `rob test` asks for.
int32_t rob_test_number(int32_t count, char **args) { return count > 1 ? atoi(args[1]) : -1; }

static _Noreturn void no_memory(void) {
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
static Position last_place = {NULL, 0, 0};
static Position last_end = {NULL, 0, 0};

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

// For each number of blocks, the memory that is free.
static Free *free_memory[SMALL_BLOCKS + 1];
// The rest of the last piece that came from the system.
static char *piece = NULL;
static size_t piece_size = 0;

static void *new_memory(size_t size) {
    static size_t next_size = 1 << 12;
    if (piece_size < size) {
        // At most 256 bytes of the old piece are lost. The next pieces are larger and larger, so a
        // small program stays small.
        piece = malloc(next_size);
        if (piece == NULL) {
            no_memory();
        }
        piece_size = next_size;
        next_size = next_size < LARGEST_PIECE ? next_size * 2 : next_size;
    }
    void *memory = piece;
    piece += size;
    piece_size -= size;
    return memory;
}

// At most `SMALL_BLOCKS` blocks.
static void *take_blocks(size_t blocks) {
    Free *memory = free_memory[blocks];
    if (memory == NULL) {
        return new_memory(blocks * BLOCK);
    }
    free_memory[blocks] = memory->next;
    return memory;
}

static void give_blocks(void *data, size_t blocks) {
    Free *memory = data;
    memory->next = free_memory[blocks];
    free_memory[blocks] = memory;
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
    text->data = data;
    text->capacity = capacity;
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
        grow_text(text, length);
    }
    memcpy(text->data + text->length, more->data, (size_t)more->length);
    text->length = length;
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
    for (int64_t i = 0; i < text->length; i++) {
        rob_hash_add(hash, (unsigned char)text->data[i]);
    }
    rob_hash_add(hash, text->length);
}

// A program has a single thread, so nothing else writes at the same time.
#ifdef __GLIBC__
#define write_bytes fwrite_unlocked
#else
#define write_bytes fwrite
#endif

void rob_print(const Text *text) {
    if (text->length > 0) {
        write_bytes(text->data, 1, (size_t)text->length, stdout);
    }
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
    if (counts_of(object)->handles++ == INT32_MAX) {
        no_memory();
    }
}

// Lets the memory go, once nothing in it can be used.
void rob_free(void *object) {
    if (object == NULL || --counts_of(object)->handles > 0) {
        return;
    }
    Counts *counts = counts_of(object);
    if (counts->blocks == 0) {
        free(counts);
        return;
    }
    give_blocks(counts, (size_t)counts->blocks);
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
    return (c >= 9 && c <= 13) || c == ' ' || c == 0x85 || c == 0xA0 || c == 0x1680 ||
           (c >= 0x2000 && c <= 0x200A) || c == 0x2028 || c == 0x2029 || c == 0x202F ||
           c == 0x205F || c == 0x3000;
}

void rob_text_trim(Text *to, const Text *text) {
    int64_t first = 0;
    int64_t end = 0;
    bool has_started = false;
    for (int64_t i = 0; i < text->length;) {
        uint32_t c;
        int64_t next = i + read_character(text->data + i, &c);
        if (!rob_char_is_space(c)) {
            first = has_started ? first : i;
            has_started = true;
            end = next;
        }
        i = next;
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

// Before the elements: those that `rob_end` must destroy.
typedef struct {
    int64_t first;
    int64_t end;
} Elements;

static _Noreturn void too_many(void) {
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
    Elements *elements = realloc(old, sizeof(Elements) + (size_t)bytes);
    if (elements == NULL) {
        no_memory();
    }
    list->data = (char *)(elements + 1);
    list->capacity = capacity;
}

void rob_list_free(void *data) { free((Elements *)data - 1); }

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
    ((Elements *)(void *)list->data)[-1] = (Elements){first, list->size};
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
    fflush(stdout);
    const char *plural = size == 1 ? "" : "s";
    fprintf(stderr, "panic in '%s': there is no element %" PRId64 " in a list of %" PRId64
                    " element%s\n", function, index, size, plural);
    exit(101);
}

// The order of `count` keys, from the smallest one. Equal keys stay in the same order.
int32_t *rob_sort(const char *keys, int64_t width, int64_t count,
                  int32_t (*compare)(const void *a, const void *b)) {
    size_t bytes = (size_t)(count > 0 ? count : 1) * sizeof(int32_t);
    int32_t *from = malloc(bytes);
    int32_t *to = malloc(bytes);
    if (from == NULL || to == NULL) {
        no_memory();
    }
    for (int64_t i = 0; i < count; i++) {
        from[i] = (int32_t)i;
    }
    for (int64_t half = 1; half < count; half *= 2) {
        for (int64_t start = 0; start < count; start += 2 * half) {
            int64_t middle = start + half < count ? start + half : count;
            int64_t end = middle + half < count ? middle + half : count;
            int64_t a = start;
            int64_t b = middle;
            for (int64_t i = start; i < end; i++) {
                bool is_first = b == end;
                if (!is_first && a < middle) {
                    is_first = compare(keys + from[a] * width, keys + from[b] * width) <= 0;
                }
                to[i] = is_first ? from[a++] : from[b++];
            }
        }
        int32_t *other = from;
        from = to;
        to = other;
    }
    free(to);
    return from;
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

static uint32_t short_hash(uint64_t hash) { return (uint32_t)(hash ^ hash >> 32); }

static void new_map(List *map, int64_t width, int64_t capacity) {
    int64_t start = table_start(width, capacity);
    Elements *elements = malloc(sizeof(Elements) + (size_t)(start + capacity * 12));
    if (elements == NULL) {
        no_memory();
    }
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
    if (map->capacity > 0) {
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
            for (int64_t i = 0; i < map->size; i++) {
                add_place(&to, to.hashes[i], i);
            }
            rob_list_free(map->data);
        }
        larger.size = map->size;
        *map = larger;
    }
    Table table = table_of(map, width);
    table.hashes[map->size] = short_hash(hash);
    add_place(&table, short_hash(hash), map->size);
    map->size++;
}

// The next element with this hash, or -1. `tries` starts at 0.
int64_t rob_map_next(const List *map, int64_t width, uint64_t hash, int64_t *tries) {
    if (map->size == 0) {
        return -1;
    }
    Table table = table_of(map, width);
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

// Removes an element, and puts the last one there.
void rob_map_remove(List *map, int64_t width, int64_t index) {
    Table table = table_of(map, width);
    uint32_t hole = place_of(&table, index);
    // The next ones could have been here.
    for (uint32_t next = (hole + 1) & table.mask; table.places[next] != 0;
         next = (next + 1) & table.mask) {
        uint32_t wanted = table.hashes[table.places[next] - 1];
        if (((next - wanted) & table.mask) >= ((next - hole) & table.mask)) {
            table.places[hole] = table.places[next];
            hole = next;
        }
    }
    table.places[hole] = 0;
    int64_t last = map->size - 1;
    if (index != last) {
        table.places[place_of(&table, last)] = (uint32_t)index + 1;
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
    memcpy(table.places, from.places, (size_t)map->capacity * 8);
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

bool rob_file_open(const Text *path, int32_t mode, File **result, Text *error) {
    char *name = c_text(path);
    if (name == NULL) {
        add_words(error, "cannot open a path that contains a zero");
        return false;
    }
    char modes[] = {(char)mode, 0};
    FILE *stream = fopen(name, modes);
    if (stream == NULL) {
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

// A line that the user types. False at the end.
bool rob_read_line(Text *to) {
    fflush(stdout); // the question
    char *line = NULL;
    size_t size = 0;
    ssize_t length = getline(&line, &size, stdin);
    if (length >= 0) {
        int64_t end = without_end(line, length);
        for (int64_t i = 0; i < end;) {
            int64_t bytes = check_character((unsigned char *)line + i, end - i);
            if (bytes == 0) {
                add_words(to, "\xEF\xBF\xBD");
                bytes = 1;
            } else {
                add_c(to, line + i, bytes);
            }
            i += bytes;
        }
    }
    free(line);
    return length >= 0;
}
