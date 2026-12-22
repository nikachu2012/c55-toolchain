#include <stdio.h>
#include "format.h"

static void to_console(int c, void *f)
{
    (void)f;
    putchar(c);
}

/* printf without the floating point conversions */
int iprintf(const char *fmt, ...)
{
    va_list ap;
    int n;
    va_start(ap, fmt);
    n = _c55_format(to_console, 0, fmt, ap);
    va_end(ap);
    return n;
}
