; int setjmp(jmp_buf), void longjmp(jmp_buf, int)
; buffer: XAR5, XAR6, XAR7, T2, T3, SP, SSP, RETA and return address words
	.cpl_on
	.arms_on
	.global _setjmp, _longjmp
	.text
_setjmp:
	MOV XAR5, dbl(*AR0+)
	MOV XAR6, dbl(*AR0+)
	MOV XAR7, dbl(*AR0+)
	MOV T2, *AR0+
	MOV T3, *AR0+
	; the return address: low half on the data stack, high byte and loop flags on the system stack
	MOV *SP(#0), AR1
	MOV AR1, *AR0+
	MOV XSSP, XAR2
	MOV *AR2, AR1
	MOV AR1, *AR0+
	MOV XSP, dbl(*AR0+)
	MOV XSSP, dbl(*AR0+)
	MOV RETA, dbl(*AR0+)
	MOV #0, T0
	RET
_longjmp:
	MOV dbl(*AR0+), XAR5
	MOV dbl(*AR0+), XAR6
	MOV dbl(*AR0+), XAR7
	MOV *AR0+, T2
	MOV *AR0+, T3
	MOV *AR0+, AR3
	MOV *AR0+, AR4
	MOV dbl(*AR0+), XSP
	MOV dbl(*AR0+), XSSP
	MOV dbl(*AR0+), RETA
	MOV AR3, *SP(#0)
	MOV XSSP, XAR2
	MOV AR4, *AR2
	XCCPART T0 == #0 || MOV #1, T0
	RET
