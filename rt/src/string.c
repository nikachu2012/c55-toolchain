#include <string.h>
#include <stdlib.h>

void *memcpy(void *d, const void *s, size_t n)
{
    char *p = d;
    const char *q = s;
    while (n--)
        *p++ = *q++;
    return d;
}

void *memmove(void *d, const void *s, size_t n)
{
    char *p = d;
    const char *q = s;
    if (p <= q)
        return memcpy(d, s, n);
    p += n;
    q += n;
    while (n--)
        *--p = *--q;
    return d;
}

void *memset(void *d, int c, size_t n)
{
    char *p = d;
    while (n--)
        *p++ = c;
    return d;
}

int memcmp(const void *a, const void *b, size_t n)
{
    const unsigned char *p = a, *q = b;
    for (; n; n--, p++, q++)
        if (*p != *q)
            return *p < *q ? -1 : 1;
    return 0;
}

void *memchr(const void *s, int c, size_t n)
{
    const char *p = s;
    for (; n; n--, p++)
        if (*p == (char)c)
            return (void *)p;
    return 0;
}

size_t strlen(const char *s)
{
    const char *p = s;
    while (*p)
        p++;
    return p - s;
}

char *strcpy(char *d, const char *s)
{
    char *p = d;
    while ((*p++ = *s++) != 0)
        ;
    return d;
}

char *strncpy(char *d, const char *s, size_t n)
{
    char *p = d;
    while (n && *s) {
        *p++ = *s++;
        n--;
    }
    while (n--)
        *p++ = 0;
    return d;
}

char *strcat(char *d, const char *s)
{
    strcpy(d + strlen(d), s);
    return d;
}

char *strncat(char *d, const char *s, size_t n)
{
    char *p = d + strlen(d);
    while (n-- && *s)
        *p++ = *s++;
    *p = 0;
    return d;
}

int strcmp(const char *a, const char *b)
{
    while (*a && *a == *b) {
        a++;
        b++;
    }
    return *a == *b ? 0 : (unsigned char)*a < (unsigned char)*b ? -1 : 1;
}

int strncmp(const char *a, const char *b, size_t n)
{
    for (; n; n--, a++, b++) {
        if (*a != *b)
            return (unsigned char)*a < (unsigned char)*b ? -1 : 1;
        if (!*a)
            break;
    }
    return 0;
}

int strcoll(const char *a, const char *b)
{
    return strcmp(a, b);
}

char *strchr(const char *s, int c)
{
    for (;; s++) {
        if (*s == (char)c)
            return (char *)s;
        if (!*s)
            return 0;
    }
}

char *strrchr(const char *s, int c)
{
    const char *r = 0;
    for (;; s++) {
        if (*s == (char)c)
            r = s;
        if (!*s)
            return (char *)r;
    }
}

size_t strspn(const char *s, const char *set)
{
    const char *p = s;
    while (*p && strchr(set, *p))
        p++;
    return p - s;
}

size_t strcspn(const char *s, const char *set)
{
    const char *p = s;
    while (*p && !strchr(set, *p))
        p++;
    return p - s;
}

char *strpbrk(const char *s, const char *set)
{
    s += strcspn(s, set);
    return *s ? (char *)s : 0;
}

char *strstr(const char *s, const char *t)
{
    size_t n = strlen(t);
    for (; *s || !n; s++) {
        if (!strncmp(s, t, n))
            return (char *)s;
        if (!*s)
            break;
    }
    return 0;
}

char *strtok(char *s, const char *set)
{
    static char *next;
    char *r;
    if (s)
        next = s;
    if (!next)
        return 0;
    next += strspn(next, set);
    if (!*next)
        return next = 0;
    r = next;
    next += strcspn(next, set);
    if (*next)
        *next++ = 0;
    else
        next = 0;
    return r;
}

char *strdup(const char *s)
{
    char *p = malloc(strlen(s) + 1);
    return p ? strcpy(p, s) : 0;
}

char *strerror(int e)
{
    (void)e;
    return "error";
}
