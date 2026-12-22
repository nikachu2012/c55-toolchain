/* Single precision arithmetic (float and double are both 32 bits).
 *
 * The functions take and return the bit patterns: a double and an unsigned long are passed in the
 * same registers. Results are rounded to nearest, ties to even. Denormal numbers count as zero.
 * Infinities and NaNs are supported.
 */
typedef unsigned long u32;
typedef unsigned u16;

#define SIGN 0x80000000UL
#define INF 0x7f800000UL
#define NAN_ 0x7fc00000UL
#define FRAC 0x007fffffUL
#define HID 0x00800000UL
#define EXP(x) ((int)((x) >> 23 & 0xff))

/* m has its leading one at bit 30; bit 7 is the round bit, the bits below are sticky */
static u32 pack(u32 sign, int e, u32 m)
{
    unsigned low = (unsigned)m & 0x7f, half = (unsigned)m & 0x40;
    m >>= 7;
    if (half && ((low & 0x3f) || ((unsigned)m & 1))) {
        m++;
        if (m & (HID << 1)) {
            m >>= 1;
            e++;
        }
    }
    if (e <= 0)
        return sign;
    if (e >= 255)
        return sign | INF;
    return sign | (u32)e << 23 | (m & FRAC);
}

static u32 norm(u32 sign, int e, u32 m)
{
    int s;
    if (m == 0)
        return 0;
    s = _lnorm((long)m);
    return pack(sign, e - s, m << s);
}

u32 _addd(u32 a, u32 b)
{
    int ea = EXP(a), eb = EXP(b), d;
    u32 ma, mb, s;

    if ((a & ~SIGN) < (b & ~SIGN)) {
        u32 t = a;
        int x = ea;
        a = b;
        b = t;
        ea = eb;
        eb = x;
    }
    if (ea == 255) {
        if ((a & FRAC) || eb == 255 && (a ^ b))
            return NAN_;
        return a;
    }
    if (eb == 0)
        return ea == 0 ? (a & b & SIGN) : a;
    s = a & SIGN;
    ma = ((a & FRAC) | HID) << 6;
    mb = ((b & FRAC) | HID) << 6;
    d = ea - eb;
    if (d > 0) {
        if (d > 30)
            mb = 1;
        else {
            u32 lost = mb & ((1UL << d) - 1);
            mb >>= d;
            if (lost)
                mb |= 1;
        }
    }
    if ((long)(a ^ b) < 0)
        ma -= mb;
    else
        ma += mb;
    return norm(s, ea + 1, ma);
}

u32 _subd(u32 a, u32 b)
{
    return _addd(a, b ^ SIGN);
}

u32 _negd(u32 a)
{
    return a ^ SIGN;
}

u32 _absd(u32 a)
{
    return a & ~SIGN;
}

u32 _mpyd(u32 a, u32 b)
{
    int ea = EXP(a), eb = EXP(b);
    u32 s = (a ^ b) & SIGN, hi, mid, lo;
    u16 ah, al, bh, bl;

    if (ea == 255 || eb == 255) {
        if ((a & ~SIGN) > INF || (b & ~SIGN) > INF || ea == 0 || eb == 0)
            return NAN_;
        return s | INF;
    }
    if (ea == 0 || eb == 0)
        return s;
    /* 24 x 24 bits, both shifted to the top of 32 bits */
    a = ((a & FRAC) | HID) << 8;
    b = ((b & FRAC) | HID) << 8;
    ah = a >> 16;
    al = a;
    bh = b >> 16;
    bl = b;
    hi = (u32)ah * bh;
    mid = (u32)ah * bl;
    lo = (u32)al * bh;
    /* the lowest partial product and the carries only matter as sticky bits */
    a = (mid & 0xffff) + (lo & 0xffff) + ((u32)al * bl >> 16);
    hi += (mid >> 16) + (lo >> 16) + (a >> 16);
    b = (u16)al * (u16)bl | (u16)a;
    hi = hi >> 1 | (hi & 1) | (b != 0);
    return norm(s, ea + eb - 126, hi);
}

u32 _divd(u32 a, u32 b)
{
    int ea = EXP(a), eb = EXP(b), i;
    u32 s = (a ^ b) & SIGN, q;

    if ((a & ~SIGN) > INF || (b & ~SIGN) > INF)
        return NAN_;
    if (ea == 255)
        return eb == 255 ? NAN_ : s | INF;
    if (eb == 255)
        return s;
    if (eb == 0)
        return ea == 0 ? NAN_ : s | INF;
    if (ea == 0)
        return s;
    a = (a & FRAC) | HID;
    b = (b & FRAC) | HID;
    q = 0;
    for (i = 0; i < 27; i++) {
        q <<= 1;
        if (a >= b) {
            a -= b;
            q |= 1;
        }
        a <<= 1;
    }
    /* q has 26 or 27 significant bits */
    q = q << 3 | (a != 0);
    return norm(s, ea - eb + 128, q);
}

/* <0, 0, >0; 2 if unordered */
static int cmp(u32 a, u32 b)
{
    if ((a & ~SIGN) > INF || (b & ~SIGN) > INF)
        return 2;
    if (EXP(a) == 0)
        a = 0;
    if (EXP(b) == 0)
        b = 0;
    if (a == b)
        return 0;
    if ((long)(a & b) < 0)
        return a > b ? -1 : 1;
    return (long)a < (long)b ? -1 : 1;
}

int _eqld(u32 a, u32 b) { return cmp(a, b) == 0; }
int _neqd(u32 a, u32 b) { return cmp(a, b) != 0; }
int _lssd(u32 a, u32 b) { return cmp(a, b) == -1; }
int _leqd(u32 a, u32 b) { return cmp(a, b) <= 0; }
int _gtrd(u32 a, u32 b) { return cmp(a, b) == 1; }
int _geqd(u32 a, u32 b) { int c = cmp(a, b); return c == 0 || c == 1; }
