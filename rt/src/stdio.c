#include <stdio.h>
#include <string.h>
#include "format.h"

/* Three streams connected to the console functions; there is no file system. */
FILE _c55_files[3] = { { 0, -2 }, { 1, -2 }, { 2, -2 } };

int fputc(int c, FILE *f)
{
    return _c55_putchar(f->fd, c);
}

int putchar(int c)
{
    return _c55_putchar(1, c);
}

int fputs(const char *s, FILE *f)
{
    while (*s)
        _c55_putchar(f->fd, *s++);
    return 0;
}

int puts(const char *s)
{
    fputs(s, stdout);
    putchar('\n');
    return 0;
}

size_t fwrite(const void *p, size_t size, size_t n, FILE *f)
{
    const char *s = p;
    unsigned k = size * n;
    while (k--)
        fputc(*s++, f);
    return n;
}

int fgetc(FILE *f)
{
    int c = f->back;
    if (c != -2) {
        f->back = -2;
        return c;
    }
    return _c55_getchar();
}

int getchar(void)
{
    return fgetc(stdin);
}

int ungetc(int c, FILE *f)
{
    f->back = c;
    return c;
}

char *fgets(char *s, int n, FILE *f)
{
    char *p = s;
    while (--n > 0) {
        int c = fgetc(f);
        if (c == EOF)
            break;
        *p++ = c;
        if (c == '\n')
            break;
    }
    if (p == s)
        return 0;
    *p = 0;
    return s;
}

int fflush(FILE *f)
{
    (void)f;
    return 0;
}

int ferror(FILE *f) { (void)f; return 0; }
int feof(FILE *f) { int c = fgetc(f); if (c == EOF) return 1; ungetc(c, f); return 0; }

void perror(const char *s)
{
    fputs(s, stderr);
    fputs(": error\n", stderr);
}
