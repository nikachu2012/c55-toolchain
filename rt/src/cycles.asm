; unsigned long __c55_cycles(int 3, int 0): the count is returned in AC0
	.global __c55_cycles, __c55_semihost
	.text
__c55_cycles:
	MOV #0, AC0
	B __c55_semihost
