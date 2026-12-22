/* Clears .bss and copies initial values out of .cinit. */
extern unsigned __bss__[], __end__[];      /* set by the linker, word addresses */
extern const unsigned __cinit__[];

void _c_start(void)
{
    unsigned long a = (unsigned long)__bss__, e = (unsigned long)__end__;
    const unsigned *p = __cinit__;
    unsigned n;

    for (; a < e; a++)
        *(unsigned *)a = 0;
    if ((unsigned long)p == 0x7fffff)    /* no table */
        return;
    while ((n = *p++) != 0) {
        /* 24-bit address, 8 flag bits */
        unsigned long d = (unsigned long)*p++ << 8;
        unsigned *q;
        d |= *p++ >> 8;
        q = (unsigned *)d;
        do
            *q++ = *p++;
        while (--n);
    }
}
