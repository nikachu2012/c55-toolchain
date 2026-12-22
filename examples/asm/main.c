/* Calling an assembly function from C. */
#include <stdio.h>

long sum_squares(const int *p, int n);          /* in squares.asm */

int main(void)
{
    static const int v[] = { 1, -2, 3, 400 };
    printf("%ld\n", sum_squares(v, 4));
    return 0;
}
