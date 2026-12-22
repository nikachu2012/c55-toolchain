#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <math.h>
#include <setjmp.h>
#include <ctype.h>
static jmp_buf jb;
static int cmp(const void *a, const void *b) { int x = *(const int *)a, y = *(const int *)b; return x < y ? -1 : x > y; }
static void jump(int n) { if (n) jump(n - 1); else longjmp(jb, 7); }
int main(void)
{
    static const double v[] = {0, 1, -1, 0.1, 123.456, 1e10, 1e-10, 3.4e38, 1.18e-38, 0.5, 1.5, 2.5, 99999.95, 1e6, 999999.5, 0.0001, 0.00001234};
    int i, a[12] = {5, 3, 9, -1, 0, 7, 7, 2, 100, -50, 4, 1};
    char s[80], *p, *e; long l; int n; double d; volatile int keep = 5;
    for (i = 0; i < 17; i++) printf("[%f][%.3e][%g][%10.2f][%-12.4g][%+.0f]\n", v[i], v[i], v[i], v[i], v[i], v[i]);
    printf("%5s|%-5s|%.2s|%c|%%|%x|%X|%o|%#x|%+d|% d|%05d|%-5d|%5.3d\n", "ab", "cd", "xyz", 'q', 255, 255, 8, 255, 5, 5, -42, 42, 7);
    printf("%ld %lu %lx\n", -2147483647L - 1, 4294967295UL, 0xdeadbeefUL);
    qsort(a, 12, sizeof *a, cmp); for (i = 0; i < 12; i++) printf("%d ", a[i]); printf("\n");
    i = 7; p = bsearch(&i, a, 12, sizeof *a, cmp); printf("%d\n", *(int *)p);
    strcpy(s, "one,two;;three"); for (p = strtok(s, ",;"); p; p = strtok(0, ",;")) printf("<%s>", p); printf("\n");
    l = strtol("-0x1fz", &e, 0); printf("%ld %s %ld %lu\n", l, e, strtol("99999999999", 0, 10), strtoul("777", 0, 8));
    printf("%g %g %g\n", strtod("3.25e2x", &e), atof("-.5"), atof("1e-3"));
    n = sscanf("12 abc 0x1f 3.5", "%d %s %lx %f", &i, s, &l, &d); printf("%d %d %s %ld %g\n", n, i, s, l, d);
    if ((n = setjmp(jb)) == 0) jump(5); printf("jmp %d %d\n", n, keep);
    p = malloc(100); e = malloc(50); free(p); p = realloc(e, 200); memset(p, 'x', 199); p[199] = 0; printf("%d\n", (int)strlen(p)); free(p);
    printf("%s %s %d %d\n", strstr("hello world", "o w"), strrchr("a/b/c", '/'), strcmp("a", "b") < 0, memcmp("abc", "abd", 3) < 0);
    for (d = -3; d <= 3; d += 0.75) printf("%.4f %.4f %.4f %.4f %.4f %.4f\n", sin(d), cos(d), tan(d), exp(d), atan(d), tanh(d));
    for (d = 0.1; d < 2000; d *= 3.7) printf("%.4f %.4f %.4f %.3f %.4f\n", log(d), sqrt(d), log10(d), pow(d, 1.3), fmod(d, 0.75));
    printf("%.4f %.4f %.4f %.1f %.1f %.1f\n", asin(0.7), acos(-0.3), atan2(-1, -2), floor(-2.5), ceil(-2.5), ldexp(3, 4));
    return 0;
}
