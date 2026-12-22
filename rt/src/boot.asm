; Start-up code: stacks, CPU modes, variables, main, exit.
	.cpl_on
	.arms_on
	.global _c_int00, _main, _exit, __c_start
	.global __STACK_SIZE, __SYSSTACK_SIZE, __stack, __sysstack
__stack:	.usect ".stack", 0, 0, 2
__sysstack:	.usect ".sysstack", 0, 0, 2

	.text
_c_int00:
	; the sizes are in bytes, stack pointers in words; both stacks grow down
	AMOV #(__stack + __STACK_SIZE / 2), XSP
	AMOV #(__sysstack + __SYSSTACK_SIZE / 2), XSSP
	BSET CPL
	BSET ARMS
	BSET SXMD
	BSET SMUL
	BCLR M40
	BCLR SATD
	BCLR SATA
	BCLR FRCT
	BCLR C16
	BCLR C54CM
	BCLR RDM
	BCLR CDPLC
	BCLR AR0LC
	BCLR AR1LC
	BCLR AR2LC
	BCLR AR3LC
	BCLR AR4LC
	BCLR AR5LC
	BCLR AR6LC
	BCLR AR7LC
	CALL __c_start
	; no command line: argc = 0, argv = 0
	MOV #0, T0
	AMOV #0, XAR0
	CALL _main
	CALL _exit
hang:	B hang
