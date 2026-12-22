#include <math.h>
#include <errno.h>

/* bit by bit, correctly rounded */
double sqrt(double v)
{
    union { double d; unsigned long u; } x;
    unsigned long m, r = 0, rem = 0;
    int e, i;

    x.d = v;
    e = (int)(x.u >> 23 & 0xff);
    if (e == 0)
        return 0;
    if ((long)x.u < 0) {
        errno = EDOM;
        return NAN;
    }
    if (e == 255)
        return v;
    m = (x.u & 0x7fffffUL) | 0x800000UL;
    e -= 127;
    if (e & 1)
        m <<= 1;
    e >>= 1;
    /* 2 * 25 bits of root argument: m * 2^25 */
    m <<= 7;
    for (i = 0; i < 25; i++) {
        unsigned long t;
        rem = rem << 2 | m >> 30;
        m <<= 2;
        t = r << 2 | 1;
        r <<= 1;
        if (rem >= t) {
            rem -= t;
            r |= 1;
        }
    }
    /* 25 bits: the last one decides the rounding, a tie is impossible */
    r = (r + 1) >> 1;
    x.u = ((unsigned long)(e + 126) << 23) + r;
    return x.d;
}
