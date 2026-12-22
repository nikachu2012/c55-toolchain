#include <stdlib.h>
#include <c55sim.h>

static void (*table[32])(void);
static int count;

int atexit(void (*f)(void))
{
    if (count == 32)
        return -1;
    table[count++] = f;
    return 0;
}

void exit(int code)
{
    while (count > 0)
        table[--count]();
    _Exit(code);
}

void _Exit(int code)
{
    _c55_semihost(0, code);
    for (;;)
        ;
}

void abort(void)
{
    _Exit(134);
}
