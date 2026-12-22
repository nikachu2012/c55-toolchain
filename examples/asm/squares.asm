; long sum_squares(const int *p, int n)
; arguments: XAR0 = p, T0 = n; result in AC0
        .cpl_on
        .arms_on
        .global _sum_squares
        .text
_sum_squares:
        MOV     #0, AC0
        BCC     done, T0 <= #0
        SUB     #1, T0
        MOV     T0, CSR
        RPT     CSR
        SQAM    *AR0+, AC0
done:   RET
