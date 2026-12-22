#ifndef _TIME_H
#define _TIME_H
#include <stddef.h>
typedef unsigned long clock_t;
typedef unsigned long time_t;
#define CLOCKS_PER_SEC 1000000UL
clock_t clock(void);
time_t time(time_t *t);
#endif
