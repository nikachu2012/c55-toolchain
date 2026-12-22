#include <time.h>
#include <c55sim.h>

/* CPU instructions executed, when running on the simulator; otherwise 0. */
clock_t clock(void)
{
    unsigned long (*f)(int, int) = (unsigned long (*)(int, int))_c55_cycles;
    return f(3, 0);
}

time_t time(time_t *t)
{
    if (t)
        *t = (time_t)-1;
    return (time_t)-1;
}
