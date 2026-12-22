#include <stdio.h>
#include "format.h"

typedef struct { char *p; unsigned left; } Buf;

static void to_buf(int c, void *a)
{
    Buf *b = a;
    if (b->left) {
        b->left--;
        *b->p++ = c;
    }
}

int vsnprintf(char *s, size_t size, const char *fmt, va_list ap)
{
    Buf b;
    int n;
    b.p = s;
    b.left = size ? size - 1 : 0;
    _c55_format_float = _c55_float;
    n = _c55_format(to_buf, &b, fmt, ap);
    if (size)
        *b.p = 0;
    return n;
}

int vsprintf(char *s, const char *fmt, va_list ap)
{
    return vsnprintf(s, 0x7fff, fmt, ap);
}

int snprintf(char *s, size_t size, const char *fmt, ...)
{
    va_list ap;
    int n;
    va_start(ap, fmt);
    n = vsnprintf(s, size, fmt, ap);
    va_end(ap);
    return n;
}

int sprintf(char *s, const char *fmt, ...)
{
    va_list ap;
    int n;
    va_start(ap, fmt);
    n = vsnprintf(s, 0x7fff, fmt, ap);
    va_end(ap);
    return n;
}
