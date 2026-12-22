#ifndef _C55SIM_H
#define _C55SIM_H
/* Services of the simulator; on real hardware the calls return without doing anything.
 * function 0: exit(arg), 1: character to standard output, 2: to standard error, 4: read a character */
int _c55_semihost(int function, int arg);
int _c55_cycles(int three, int zero);
#endif
