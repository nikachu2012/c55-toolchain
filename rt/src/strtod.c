#include <stdlib.h>
#include <ctype.h>
#include <math.h>

/* Up to nine digits are kept; the result can be off by a few units in the last place. */
double strtod(const char *s, char **end)
{
    const char *p = s;
    unsigned long m = 0;
    int neg = 0, any = 0, e = 0, dot = 0;
    double v;

    while (isspace(*p))
        p++;
    if (*p == '-' || *p == '+')
        neg = *p++ == '-';
    for (;; p++) {
        if (*p == '.' && !dot) {
            dot = 1;
        } else if (isdigit(*p)) {
            any = 1;
            if (m < 100000000UL) {
                m = m * 10 + (*p - '0');
                e -= dot;
            } else {
                e += !dot;
            }
        } else {
            break;
        }
    }
    if (!any) {
        if (end)
            *end = (char *)s;
        return 0;
    }
    if ((*p | 32) == 'e') {
        const char *q = p + 1;
        int en = 0, x = 0;
        if (*q == '-' || *q == '+')
            en = *q++ == '-';
        if (isdigit(*q)) {
            for (; isdigit(*q); q++)
                if (x < 1000)
                    x = x * 10 + (*q - '0');
            e += en ? -x : x;
            p = q;
        }
    }
    if (end)
        *end = (char *)p;
    v = m;
    if (m) {
        if (e < -60)
            v = 0;
        else if (e > 40)
            v = HUGE_VAL;
        else {
            double f = 10, r = 1;
            int n = e < 0 ? -e : e;
            if (n > 37) {               /* 10^n alone would overflow */
                v = e < 0 ? v / 1e30 : v * 1e30;
                n -= 30;
            }
            for (; n; n >>= 1, f *= f)
                if (n & 1)
                    r *= f;
            v = e < 0 ? v / r : v * r;
        }
    }
    return neg ? -v : v;
}

double atof(const char *s)
{
    return strtod(s, 0);
}
