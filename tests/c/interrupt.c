/* Interrupts between any two instructions of a loop must not disturb it. */
#include <stdio.h>
#include <string.h>

extern far void vectors(void);
extern int nested(void);
static volatile unsigned count;
static volatile long acc;
static volatile long long wide;

static long work(long a, int b) { return a % 1000 * b + (long)((float)a * 0.5f); }

interrupt void isr(void)
{
    int i;
    static int a[8], b[8];
    long s = 0;
    count++;
    for (i = 0; i < 8; i++) {
        a[i] = i + count;
        b[i] = -i;
    }
    for (i = 0; i < 8; i++)
        s = _smac(s, a[i], b[i]);
    acc = work(s + 100000, 3);
    wide = wide * 3 + s;
}

interrupt void tiny(void) { count += 100; }

#define HIT asm("\tINTR #4");
#define HIT2 asm("\tINTR #5");

static long busy(int n, long a, int *p)
{
    long s = a;
    long long q = 123456789012LL;
    int i;
    for (i = 0; i < n; i++) {
        s += (long)p[i] * i;
        HIT
        q = q * 5 + s;
        HIT2
        p[i] ^= (int)(q >> 32) + (int)s;
        s = _smac(s, p[i], 3);
        HIT
    }
    return s ^ (long)q;
}

static long quiet(int n, long a, int *p)
{
    long s = a;
    long long q = 123456789012LL;
    int i;
    for (i = 0; i < n; i++) {
        s += (long)p[i] * i;
        q = q * 5 + s;
        p[i] ^= (int)(q >> 32) + (int)s;
        s = _smac(s, p[i], 3);
    }
    return s ^ (long)q;
}

int main(void)
{
    int a[20], b[20], i;
    long x, y;
    unsigned page = (unsigned)((unsigned long)vectors >> 8);

    *(volatile unsigned *)0x49 = page;      /* IVPD */
    *(volatile unsigned *)0x4a = page;      /* IVPH */
    for (i = 0; i < 20; i++)
        a[i] = b[i] = i * 977;
    x = busy(20, 5, a);
    y = quiet(20, 5, b);
    if (nested() != 7 * 5)
        puts("block repeat disturbed");
    printf("%s %s %u\n", x == y ? "same" : "different", memcmp(a, b, 20) ? "different" : "same", count);
    return 0;
}
