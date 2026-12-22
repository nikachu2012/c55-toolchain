#ifndef _C55X_H
#define _C55X_H
/* The intrinsics are built into the compiler and need no declaration. */
static inline int _circ_incr(int index, int incr, unsigned size)
{
    index += incr;
    if (index >= (int)size)
        index -= size;
    if (index < 0)
        index += size;
    return index;
}
#endif
