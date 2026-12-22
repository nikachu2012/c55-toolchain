/* Intrinsics against plain C models. */
#include <stdio.h>
#include <gsm.h>
#undef round
typedef long long ll;

static unsigned long seed = 12345;
static unsigned rnd(void) { seed = seed * 1664525UL + 1013904223UL; return (unsigned)(seed >> 16); }
static int r16(void)
{
    unsigned r = rnd();
    switch (r & 7) {
    case 0: return -32767 - 1;
    case 1: return 32767;
    case 2: return (int)(rnd() & 15) - 8;
    default: return (int)rnd();
    }
}
static long r32(void)
{
    unsigned r = rnd();
    switch (r & 7) {
    case 0: return -2147483647L - 1;
    case 1: return 2147483647L;
    case 2: return (long)(rnd() & 15) - 8;
    default: return (long)((unsigned long)rnd() << 16 | rnd());
    }
}
static int s16(ll v) { return v > 32767 ? 32767 : v < -32768LL ? -32767 - 1 : (int)v; }
static long s32(ll v) { return v > 2147483647LL ? 2147483647L : v < -2147483648LL ? -2147483647L - 1 : (long)v; }
static ll mul2(int a, int b) { return s32((ll)((long)a * b) * 2); }
static ll shift(ll v, int n) { while (n > 0 && v < (1LL << 37) && v > -(1LL << 37)) { v *= 2; n--; } while (n < 0) { v >>= 1; n++; } return v; }
static int norm(long v) { int n = 0; if (v == 0 || v == -1) return v ? 31 : 0; if (v < 0) v = ~v; while (v < 0x40000000L) { v <<= 1; n++; } return n; }

static int bad;
#define T(e, m) do { long got = (e), want = (m); if (got != want && bad++ < 20) \
    printf("line %d: %s = %lx, expected %lx (a=%x b=%x c=%lx d=%lx n=%d)\n", __LINE__, #e, got, want, a, b, c, d, n); } while (0)

int main(void)
{
    int k;
    for (k = 0; k < 600; k++) {
        int a = r16(), b = r16(), n = (int)(rnd() % 31) - 15;
        long c = r32(), d = r32();
        T(_sadd(a, b), s16((ll)a + b));
        T(_ssub(a, b), s16((ll)a - b));
        T(_abss(a), s16(a < 0 ? -(ll)a : a));
        T(_sneg(a), s16(-(ll)a));
        T(_lsadd(c, d), s32((ll)c + d));
        T(_lssub(c, d), s32((ll)c - d));
        T(_lsneg(c), s32(-(ll)c));
        T(_labss(c), s32(c < 0 ? -(ll)c : c));
        T(_smpy(a, b), (int)(mul2(a, b) >> 16));
        T(_lsmpy(a, b), mul2(a, b));
        T(_lmpy(a, b), (long)a * b);
        T(_smac(c, a, b), s32(c + mul2(a, b)));
        T(_smas(c, a, b), s32(c - mul2(a, b)));
        T(_smaci(c, a, b), s32((ll)c + (long)a * b));
        /* ROUND gives 7fffffff on overflow; only the upper half is the Q15 result */
        T(_sround(c) >> 16, s32((ll)c + 0x8000) >> 16);
        if (c < 0x7fff8000L)
            T(_sround(c), (c + 0x8000) & ~0xffffL);
        T(_lnorm(c), norm(c));
        if (a)
            T(_norm(a), norm((long)a << 16));
        T(_sshl(a, n), s16(shift(a, n)));
        T(_lsshl(c, n), s32(shift(c, n)));
        T(_lshrs(c, n), s32(shift(c, -n)));
        T(_shrs(a, n), s16(shift(a, -n)));
        T(_max(a, b), a > b ? a : b);
        T(_min(a, b), a < b ? a : b);
        T(_lmax(c, d), c > d ? c : d);
        T(_lmin(c, d), c < d ? c : d);
        T(_lsat((ll)c * 3), s32((ll)c * 3));
        /* guard bits left by wrapping arithmetic must not leak into saturation */
        T(_lsadd((long)((unsigned long)c + (unsigned long)d), 1L), s32((ll)(long)((unsigned long)c + (unsigned long)d) + 1));
        T(L_mac(c, a, b), s32(c + mul2(a, b)));
        T(mult_r(a, b), (int)(s32(mul2(a, b) + 0x8000) >> 16));
    }
    printf("%d differences\n", bad);
    return bad != 0;
}
