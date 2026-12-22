/* TMS320VC5509A: 64 KB DARAM, 192 KB SARAM
 * On-chip memory only, byte addresses. Check the numbers against the data sheet of your device. */
-c
MEMORY
{
    DARAM: origin = 0x000200, length = 0x00FE00   /* registers, and the ROM bootloader's own data, are below */
    SARAM: origin = 0x010000, length = 0x030000
}
SECTIONS
{
    vectors   > SARAM, align = 256
    .text     > SARAM
    .switch   > SARAM
    .cinit    > SARAM
    .pinit    > SARAM
    .args     > SARAM
    .const    > DARAM | SARAM
    .data     > DARAM | SARAM
    .bss      > DARAM | SARAM
    .sysmem   > DARAM | SARAM
    .cio      > DARAM | SARAM
    .stack    > DARAM                            /* both stacks must be in the same 64K-word page */
    .sysstack > DARAM
}
