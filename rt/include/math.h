#ifndef _MATH_H
#define _MATH_H
/* float, double and long double are the same 32-bit format */
#define HUGE_VAL (1.0 / 0.0)
#define INFINITY (1.0F / 0.0F)
#define NAN (0.0F / 0.0F)
#define M_PI 3.14159265358979323846
#define M_E 2.7182818284590452354
#define isnan(x) ((x) != (x))
double sin(double x);
double cos(double x);
double tan(double x);
double asin(double x);
double acos(double x);
double atan(double x);
double atan2(double y, double x);
double sinh(double x);
double cosh(double x);
double tanh(double x);
double exp(double x);
double log(double x);
double log10(double x);
double log2(double x);
double pow(double x, double y);
double sqrt(double x);
double fabs(double x);
double floor(double x);
double ceil(double x);
double trunc(double x);
double round(double x);
double fmod(double x, double y);
double modf(double x, double *ip);
double frexp(double x, int *e);
double ldexp(double x, int n);
#define sinf(x) sin(x)
#define cosf(x) cos(x)
#define tanf(x) tan(x)
#define asinf(x) asin(x)
#define acosf(x) acos(x)
#define atanf(x) atan(x)
#define atan2f(y, x) atan2(y, x)
#define expf(x) exp(x)
#define logf(x) log(x)
#define log10f(x) log10(x)
#define log2f(x) log2(x)
#define powf(x, y) pow(x, y)
#define sqrtf(x) sqrt(x)
#define fabsf(x) fabs(x)
#define floorf(x) floor(x)
#define ceilf(x) ceil(x)
#define fmodf(x, y) fmod(x, y)
#define roundf(x) round(x)
#define truncf(x) trunc(x)
#endif
