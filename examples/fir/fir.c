/* A 16-tap FIR filter in Q15. The inner loop becomes a single repeated MACM instruction. */
#include <stdio.h>
#include <time.h>

#define TAPS 16
#define N 64

static const int h[TAPS] = {
    -120, -310, -340, 170, 1480, 3480, 5480, 6700, 6700, 5480, 3480, 1480, 170, -340, -310, -120
};
static int x[N + TAPS - 1], y[N];

void fir(const int *restrict in, const int *restrict coef, int *restrict out, int n, int taps)
{
    int i, j;
    for (i = 0; i < n; i++) {
        long acc = 0;
        for (j = 0; j < taps; j++)
            acc = _smac(acc, in[i + j], coef[j]);
        out[i] = (int)(_sround(acc) >> 16);
    }
}

int main(void)
{
    unsigned long t;
    int i;

    for (i = 0; i < N + TAPS - 1; i++)
        x[i] = i % 16 < 8 ? 10000 : -10000;     /* square wave */
    t = clock();
    fir(x, h, y, N, TAPS);
    t = clock() - t;
    for (i = 0; i < 16; i++)
        printf("%d%c", y[i], i % 8 == 7 ? '\n' : ' ');
    printf("%lu instructions for %d samples\n", (unsigned long)t, N);
    return 0;
}
