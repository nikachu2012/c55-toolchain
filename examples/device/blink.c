/* A program for a real device: timer interrupt, I/O registers and the XF pin.
 * The timer 0 registers and the interrupt number are those of the TMS320VC5509A;
 * check the data sheet when you use another device. */
#define TIM0  (*(ioport volatile unsigned *)0x1000)
#define PRD0  (*(ioport volatile unsigned *)0x1001)
#define TCR0  (*(ioport volatile unsigned *)0x1002)
#define PRSC0 (*(ioport volatile unsigned *)0x1003)

#define IER0 (*(volatile unsigned *)0x0000)
#define TINT0 4

static volatile unsigned ticks;

interrupt void timer(void)
{
    ticks++;
}

int main(void)
{
    TCR0 = 0x04f0;                      /* stop, reload */
    PRD0 = 0xffff;
    PRSC0 = 0x000f;
    TCR0 = 0x00e0;                      /* run with automatic reload */
    IER0 |= 1u << TINT0;
    _enable_interrupts();
    for (;;) {
        if (ticks & 0x20)
            asm("\tBSET XF");
        else
            asm("\tBCLR XF");
    }
}
