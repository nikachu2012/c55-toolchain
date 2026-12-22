#include <stdio.h>
#include <stdlib.h>
#include <ctype.h>
#include <stdarg.h>

int vsscanf(const char *s, const char *f, va_list ap)
{
    const char *start = s;
    int n = 0;

    for (; *f; f++) {
        int skip = 0, width = 0, size = 0, c;
        if (isspace(*f)) {
            while (isspace(*s))
                s++;
            continue;
        }
        if (*f != '%') {
            if (*s != *f)
                return n;
            s++;
            continue;
        }
        c = *++f;
        if (c == '*') {
            skip = 1;
            c = *++f;
        }
        for (; isdigit(c); c = *++f)
            width = width * 10 + c - '0';
        for (; c == 'l' || c == 'h'; c = *++f)
            size += c == 'l';
        if (c != 'c' && c != 'n' && c != '[')
            while (isspace(*s))
                s++;
        if (c == 'n') {
            *va_arg(ap, int *) = (int)(s - start);
            continue;
        }
        if (c == '%') {
            if (*s++ != '%')
                return n;
            continue;
        }
        if (!*s)
            return n ? n : EOF;
        if (c == 'c' || c == 's') {
            char *d = skip ? 0 : va_arg(ap, char *);
            int k = width ? width : c == 'c' ? 1 : 0x7fff;
            while (k-- && *s && (c == 'c' || !isspace(*s))) {
                if (d)
                    *d++ = *s;
                s++;
            }
            if (d && c == 's')
                *d = 0;
        } else {
            char tmp[40];
            const char *from = s;
            char *end;
            int i;
            if (width) {
                for (i = 0; i < width && i < 39 && s[i]; i++)
                    tmp[i] = s[i];
                tmp[i] = 0;
                from = tmp;
            }
            if (c == 'f' || c == 'e' || c == 'g') {
                double v = strtod(from, &end);
                if (end != from && !skip)
                    *va_arg(ap, double *) = v;
            } else {
                int base = c == 'x' || c == 'X' || c == 'p' ? 16 : c == 'o' ? 8 : c == 'i' ? 0 : 10;
                unsigned long v = c == 'd' || c == 'i' ? (unsigned long)strtol(from, &end, base) : strtoul(from, &end, base);
                if (end != from && !skip) {
                    if (size)
                        *va_arg(ap, unsigned long *) = v;
                    else
                        *va_arg(ap, unsigned *) = (unsigned)v;
                }
            }
            if (end == from)
                return n;
            s += end - from;
        }
        n += !skip;
    }
    return n;
}

int sscanf(const char *s, const char *f, ...)
{
    va_list ap;
    int n;
    va_start(ap, f);
    n = vsscanf(s, f, ap);
    va_end(ap);
    return n;
}
