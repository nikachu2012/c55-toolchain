; Interrupt vectors: 32 entries of 8 bytes, aligned to 256 bytes.
        .global _c_int00, _timer
        .sect "vectors"
        .align 256
        .ivec _c_int00, USE_RETA        ; 0: reset; two stacks with fast return
        .loop 3
        .ivec other
        .endloop
        .ivec _timer                    ; 4: timer 0
        .loop 27
        .ivec other
        .endloop

        .text
other:  B other
