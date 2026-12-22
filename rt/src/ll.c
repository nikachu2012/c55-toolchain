/* 40-bit multiplication and division */
typedef unsigned long long ull;

long long _mpylli(long long a, long long b)
{
    unsigned long al = (unsigned long)a, bl = (unsigned long)b;
    unsigned a0 = (unsigned)al, a1 = (unsigned)(al >> 16), a2 = (unsigned)(a >> 32);
    unsigned b0 = (unsigned)bl, b1 = (unsigned)(bl >> 16), b2 = (unsigned)(b >> 32);
    ull r = (unsigned long)a0 * b0;
    r += (ull)((unsigned long)a0 * b1) << 16;
    r += (ull)((unsigned long)a1 * b0) << 16;
    r += (ull)(unsigned)(a1 * b1 + a0 * b2 + a2 * b0) << 32;
    return r;
}

static ull rem;

static ull divide(ull n, ull d)
{
    ull q = 0, r = 0;
    int i;
    for (i = 0; i < 40; i++) {
        /* the bit shifted out counts when the divisor is large */
        int top = r >> 39 & 1;
        r = r << 1 | (n >> 39 & 1);
        n <<= 1;
        q <<= 1;
        if (top || r >= d) {
            r -= d;
            q |= 1;
        }
    }
    rem = r;
    return q;
}

ull _divull(ull a, ull b) { return divide(a, b); }
ull _remull(ull a, ull b) { divide(a, b); return rem; }

long long _divlli(long long a, long long b)
{
    ull q = divide(a < 0 ? -(ull)a : a, b < 0 ? -(ull)b : b);
    return (a < 0) != (b < 0) ? -q : q;
}

long long _remlli(long long a, long long b)
{
    divide(a < 0 ? -(ull)a : a, b < 0 ? -(ull)b : b);
    return a < 0 ? -rem : rem;
}
