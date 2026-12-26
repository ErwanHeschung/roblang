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

bool rob_char_is_letter(uint32_t c) {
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

uint32_t rob_char_lower(uint32_t c) { return change(find(lower, COUNT(lower), c), c); }

uint32_t rob_char_upper(uint32_t c) { return change(find(upper, COUNT(upper), c), c); }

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

void rob_text_lower(Text *to, const Text *text) {
    bool is_after_letter = false;
    for (int64_t i = 0; i < text->length;) {
        uint32_t c;
        i = read(text, i, &c);
        uint32_t next = 0;
        if (i < text->length) {
            read(text, i, &next);
        }
        // The Greek sigma has another form at the end of a word.
        if (c == 0x3A3 && is_after_letter && !rob_char_is_letter(next)) {
            rob_text_add_char(to, 0x3C2);
        } else {
            add(to, find(lower, COUNT(lower), c), c);
        }
        is_after_letter = rob_char_is_letter(c);
    }
}

void rob_text_upper(Text *to, const Text *text) {
    for (int64_t i = 0; i < text->length;) {
        uint32_t c;
        i = read(text, i, &c);
        add(to, find(upper, COUNT(upper), c), c);
    }
}
