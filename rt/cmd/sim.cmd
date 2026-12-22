/* Memory map for the simulator: plenty of everything. Byte addresses. */
-c
MEMORY
{
    DATA:  origin = 0x0000C0, length = 0x01FF40   /* page 0; the first 0x60 words are registers */
    PROG:  origin = 0x020000, length = 0x7C0000
    VECT:  origin = 0x7F0000, length = 0x000100
}
SECTIONS
{
    vectors   > VECT, align = 256
    .text     > PROG
    .switch   > PROG
    .const    > DATA
    .cinit    > PROG
    .pinit    > PROG
    .args     > PROG
    .bss      > DATA, fill = 0
    .data     > DATA
    .stack    > DATA
    .sysstack > DATA
    .sysmem   > DATA
    .cio      > DATA
}
