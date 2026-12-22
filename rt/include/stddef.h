#ifndef _STDDEF_H
#define _STDDEF_H
typedef __SIZE_T_TYPE__ size_t;
typedef __PTRDIFF_T_TYPE__ ptrdiff_t;
typedef __WCHAR_T_TYPE__ wchar_t;
#ifndef NULL
#define NULL ((void *)0)
#endif
#define offsetof(type, member) __builtin_offsetof(type, member)
#endif
