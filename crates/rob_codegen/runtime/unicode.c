// Small and capital letters. `unicode.rs` writes the tables.

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct {
    char *data;
    int64_t length;
    int64_t capacity;
} Text;

typedef struct {
    uint32_t from;
    uint32_t to[3]; // zeros at the end
} Case;

typedef struct {
    uint32_t first;
    uint32_t last;
} Range;

// TABLES

void rob_text_add_char(Text *text, uint32_t c);
char *rob_text_place(Text *text, int64_t more);

#define COUNT(table) (sizeof(table) / sizeof((table)[0]))

static const Case *find(const Case *table, size_t count, uint32_t c) {
    size_t first = 0;
    while (count > 0) {
        size_t half = count / 2;
        const Case *middle = &table[first + half];
        if (middle->from == c) {
            return middle;
        }
        if (middle->from < c) {
            first += half + 1;
            count -= half + 1;
        } else {
            count = half;
        }
    }
    return NULL;
}

static bool is_between(uint32_t c, uint32_t first, uint32_t last) { return c - first <= last - first; }

bool rob_char_is_letter(uint32_t c) {
    if (c < 0x80) {
        return is_between(c | 0x20, 'a', 'z');
    }
    size_t first = 0;
    size_t end = COUNT(letters);
    while (first < end) {
        size_t middle = first + (end - first) / 2;
        if (letters[middle].last < c) {
            first = middle + 1;
        } else {
            end = middle;
        }
    }
    return first < COUNT(letters) && letters[first].first <= c;
}

static uint32_t change(const Case *found, uint32_t c) {
    return found == NULL || found->to[1] != 0 ? c : found->to[0];
}

// In ASCII, a small letter and its capital have one bit that changes.
static uint32_t change_ascii(uint32_t c, uint32_t first) {
    return is_between(c, first, first + 25) ? c ^ 0x20 : c;
}

uint32_t rob_char_lower(uint32_t c) {
    if (c < 0x80) {
        return change_ascii(c, 'A');
    }
    return change(find(lower, COUNT(lower), c), c);
}

uint32_t rob_char_upper(uint32_t c) {
    if (c < 0x80) {
        return change_ascii(c, 'a');
    }
    return change(find(upper, COUNT(upper), c), c);
}

static int64_t read(const Text *text, int64_t at, uint32_t *c) {
    const unsigned char *bytes = (const unsigned char *)text->data + at;
    if (bytes[0] < 0x80) {
        *c = bytes[0];
        return at + 1;
    }
    int64_t size = bytes[0] < 0xE0 ? 2 : bytes[0] < 0xF0 ? 3 : 4;
    *c = bytes[0] & (0xFFu >> (size + 1));
    for (int64_t i = 1; i < size; i++) {
        *c = *c << 6 | (bytes[i] & 0x3F);
    }
    return at + size;
}

static void add(Text *to, const Case *found, uint32_t c) {
    if (found == NULL) {
        rob_text_add_char(to, c);
        return;
    }
    for (int i = 0; i < 3 && found->to[i] != 0; i++) {
        rob_text_add_char(to, found->to[i]);
    }
}

// Changes the ASCII characters that start at `from`, and gives where they end. `first` is the first
// letter that changes.
static int64_t add_ascii(Text *to, const Text *text, int64_t from, uint32_t first) {
    const unsigned char *bytes = (const unsigned char *)text->data;
    int64_t end = from;
    while (end < text->length && bytes[end] < 0x80) {
        end++;
    }
    if (end > from) {
        char *place = rob_text_place(to, end - from);
        for (int64_t i = 0; i < end - from; i++) {
            place[i] = (char)change_ascii(bytes[from + i], first);
        }
        to->length += end - from;
    }
    return end;
}

static bool is_letter_before(const Text *text, int64_t at) {
    if (at == 0) {
        return false;
    }
    do {
        at--;
    } while ((text->data[at] & 0xC0) == 0x80);
    uint32_t c;
    read(text, at, &c);
    return rob_char_is_letter(c);
}

static bool is_letter_at(const Text *text, int64_t at) {
    uint32_t c = 0;
    if (at < text->length) {
        read(text, at, &c);
    }
    return rob_char_is_letter(c);
}

void rob_text_lower(Text *to, const Text *text) {
    for (int64_t i = add_ascii(to, text, 0, 'A'); i < text->length;) {
        uint32_t c;
        int64_t next = read(text, i, &c);
        // The Greek sigma has another form at the end of a word.
        if (c == 0x3A3 && is_letter_before(text, i) && !is_letter_at(text, next)) {
            rob_text_add_char(to, 0x3C2);
        } else {
            add(to, find(lower, COUNT(lower), c), c);
        }
        i = add_ascii(to, text, next, 'A');
    }
}

void rob_text_upper(Text *to, const Text *text) {
    for (int64_t i = add_ascii(to, text, 0, 'a'); i < text->length;) {
        uint32_t c;
        i = read(text, i, &c);
        add(to, find(upper, COUNT(upper), c), c);
        i = add_ascii(to, text, i, 'a');
    }
}
