/* %f, %e and %g with exact decimal conversion of a 24-bit significand. */
#include <string.h>
#include "format.h"

#define INT 11                          /* base 10000 digits before the point (39 decimals) */
#define ALL 50                          /* 2^-149 needs 149 decimals after it */

static char dig[4 * ALL + 2];           /* decimal digits as numbers; dig[0] is spare for a carry */

/* Fills dig; returns the position of the decimal point, *len gets the number of digits. */
static int expand(unsigned long bits, int *len)
{
    unsigned b[ALL];
    int e = (int)(bits >> 23 & 0xff) - 150, i, top = INT - 1, end = INT, k;
    unsigned long m = bits & 0x7fffffUL, t;

    if (e == -150)
        m = 0;
    else
        m |= 0x800000UL;
    memset(b, 0, sizeof b);
    b[INT - 1] = (unsigned)(m % 10000);
    b[INT - 2] = (unsigned)(m / 10000);
    if (m >= 10000)
        top = INT - 2;
    while (m && e > 0) {
        k = e > 14 ? 14 : e;
        t = 0;
        for (i = end - 1; i >= top; i--) {
            t += (unsigned long)b[i] << k;
            b[i] = (unsigned)(t % 10000);
            t /= 10000;
        }
        while (t) {
            b[--top] = (unsigned)(t % 10000);
            t /= 10000;
        }
        e -= k;
    }
    while (m && e < 0) {
        /* 10000 is divisible by 16, so a shift by 4 adds exactly one digit group */
        unsigned r = 0, mask;
        k = e < -4 ? 4 : -e;
        mask = (1u << k) - 1;
        for (i = top; i < end; i++) {
            unsigned v = b[i];
            b[i] = (v >> k) + r;
            r = (v & mask) * (10000u >> k);
        }
        if (r)
            b[end++] = r;
        e += k;
    }
    dig[0] = 0;
    for (i = 0; i < end; i++) {
        unsigned v = b[i];
        for (k = 3; k >= 0; k--) {
            dig[1 + 4 * i + k] = v % 10;
            v /= 10;
        }
    }
    *len = 4 * end + 1;
    return 4 * INT + 1;
}

/* Keep n digits, round half to even. */
static void round_at(int n, int *len)
{
    int i, up;
    if (n >= *len || n < 0) {
        for (i = *len; i < n; i++)
            ;
        return;
    }
    up = dig[n] > 5;
    if (dig[n] == 5) {
        for (i = n + 1; i < *len && !dig[i]; i++)
            ;
        up = i < *len || (n > 0 && (dig[n - 1] & 1));
    }
    *len = n;
    if (up)
        for (i = n - 1; i >= 0; i--) {
            if (++dig[i] < 10)
                break;
            dig[i] = 0;
        }
}

static int digit(int i, int len)
{
    return i < len && i >= 0 ? dig[i] + '0' : '0';
}

void _c55_float(void *o, int fl, int width, int prec, int conv, double v)
{
    static char s[64];
    union { double d; unsigned long u; } x;
    const char *pre;
    int len, pt, i, n = 0, g = 0, ex = 0, zeros = 0, up = conv < 'a', first;

    x.d = v;
    pre = (long)x.u < 0 ? "-" : fl & 2 ? "+" : fl & 4 ? " " : "";
    x.u &= 0x7fffffffUL;
    if (x.u >= 0x7f800000UL) {
        _c55_format_field(o, fl & ~16, width, pre, 0, x.u > 0x7f800000UL ? (up ? "NAN" : "nan") : (up ? "INF" : "inf"), 3);
        return;
    }
    conv |= 32;
    if (prec < 0)
        prec = 6;
    if (prec > 40)
        prec = 40;
    pt = expand(x.u, &len);
    for (first = 0; first < len && !dig[first]; first++)
        ;
    if (conv == 'g') {
        g = 1;
        if (prec == 0)
            prec = 1;
    }
    if (conv != 'f') {
        if (first == len) {
            ex = 0;
            first = pt - 1;
        } else {
            round_at(first + (g ? prec : prec + 1), &len);
            if (first > 0 && dig[first - 1])
                first--;
            ex = pt - 1 - first;
        }
        if (g) {
            if (ex >= -4 && ex < prec) {
                conv = 'f';
                prec -= ex + 1;
            } else {
                conv = 'e';
                prec--;
            }
        }
    } else {
        round_at(pt + prec, &len);
    }
    if (g && !(fl & 8)) {
        /* no trailing zeros */
        int base = conv == 'f' ? pt : first + 1;
        while (prec > 0 && digit(base + prec - 1, len) == '0')
            prec--;
    }
    if (conv == 'f') {
        for (i = 0; i < pt - 1 && !dig[i]; i++)
            ;
        for (; i < pt && n < 41; i++)
            s[n++] = digit(i, len);
    } else {
        pt = first + 1;
        s[n++] = digit(first, len);
    }
    if (prec > 0 || (fl & 8))
        s[n++] = '.';
    for (i = 0; i < prec && n < 58; i++)
        s[n++] = digit(pt + i, len);
    if (conv == 'e') {
        s[n++] = up ? 'E' : 'e';
        s[n++] = ex < 0 ? '-' : '+';
        if (ex < 0)
            ex = -ex;
        s[n++] = ex / 10 + '0';
        s[n++] = ex % 10 + '0';
    }
    if ((fl & 16) && !(fl & 1))
        zeros = width - n - (int)strlen(pre);
    _c55_format_field(o, fl, width, pre, zeros > 0 ? zeros : 0, s, n);
}
