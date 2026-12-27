// What a header can have, for `bind.rs`.
#ifndef ALL_H
#define ALL_H
#include "other.h"

#define SIZE 10
#define TWICE (SIZE * 2 + 1)
#define BITS ((1 << 4) | 0x3 | 0100)
#define NOT_ONE (~1)
#define UNSIGNED 0xFFFFFFFF
#define LARGE 0x100000000
#define LONG 5L
#define SMALLEST (-2147483647 - 1)
#define LETTER 'a'
#define HALF 0.5f
#define NEGATIVE (-2.5)
#define NAME "a$b"
#define _HIDDEN 1
#define EMPTY
#define CALL(x) ((x) + 1)
#define A_TYPE unsigned int
#define LOOP LOOP
#define LOGIC (1 || 0)
#define BY_ZERO (1 / 0)
#define GONE 1
#undef GONE
#define macro_too(x) macro_too(x)

enum color { RED, GREEN = SIZE, BLUE, MIXED = GREEN | 1, FAR = -5, NEXT };
typedef enum { ONE = 1 } one_t;

typedef struct point { int x, y; struct { int z; } in; } point, *point_ref;
typedef unsigned char byte;
typedef int (*compare)(const void *, const void *);
typedef int operation(int a, int b);
typedef const char *word;
typedef int four[4];

struct point { int again; };
extern int variable;
static inline int hidden(int x) { if (x) { return 1; } return 2; }
extern __inline__ __attribute__((__gnu_inline__)) int also_hidden(void) { return 1; }

void nothing(void);
int no_params();
extern int several(int), with_names(long a, short b);
unsigned long long int mixed_words(long unsigned int a, signed char b, unsigned short c, char d);
unsigned char small_result(byte a, _Bool b, float c, double d);
const char *text(const char *a, const byte *b, char *buffer, const word c);
char *to_free(void);
void outs(int *a, double *b, _Bool *c, void **d, point **e, const int *f, unsigned char *g, short *h);
void arrays(int a[], const char *b[], four c, char d[SIZE]);
point_ref objects(point *a, const point *b, struct unknown *c, one_t d, enum color e);
void callbacks(compare a, int (*b)(int), operation c, void (*)(void));
void (*returns_function(int a, void (*b)(int)))(int);
operation declared_by_type;
int (parentheses)(int a);
int macro_too(int a);
int words(int in, int match, int _a, int __b, int b);
int attributes(const char *__restrict a, int b __attribute__((unused))) __attribute__((nonnull(1)));
int renamed(int a) __asm__("other_name");
int twice(int a);
int twice(int a);

int variadic(const char *format, ...);
point by_value(int a);
int struct_param(point a);
long double too_long(long double a);
int fun(int a);
int rob_new(int a);
int nullable_after_errors(int a);
#endif
