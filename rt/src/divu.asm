; 16-bit division by conditional subtraction: 16 steps give quotient (low) and remainder (high).
	.cpl_on
	.arms_on
	.global __divu, __remu, __divi, __remi
	.text
__divu:
	PSH T1
	AND #0xffff, T0, AC0
	BCLR SXMD
	RPT #15
	SUBC *SP(#0), AC0, AC0
	BSET SXMD
	AADD #1, SP
	MOV AC0, T0
	RET
__remu:
	PSH T1
	AND #0xffff, T0, AC0
	BCLR SXMD
	RPT #15
	SUBC *SP(#0), AC0, AC0
	BSET SXMD
	AADD #1, SP
	MOV HI(AC0), T0
	RET
; signed: divide the absolute values; the quotient is negative if the signs differ,
; the remainder has the sign of the dividend
__divi:
	MOV T0, AR0
	XOR T1, AR0
	ABS T0, T0
	ABS T1, T1
	CALL __divu
	XCCPART AR0 < #0 || NEG T0, T0
	RET
__remi:
	MOV T0, AR0
	ABS T0, T0
	ABS T1, T1
	CALL __remu
	XCCPART AR0 < #0 || NEG T0, T0
	RET
