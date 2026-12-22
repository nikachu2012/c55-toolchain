/* Elementary functions in single precision: argument reduction and minimax or Taylor polynomials. */
#include <math.h>
#include <errno.h>

typedef union { double d; unsigned long u; } Bits;

double fabs(double x)
{
    Bits b;
    b.d = x;
    b.u &= 0x7fffffffUL;
    return b.d;
}

double floor(double x)
{
    long n;
    double t;
    if (fabs(x) >= 8388608.0)
        return x;
    n = (long)x;
    t = n;
    return t > x ? t - 1 : t;
}

double ceil(double x) { return -floor(-x); }
double trunc(double x) { return x < 0 ? -floor(-x) : floor(x); }
double round(double x) { return x < 0 ? -floor(0.5 - x) : floor(x + 0.5); }

double modf(double x, double *ip)
{
    *ip = trunc(x);
    return x - *ip;
}

double frexp(double x, int *e)
{
    Bits b;
    b.d = x;
    *e = 0;
    if (!(b.u & 0x7f800000UL))
        return 0;
    *e = (int)(b.u >> 23 & 0xff) - 126;
    b.u = (b.u & 0x807fffffUL) | 0x3f000000UL;
    return b.d;
}

double ldexp(double x, int n)
{
    Bits b;
    int e;
    b.d = x;
    e = (int)(b.u >> 23 & 0xff);
    if (e == 0 || e == 255)
        return x;
    if (n > 300)
        n = 300;
    if (n < -300)
        n = -300;
    e += n;
    if (e <= 0)
        return 0;
    if (e >= 255) {
        errno = ERANGE;
        return x < 0 ? -HUGE_VAL : HUGE_VAL;
    }
    b.u = (b.u & 0x807fffffUL) | (unsigned long)e << 23;
    return b.d;
}

double fmod(double x, double y)
{
    double a = fabs(x), b = fabs(y);
    int ea, eb;
    if (b == 0)
        return NAN;
    frexp(b, &eb);
    while (a >= b) {
        /* exact subtraction of the largest b * 2^n */
        double t;
        frexp(a, &ea);
        t = ldexp(b, ea - eb);
        if (t > a)
            t = ldexp(b, ea - eb - 1);
        a -= t;
    }
    return x < 0 ? -a : a;
}

/* reduce to [-pi/4, pi/4]; pi/2 in three parts */
static double reduce(double x, int *q)
{
    double n = floor(x * 0.63661977236758134308 + 0.5);
    *q = (int)((long)n & 3);
    return ((x - n * 1.5703125) - n * 4.837512969970703125e-4) - n * 7.54978995489188216e-8;
}

static double ksin(double x)
{
    double z = x * x;
    return x + x * z * (-1.6666654611e-1 + z * (8.3321608736e-3 - z * 1.9515295891e-4));
}

static double kcos(double x)
{
    double z = x * x;
    return 1.0 - 0.5 * z + z * z * (4.166664568298827e-2 + z * (-1.388731625493765e-3 + z * 2.443315711809948e-5));
}

double sin(double x)
{
    int q;
    double r = reduce(x, &q);
    double v = q & 1 ? kcos(r) : ksin(r);
    return q & 2 ? -v : v;
}

double cos(double x)
{
    int q;
    double r = reduce(x, &q);
    double v = q & 1 ? ksin(r) : kcos(r);
    return (q + 1) & 2 ? -v : v;
}

double tan(double x)
{
    int q;
    double r = reduce(x, &q);
    double s = ksin(r), c = kcos(r);
    return q & 1 ? -c / s : s / c;
}

double atan(double x)
{
    double a = fabs(x), y = 0, z;
    if (a > 2.414213562373095) {
        y = 1.5707963267948966;
        a = -1.0 / a;
    } else if (a > 0.4142135623730950) {
        y = 0.7853981633974483;
        a = (a - 1.0) / (a + 1.0);
    }
    z = a * a;
    y += (((8.05374449538e-2 * z - 1.38776856032e-1) * z + 1.99777106478e-1) * z - 3.33329491539e-1) * z * a + a;
    return x < 0 ? -y : y;
}

