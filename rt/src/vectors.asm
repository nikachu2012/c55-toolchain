; Default interrupt vectors: reset starts the program, everything else stops in a loop.
; Linked by c55-cc for real devices when the program has no "vectors" section of its own.
	.global __vectors, _c_int00
	.sect "vectors"
	.align 256
__vectors:
	.ivec _c_int00, USE_RETA
	.loop 31
	.ivec stop
	.endloop

	.text
stop:	B stop
