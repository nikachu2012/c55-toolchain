#include <stdlib.h>
#include <ctype.h>
#include <errno.h>
#include <limits.h>

int errno;

int abs(int v) { return v < 0 ? -v : v; }
long labs(long v) { return v < 0 ? -v : v; }
long long llabs(long long v) { return v < 0 ? -v : v; }

div_t div(int a, int b)
{
    div_t r;
    r.quot = a / b;
    r.rem = a - r.quot * b;
    return r;
}

ldiv_t ldiv(long a, long b)
{
    ldiv_t r;
    r.quot = a / b;
    r.rem = a - r.quot * b;
    return r;
}

lldiv_t lldiv(long long a, long long b)
{
    lldiv_t r;
    r.quot = a / b;
    r.rem = a - r.quot * b;
    return r;
}

static unsigned long seed = 1;

int rand(void)
{
    seed = seed * 1103515245UL + 12345;
    return (int)(seed >> 16) & RAND_MAX;
}

void srand(unsigned s) { seed = s; }

/* common part of strtol and strtoul: magnitude, sign and overflow */
static unsigned long number(const char *s, char **end, int base, int *neg, int *over)
{
    const char *p = s;
    unsigned long v = 0, lim;
    int any = 0, d;

    *neg = *over = 0;
    while (isspace(*p))
        p++;
    if (*p == '-' || *p == '+')
        *neg = *p++ == '-';
    if ((base == 0 || base == 16) && p[0] == '0' && (p[1] | 32) == 'x' && isxdigit(p[2])) {
        p += 2;
        base = 16;
    }
    if (base == 0)
        base = *p == '0' ? 8 : 10;
    lim = ULONG_MAX / base;
    for (;; p++) {
        d = isdigit(*p) ? *p - '0' : isalpha(*p) ? (*p | 32) - 'a' + 10 : 99;
        if (d >= base)
            break;
        any = 1;
        if (v > lim || v * base > ULONG_MAX - d)
            *over = 1;
        v = v * base + d;
    }
    if (end)
        *end = (char *)(any ? p : s);
    return v;
}

long strtol(const char *s, char **end, int base)
{
    int neg, over;
    unsigned long v = number(s, end, base, &neg, &over);
    if (over || v > (unsigned long)LONG_MAX + neg) {
        errno = ERANGE;
        return neg ? LONG_MIN : LONG_MAX;
    }
    return neg ? -v : v;
}

unsigned long strtoul(const char *s, char **end, int base)
{
    int neg, over;
    unsigned long v = number(s, end, base, &neg, &over);
    if (over) {
        errno = ERANGE;
        return ULONG_MAX;
    }
    return neg ? -v : v;
}

int atoi(const char *s) { return (int)strtol(s, 0, 10); }
long atol(const char *s) { return strtol(s, 0, 10); }

void *bsearch(const void *key, const void *base, size_t n, size_t size, int (*cmp)(const void *, const void *))
{
    const char *b = base;
    while (n) {
        const char *m = b + (n >> 1) * size;
        int c = cmp(key, m);
        if (c == 0)
            return (void *)m;
        if (c > 0) {
            b = m + size;
            n -= (n >> 1) + 1;
        } else {
            n >>= 1;
        }
    }
    return 0;
}

static void swap(char *a, char *b, size_t n)
{
    while (n--) {
        char t = *a;
        *a++ = *b;
        *b++ = t;
    }
}

/* heap sort: no recursion, no bad cases */
void qsort(void *base, size_t n, size_t size, int (*cmp)(const void *, const void *))
{
    char *b = base;
    size_t root = n >> 1, end = n, i, c;
    if (n < 2)
        return;
    for (;;) {
        if (root) {
            root--;
        } else {
            if (--end == 0)
                return;
            swap(b, b + end * size, size);
        }
        for (i = root; (c = 2 * i + 1) < end; i = c) {
            if (c + 1 < end && cmp(b + c * size, b + (c + 1) * size) < 0)
                c++;
            if (cmp(b + i * size, b + c * size) >= 0)
                break;
            swap(b + i * size, b + c * size, size);
        }
    }
}
