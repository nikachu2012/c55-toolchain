	.global _c_int00, _isr, _tiny, _vectors
	.sect "vectors"
	.align 256
_vectors:
	.ivec _c_int00, USE_RETA
	.loop 3
	.ivec other
	.endloop
	.ivec _isr
	.ivec _tiny
	.loop 26
	.ivec other
	.endloop
	.text
other:	B other

; 7 rounds of 5: an interrupt inside the inner block must leave BRC1 and BRS1 alone
	.global _nested
_nested:
	MOV #0, T0
	MOV #6, BRC0
	MOV #4, BRC1
	RPTB outer
	RPTB inner
	ADD #1, T0
	INTR #4
	NOP
inner:	NOP
outer:	NOP
	RET
