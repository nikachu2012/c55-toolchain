#include <stdlib.h>
#include <string.h>

typedef struct Block {
    unsigned size;                      /* words, without the header */
    unsigned used;
    struct Block *next;
} Block;

#define HEAD sizeof(Block)

extern char _sys_memory[];
extern char _SYSMEM_SIZE[];             /* the "address" is the size in bytes */

static Block *first;

static void setup(void)
{
    first = (Block *)_sys_memory;
    first->size = (unsigned)((unsigned long)_SYSMEM_SIZE >> 1) - HEAD;
    first->used = 0;
    first->next = 0;
}

void *malloc(size_t n)
{
    Block *b;
    if (!first)
        setup();
    if (n == 0 || n > 0xfff0u)
        return 0;
    n = (n + 1) & ~1u;
    for (b = first; b; b = b->next) {
        if (b->used || b->size < n)
            continue;
        if (b->size >= n + HEAD + 2) {
            Block *r = (Block *)((char *)(b + 1) + n);
            r->size = b->size - n - HEAD;
            r->used = 0;
            r->next = b->next;
            b->size = n;
            b->next = r;
        }
        b->used = 1;
        return b + 1;
    }
    return 0;
}

void free(void *p)
{
    Block *b;
    if (!p)
        return;
    ((Block *)p - 1)->used = 0;
    /* join neighbours */
    for (b = first; b && b->next;) {
        if (!b->used && !b->next->used) {
            b->size += HEAD + b->next->size;
            b->next = b->next->next;
        } else {
            b = b->next;
        }
    }
}

void *calloc(size_t n, size_t size)
{
    unsigned long t = (unsigned long)n * size;
    void *p;
    if (t > 0xfff0u)
        return 0;
    p = malloc((size_t)t);
    if (p)
        memset(p, 0, (size_t)t);
    return p;
}

void *realloc(void *p, size_t n)
{
    void *q;
    unsigned old;
    if (!p)
        return malloc(n);
    if (n == 0) {
        free(p);
        return 0;
    }
    old = ((Block *)p - 1)->size;
    if (old >= n)
        return p;
    q = malloc(n);
    if (q) {
        memcpy(q, p, old);
        free(p);
    }
    return q;
}
