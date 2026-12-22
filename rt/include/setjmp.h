#ifndef _SETJMP_H
#define _SETJMP_H
typedef struct { long data[8]; } jmp_buf[1];
int setjmp(jmp_buf b);
void longjmp(jmp_buf b, int v);
#endif
