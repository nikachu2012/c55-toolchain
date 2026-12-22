#ifndef _STDINT_H
#define _STDINT_H
/* There are no 8-bit and no 64-bit types; the widest type has 40 bits. */
typedef int int16_t;
typedef unsigned uint16_t;
typedef long int32_t;
typedef unsigned long uint32_t;
typedef long long int40_t;
typedef unsigned long long uint40_t;
typedef int int_least8_t;
typedef unsigned uint_least8_t;
typedef int int_least16_t;
typedef unsigned uint_least16_t;
typedef long int_least32_t;
typedef unsigned long uint_least32_t;
typedef int int_fast8_t;
typedef unsigned uint_fast8_t;
typedef int int_fast16_t;
typedef unsigned uint_fast16_t;
typedef long int_fast32_t;
typedef unsigned long uint_fast32_t;
typedef long intptr_t;
typedef unsigned long uintptr_t;
typedef long long intmax_t;
typedef unsigned long long uintmax_t;
#define INT16_MIN (-32767 - 1)
#define INT16_MAX 32767
#define UINT16_MAX 65535U
#define INT32_MIN (-2147483647L - 1)
#define INT32_MAX 2147483647L
#define UINT32_MAX 4294967295UL
#define INT40_MIN (-549755813887LL - 1)
#define INT40_MAX 549755813887LL
#define UINT40_MAX 1099511627775ULL
#define INTMAX_MIN INT40_MIN
#define INTMAX_MAX INT40_MAX
#define UINTMAX_MAX UINT40_MAX
#define INTPTR_MIN INT32_MIN
#define INTPTR_MAX INT32_MAX
#define UINTPTR_MAX UINT32_MAX
#define SIZE_MAX 65535U
#define PTRDIFF_MIN INT16_MIN
#define PTRDIFF_MAX INT16_MAX
#define INT16_C(c) c
#define UINT16_C(c) c##U
#define INT32_C(c) c##L
#define UINT32_C(c) c##UL
#define INTMAX_C(c) c##LL
#define UINTMAX_C(c) c##ULL
#endif
