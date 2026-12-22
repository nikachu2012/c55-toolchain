unsigned long _divul(unsigned long a, unsigned long b);
unsigned long _remul(unsigned long a, unsigned long b);

long _divli(long a, long b)
{
    unsigned long q = _divul(a < 0 ? -(unsigned long)a : a, b < 0 ? -(unsigned long)b : b);
    return (a ^ b) < 0 ? -q : q;
}

long _remli(long a, long b)
{
    unsigned long r = _remul(a < 0 ? -(unsigned long)a : a, b < 0 ? -(unsigned long)b : b);
    return a < 0 ? -r : r;
}
