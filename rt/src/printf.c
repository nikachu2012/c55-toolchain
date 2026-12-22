#include <stdio.h>
#include "format.h"

static void to_file(int c, void *f)
{
    fputc(c, f);
}

int vfprintf(FILE *f, const char *fmt, va_list ap)
{
    _c55_format_float = _c55_float;
    return _c55_format(to_file, f, fmt, ap);
}

int vprintf(const char *fmt, va_list ap)
{
    return vfprintf(stdout, fmt, ap);
}

int fprintf(FILE *f, const char *fmt, ...)
{
    va_list ap;
    int n;
    va_start(ap, fmt);
    n = vfprintf(f, fmt, ap);
    va_end(ap);
    return n;
}

int printf(const char *fmt, ...)
{
    va_list ap;
    int n;
    va_start(ap, fmt);
    n = vfprintf(stdout, fmt, ap);
    va_end(ap);
    return n;
}

/* without floating point: about half the size */
int iprintf(const char *fmt, ...);
