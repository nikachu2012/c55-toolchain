/* inline expansion and the instruction forms that go with it */
#include <stdio.h>
typedef long long q;
#pragma FUNC_CANNOT_INLINE(hook)
static volatile int hooked;
static void hook(int n) { hooked = n; }
static int __attribute__((noinline)) kept(int a) { return a + 1; }

static inline q sx32(q v) { return ((v & 0xFFFFFFFFLL) ^ 0x80000000LL) - 0x80000000LL; }
static inline q sx17(q v) { v = (v >> 16) & 0x1FFFF; return (v ^ 0x10000) - 0x10000; }
static inline long sx16(long v) { return ((v & 0xFFFF) ^ 0x8000) - 0x8000; }
static inline int hi(q v) { return (int)(v >> 16); }
static inline q sfts(q v, int k)
{
    if (k > 31) k = 31;
    if (k < -32) k = -32;
    v = sx32(v);
    return k >= 0 ? (q)((unsigned long long)v << k) : v >> -k;
}
static inline unsigned long ld32(const unsigned *p) { return (unsigned long)p[0] << 16 | p[1]; }
static inline void st32(unsigned *p, unsigned long v) { p[0] = (unsigned)(v >> 16); p[1] = (unsigned)v; }

volatile q V[] = { 0, 1, -1, 0x7FFFFFFFLL, 0x80000000LL, -0x80000000LL, 0x7FFFFFFFFFLL, -0x8000000000LL, 0x1234567890LL,
                   -0x1234567890LL, 0xFFFFFFFFLL, 0x100000000LL };
int G[40], *P = G;
unsigned W[4];
static void put(q v) { printf("%lx:%08lx ", (long)(v >> 32) & 0xff, (unsigned long)v); }

/* a function with several ways out, tail calls and common endings */
static int pick(int a)
{
    switch (a & 7) {
    case 0: G[3] = 1; hook(a); return 7;
    case 1: G[3] = 2; hook(a); return 7;
    case 2: G[4] |= 0x100; G[4] &= ~0x10; hook(a); return 9;
    case 3: if (G[4] & 0x100) return kept(a); return 0;
    case 4: G[5] += 1000; G[5]--; return G[5];
    case 5: if (a == 100) return -5; if (a < -100) return -6; if (a > 1000) return -7; return 3;
    case 6: if ((unsigned)a > 100u) return 11; return 12;
    }
    return a <= 127 ? 1 : 2;
}
/* absolute addresses computed as numbers */
static long sum(unsigned long at, int n) { long s = 0; int i; for (i = 0; i < n; i++) s += *(int *)(at + i); return s; }

/* a conditional jump to another function */
void far_away(void) { puts("far"); }
void leave(int a) { if (a == 2) far_away(); }

int main(void)
{
    int i, k;
    for (i = 0; i < 12; i++) {
        q v = V[i], w = V[(i + 5) % 12];
        put(sx32(v)); put(sx17(v)); put(sx16((long)v)); printf("%d ", hi(v));
        put(sfts(v, 3)); put(sfts(v, 31)); put(sfts(v, 40)); put(sfts(v, -5)); put(sfts(v, -40)); put(sfts(v, 0));
        for (k = -33; k < 34; k += 11) put(sfts(v, k));
        put(v + w); put((v << 1) - w); put(v >> 35); put(sx32(v) << 8); put(sx32(v) << 32); put(sx32(v) << 39);
        printf("%d%d%d%d\n", v < w, sx32(v) < sx32(w), sx32(v) == 0, sx32(v) > 5);
    }
    for (i = -210; i < 1100; i += 13) printf("%d ", pick(i));
    printf("\n%d %d %d %d\n", G[3], G[4], G[5], hooked);
    st32(W, 0x89ABCDEFul); st32(W + 2, ld32(W) + 0x7FFF8001ul);
    printf("%x %x %x %x %lx\n", W[0], W[1], W[2], W[3], ld32(W + 2) - 0x7FFF8000ul);
    for (i = 0; i < 40; i++) P[i] = i * 100;
    {   /* negative constants and the bits above 31 */
        volatile unsigned u = 13228;
        volatile long l = 0x12345678;
        put(u | -7L); put(l & -256L); put((l << 3) & -256L); put(l ^ -1000L); put((u | -7L) >> 3);
        put((q)(l | 0x80000000L) * 3); put((unsigned long)(u | -7L));
        puts("");
    }
    {   /* one bit cleared, then set: bit-fields */
        struct { unsigned a:1, b:1, c:14; } s = { 1, 0, 5 };
        volatile int x = 0x1234;
        s.b--; s.a = 1; s.a++;
        printf("%u %u %u %x\n", s.a, s.b, s.c, (x & 0x7fff) | 0x8000);
    }
    if (W[0] != 0x89AB) far_away();
    printf("%ld %ld\n", sum((unsigned long)G, 40), sum((unsigned long)(G + 7), 3));
    return 0;
}
