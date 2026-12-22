#ifndef _GSM_H
#define _GSM_H
/* ETSI basic operators by means of intrinsics */
#include <c55x.h>
typedef int Word16;
typedef long Word32;
typedef int Flag;
#define MAX_16 ((Word16)0x7fff)
#define MIN_16 ((Word16)0x8000)
#define MAX_32 ((Word32)0x7fffffffL)
#define MIN_32 ((Word32)0x80000000L)
#define add(a, b) _sadd(a, b)
#define sub(a, b) _ssub(a, b)
#define abs_s(a) _abss(a)
#define negate(a) _sneg(a)
#define shl(a, b) _sshl(a, b)
#define shr(a, b) _shrs(a, b)
#define mult(a, b) _smpy(a, b)
#define mult_r(a, b) extract_h(_lsmpyr(a, b))
#define L_mult(a, b) _lsmpy(a, b)
#define L_mac(a, b, c) _smac(a, b, c)
#define L_msu(a, b, c) _smas(a, b, c)
#define mac_r(a, b, c) extract_h(_smacr(a, b, c))
#define msu_r(a, b, c) extract_h(_smasr(a, b, c))
#define L_add(a, b) _lsadd(a, b)
#define L_sub(a, b) _lssub(a, b)
#define L_negate(a) _lsneg(a)
#define L_abs(a) _labss(a)
#define L_shl(a, b) _lsshl(a, b)
#define L_shr(a, b) _lshrs(a, b)
#define extract_h(a) ((Word16)((a) >> 16))
#define extract_l(a) ((Word16)(a))
#define round(a) extract_h(_sround(a))
#define L_deposit_h(a) ((Word32)(a) << 16)
#define L_deposit_l(a) ((Word32)(a))
#define norm_s(a) _norm(a)
#define norm_l(a) _lnorm(a)
#endif
