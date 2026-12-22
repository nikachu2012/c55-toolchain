#ifndef FORMAT_H
#define FORMAT_H
#include <stdarg.h>
int _c55_format(void (*fn)(int, void *), void *arg, const char *f, va_list ap);
void _c55_format_field(void *o, int fl, int width, const char *pre, int zeros, const char *s, int n);
void _c55_float(void *o, int fl, int width, int prec, int conv, double v);
extern void (*_c55_format_float)(void *out, int flags, int width, int prec, int conv, double v);
#endif
