/* Conversions between floating point and integers. Values out of range give the nearest limit. */
typedef unsigned long u32;
typedef unsigned long long u40;

#define SIGN 0x80000000UL

static u32 from(u32 sign, u32 m)
{
    int s, e;
    unsigned low;
    if (m == 0)
        return 0;
    /* leading one to bit 31 */
    for (s = 0; (long)m >= 0; s++)
        m <<= 1;
    e = 158 - s;
    low = (unsigned)m & 0xff;
    m >>= 8;
    if (low > 0x80 || low == 0x80 && ((unsigned)m & 1))
        m++;                            /* may carry into the exponent, which is right */
    return sign | (((u32)e << 23) + (m & 0xffffffUL) - 0x800000UL);
}

u32 _fltuld(u32 v) { return from(0, v); }
u32 _fltlid(long v) { return v < 0 ? from(SIGN, -(u32)v) : from(0, v); }
u32 _fltud(unsigned v) { return from(0, v); }
u32 _fltid(int v) { return _fltlid(v); }

static u32 from40(u32 sign, u40 v)
{
    unsigned lost = 0;
    int k = 0;
    u32 r;
    while (v >> 32) {
        lost |= (unsigned)v & 1;
        v >>= 1;
        k++;
    }
    r = from(sign, (u32)v | lost);
    return r ? r + ((u32)k << 23) : 0;
}

u32 _fltulld(u40 v) { return from40(0, v); }
u32 _fltllid(long long v) { return v < 0 ? from40(SIGN, -(u40)v) : from40(0, v); }

/* magnitude, at most `bits` bits */
static u40 mag(u32 a, int bits)
{
    int e = (int)(a >> 23 & 0xff) - 127;
    u40 m = (a & 0x7fffffUL) | 0x800000UL;
    if (e < 0)
        return 0;
    if (e >= bits)
        return ~(u40)0 >> (40 - bits);
    return e >= 23 ? m << (e - 23) : m >> (23 - e);
}

long _fixdli(u32 a)
{
    if (a & SIGN)
        return a >= 0xcf000000UL ? (long)SIGN : -(long)(u32)mag(a, 31);
    return (long)(u32)mag(a, 31);
}

int _fixdi(u32 a)
{
    long v = _fixdli(a);
    return v > 32767 ? 32767 : v < -32768 ? -32768 : (int)v;
}

u32 _fixdul(u32 a) { return a & SIGN ? 0 : (u32)mag(a, 32); }
unsigned _fixdu(u32 a) { return a & SIGN ? 0 : (unsigned)mag(a, 16); }
u40 _fixdull(u32 a) { return a & SIGN ? 0 : mag(a, 40); }

long long _fixdlli(u32 a)
{
    if (a & SIGN)
        return a >= 0xd3000000UL ? (long long)1 << 39 : -(long long)mag(a, 39);
    return mag(a, 39);
}
