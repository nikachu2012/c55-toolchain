/* Formatted output: the common part of the printf family. */
#include <stdio.h>
#include <string.h>
#include <stdarg.h>
#include "format.h"

typedef unsigned long long ull;

enum { LEFT = 1, PLUS = 2, SPACE = 4, ALT = 8, ZERO = 16 };

typedef struct {
    void (*put)(int, void *);
    void *arg;
    int count;
} Out;

static void put(Out *o, int c)
{
    o->put(c, o->arg);
    o->count++;
}

static void pad(Out *o, int c, int n)
{
    while (n-- > 0)
        put(o, c);
}

/* prefix, zeros, text, and blanks around them */
static void field(Out *o, int fl, int width, const char *pre, int zeros, const char *s, int n)
{
    int len = strlen(pre) + zeros + n;
    if (!(fl & LEFT))
        pad(o, ' ', width - len);
    while (*pre)
        put(o, *pre++);
    pad(o, '0', zeros);
    width -= len;
    while (n--)
        put(o, *s++);
    if (fl & LEFT)
        pad(o, ' ', width);
}

void (*_c55_format_float)(void *out, int flags, int width, int prec, int conv, double v);

void _c55_format_field(void *o, int fl, int width, const char *pre, int zeros, const char *s, int n)
{
    field(o, fl, width, pre, zeros, s, n);
}

int _c55_format(void (*fn)(int, void *), void *arg, const char *f, va_list ap)
{
    Out out;
    Out *o = &out;
    char buf[24];

    o->put = fn;
    o->arg = arg;
    o->count = 0;
    for (; *f; f++) {
        int fl = 0, width = 0, prec = -1, size = 0, base = 10, zeros = 0, c;
        const char *pre = "";
        char *p;
        ull v;

        if (*f != '%') {
            put(o, *f);
            continue;
        }
        for (;;) {
            c = *++f;
            if (c == '-') fl |= LEFT;
            else if (c == '+') fl |= PLUS;
            else if (c == ' ') fl |= SPACE;
            else if (c == '#') fl |= ALT;
            else if (c == '0') fl |= ZERO;
            else break;
        }
        if (c == '*') {
            width = va_arg(ap, int);
            if (width < 0) {
                fl |= LEFT;
                width = -width;
            }
            c = *++f;
        } else {
            for (; c >= '0' && c <= '9'; c = *++f)
                width = width * 10 + c - '0';
        }
        if (c == '.') {
            c = *++f;
            prec = 0;
            if (c == '*') {
                prec = va_arg(ap, int);
                c = *++f;
            } else {
                for (; c >= '0' && c <= '9'; c = *++f)
                    prec = prec * 10 + c - '0';
            }
        }
        for (;; c = *++f) {
            if (c == 'l') size++;
            else if (c == 'j') size = 2;
            else if (c != 'h' && c != 'z' && c != 't' && c != 'L') break;
        }
        switch (c) {
        case 0:
            return o->count;
        case 'c':
            buf[0] = va_arg(ap, int);
            field(o, fl, width, pre, 0, buf, 1);
            continue;
        case 's': {
            const char *s = va_arg(ap, const char *);
            int n = 0;
            if (!s)
                s = "(null)";
            while ((prec < 0 || n < prec) && s[n])
                n++;
            field(o, fl, width, pre, 0, s, n);
            continue;
        }
        case 'n':
            *va_arg(ap, int *) = o->count;
            continue;
        case 'e': case 'E': case 'f': case 'F': case 'g': case 'G': {
            double d = va_arg(ap, double);
            if (_c55_format_float)
                _c55_format_float(o, fl, width, prec, c, d);
            else
                field(o, fl, width, pre, 0, "?", 1);
            continue;
        }
        case 'd': case 'i': {
            long long s = size > 1 ? va_arg(ap, long long) : size ? va_arg(ap, long) : va_arg(ap, int);
            if (s < 0) {
                pre = "-";
                v = -(ull)s;
            } else {
                v = s;
                pre = fl & PLUS ? "+" : fl & SPACE ? " " : "";
            }
            break;
        }
        case 'p':
            size = 1;
            fl |= ALT;
            /* fall through */
        case 'x': case 'X':
            base = 16;
            goto uns;
        case 'o':
            base = 8;
            goto uns;
        case 'u':
        uns:
            v = size > 1 ? va_arg(ap, ull) : size ? va_arg(ap, unsigned long) : va_arg(ap, unsigned);
            if (base == 16 && (fl & ALT) && v)
                pre = c == 'X' ? "0X" : "0x";
            break;
        default:
            put(o, c);
            continue;
        }
        p = buf + sizeof buf;
        if (v >> 32) {
            /* two halves, because 40-bit division is slow */
            unsigned d;
            do {
                d = (unsigned)(v % base);
                *--p = d < 10 ? d + '0' : d - 10 + (c == 'X' ? 'A' : 'a');
                v /= base;
            } while (v >> 32);
        }
        {
            unsigned long w = (unsigned long)v;
            while (w) {
                unsigned d = (unsigned)(w % base);
                *--p = d < 10 ? d + '0' : d - 10 + (c == 'X' ? 'A' : 'a');
                w /= base;
            }
        }
        {
            int n = buf + sizeof buf - p;
            if (prec < 0) {
                prec = 1;
                if ((fl & ZERO) && !(fl & LEFT))
                    prec = width - (int)strlen(pre);
                if (prec < 1)
                    prec = 1;
            }
            if (n < prec)
                zeros = prec - n;
            if (base == 8 && (fl & ALT) && !zeros && (n == 0 || *p != '0'))
                zeros = 1;
            field(o, fl, width, pre, zeros, p, n);
        }
    }
    return o->count;
}
