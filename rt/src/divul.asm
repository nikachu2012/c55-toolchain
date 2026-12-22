; 32-bit unsigned division: AC0 / AC1.
	.cpl_on
	.arms_on
	.global __divul, __remul
	.text
__divul:
	CALL divide
	MOV AC2, AC0
	RET
__remul:
	CALL divide
	MOV AC3, AC0
	RET

; quotient in AC2, remainder in AC3
divide:
	SFTL AC0, #0, AC0
	SFTL AC1, #0, AC1
	SFTL AC1, #-16, AC2
	BCC large, AC2 != #0
	; divisor of 16 bits: two 16-bit steps
	MOV AC1, T1
	PSH T1
	SFTL AC0, #-16, AC2
	AND #0xffff, AC0, AC0
	BCLR SXMD
	RPT #15
	SUBC *SP(#0), AC2, AC2
	; remainder of the first step becomes the high half of the second dividend
	AND #0xffff, AC2, AC3
	MOV AC3, T0
	AND #0xffff << #16, AC2, AC2
	OR AC0, AC2
	RPT #15
	SUBC *SP(#0), AC2, AC2
	BSET SXMD
	AADD #1, SP
	SFTL AC2, #-16, AC3
	AND #0xffff, AC2, AC2
	AND #0xffff, T0, AC0
	OR AC0 << #16, AC2
	RET
large:
	; the quotient fits in 16 bits: shift in the low half bit by bit
	SFTL AC0, #-16, AC3
	SFTL AC0, #16, AC2
	SFTL AC2, #0, AC2
	MOV #0, T0
	BSET M40
	MOV #15, BRC0
	RPTB last
	SFTL AC3, #1
	SFTL AC2, #1
	SFTL AC2, #-32, AC0
	OR AC0, AC3
	AND #0xffff << #16, AC2, AC2
	SFTL T0, #1
	CMPU AC3 >= AC1, TC1
	XCCPART TC1 || SUB AC1, AC3
last:	XCCPART TC1 || ADD #1, T0
	BCLR M40
	AND #0xffff, T0, AC2
	RET