double atan2(double y, double x)
{
    double r;
    if (x == 0)
        return y > 0 ? 1.5707963267948966 : y < 0 ? -1.5707963267948966 : 0;
    r = atan(y / x);
    if (x < 0)
        r += y < 0 ? -3.14159265358979324 : 3.14159265358979324;
    return r;
}

double asin(double x)
{
    double a = fabs(x), r;
    if (a > 1) {
        errno = EDOM;
        return NAN;
    }
    /* near 1 use the half angle */
    if (a > 0.5)
        r = 1.5707963267948966 - 2 * asin(sqrt(0.5 * (1 - a)));
    else {
        double z = a * a;
        r = ((((4.2163199048e-2 * z + 2.4181311049e-2) * z + 4.5470025998e-2) * z + 7.4953002686e-2) * z
             + 1.6666752422e-1) * z * a + a;
    }
    return x < 0 ? -r : r;
}

double acos(double x)
{
    if (x > 0.5)
        return 2 * asin(sqrt(0.5 * (1 - x)));
    return 1.5707963267948966 - asin(x);
}

double exp(double x)
{
    double n, r;
    if (x > 88.72283) {
        errno = ERANGE;
        return HUGE_VAL;
    }
    if (x < -87.33655)
        return 0;
    n = floor(x * 1.44269504088896341 + 0.5);
    r = (x - n * 0.693359375) + n * 2.12194440e-4;
    r = ((((1.9875691500e-4 * r + 1.3981999507e-3) * r + 8.3334519073e-3) * r + 4.1665795894e-2) * r
         + 1.6666665459e-1) * r * r * r + 0.5 * r * r + r + 1.0;
    return ldexp(r, (int)n);
}

double log(double x)
{
    int e;
    double z, y;
    if (x <= 0) {
        errno = x < 0 ? EDOM : ERANGE;
        return x < 0 ? NAN : -HUGE_VAL;
    }
    x = frexp(x, &e);
    if (x < 0.707106781186547524) {
        e--;
        x = x + x - 1.0;
    } else {
        x = x - 1.0;
    }
    z = x * x;
    y = ((((((((7.0376836292e-2 * x - 1.1514610310e-1) * x + 1.1676998740e-1) * x - 1.2420140846e-1) * x
              + 1.4249322787e-1) * x - 1.6668057665e-1) * x + 2.0000714765e-1) * x - 2.4999993993e-1) * x
         + 3.3333331174e-1) * x * z;
    if (e) {
        y += e * -2.12194440e-4;
        y -= 0.5 * z;
        return x + y + e * 0.693359375;
    }
    return x + (y - 0.5 * z);
}

double log10(double x) { return log(x) * 0.43429448190325183; }
double log2(double x) { return log(x) * 1.44269504088896341; }

double pow(double x, double y)
{
    long n = (long)y;
    int neg = 0;
    if (y == 0 || x == 1)
        return 1;
    if (x == 0)
        return y > 0 ? 0 : HUGE_VAL;
    if ((double)n == y && n >= -64 && n <= 64) {
        /* small integer exponents by multiplication */
        unsigned k = n < 0 ? (unsigned)-n : (unsigned)n;
        double r = 1, b = x;
        for (; k; k >>= 1) {
            if (k & 1)
                r *= b;
            if (k > 1)
                b *= b;
        }
        return n < 0 ? 1 / r : r;
    }
    if (x < 0) {
        if ((double)n != y) {
            errno = EDOM;
            return NAN;
        }
        neg = (int)n & 1;
        x = -x;
    }
    x = exp(y * log(x));
    return neg ? -x : x;
}

double sinh(double x) { double e = exp(x); return fabs(x) < 0.3 ? x + x * x * x * (1.6666667e-1 + x * x * 8.333333e-3) : 0.5 * (e - 1 / e); }
double cosh(double x) { double e = exp(x); return 0.5 * (e + 1 / e); }
double tanh(double x)
{
    double e;
    if (fabs(x) > 9)
        return x < 0 ? -1 : 1;
    if (fabs(x) < 0.3)
        return sinh(x) / cosh(x);
    e = exp(2 * x);
    return (e - 1) / (e + 1);
}
