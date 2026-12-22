#include <assert.h>
#include <stdio.h>
#include <stdlib.h>

void _c55_assert(const char *e, const char *file, int line)
{
    static char num[6];
    int i = 5;
    fputs(file, stderr);
    fputs(":", stderr);
    do
        num[--i] = line % 10 + '0';
    while ((line /= 10) && i);
    fputs(num + i, stderr);
    fputs(": assertion failed: ", stderr);
    fputs(e, stderr);
    fputs("\n", stderr);
    abort();
}
