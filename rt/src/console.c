/* Character input and output. Define these functions in a program to use a real device. */
#include <c55sim.h>

int _c55_putchar(int fd, int c)
{
    _c55_semihost(fd == 2 ? 2 : 1, c);
    return c;
}

int _c55_getchar(void)
{
    return _c55_semihost(4, 0);
}
