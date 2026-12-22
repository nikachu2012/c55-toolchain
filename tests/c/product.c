#include <stdio.h>
typedef long long q; typedef unsigned long long uq;
volatile int A[]={0,1,-1,32767,-32768,1234,-4321,255}; volatile unsigned U[]={0,1,65535,32768};
q m1(int a,int b){return (q)a*b;} q m2(int a,int b){return ((q)a*b)<<1;} q m3(int a){return (q)a*-30000;} q m4(int a){return (q)a*40000;}
q m5(unsigned a,int b){return (q)a*b;} uq m6(int a,int b){return (uq)a*(uq)(long)b;} q m7(int a,int b){return (q)(int)(a+b)*(long)a;} q m8(int a,int b){ return (q)(unsigned long)a*b; }
static void p(q v){ printf("%lx:%08lx ",(long)(v>>32)&0xff,(unsigned long)v); }
int main(void){int i,j; for(i=0;i<8;i++)for(j=0;j<8;j++){int a=A[i],b=A[j]; p(m1(a,b));p(m2(a,b));p(m3(a));p(m4(a));p(m5(U[i&3],b));p(m6(a,b));p(m7(a,b));p(m8(a,b));puts("");} return 0;}
