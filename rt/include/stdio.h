#ifndef _STDIO_H
#define _STDIO_H
#include <stddef.h>
#include <stdarg.h>
#define EOF (-1)
#define BUFSIZ 256
typedef struct { int fd, back; } FILE;
extern FILE _c55_files[3];
#define stdin (&_c55_files[0])
#define stdout (&_c55_files[1])
#define stderr (&_c55_files[2])
/* the console: replace these to talk to a real device */
int _c55_putchar(int fd, int c);
int _c55_getchar(void);
int printf(const char *fmt, ...);
int iprintf(const char *fmt, ...);
int fprintf(FILE *f, const char *fmt, ...);
int sprintf(char *s, const char *fmt, ...);
int snprintf(char *s, size_t size, const char *fmt, ...);
int vprintf(const char *fmt, va_list ap);
int vfprintf(FILE *f, const char *fmt, va_list ap);
int vsprintf(char *s, const char *fmt, va_list ap);
int vsnprintf(char *s, size_t size, const char *fmt, va_list ap);
int sscanf(const char *s, const char *f, ...);
int vsscanf(const char *s, const char *f, va_list ap);
int fputc(int c, FILE *f);
int putchar(int c);
int fputs(const char *s, FILE *f);
int puts(const char *s);
int fgetc(FILE *f);
int getchar(void);
int ungetc(int c, FILE *f);
char *fgets(char *s, int n, FILE *f);
size_t fwrite(const void *p, size_t size, size_t n, FILE *f);
int fflush(FILE *f);
int ferror(FILE *f);
int feof(FILE *f);
void perror(const char *s);
#define putc(c, f) fputc(c, f)
#define getc(f) fgetc(f)
#endif
