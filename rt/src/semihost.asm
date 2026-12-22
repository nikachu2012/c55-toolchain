; int __c55_semihost(int function, int argument)
; The simulator does the work when this address is reached; on real hardware it does nothing.
	.global __c55_semihost
	.text
__c55_semihost:
	RET
