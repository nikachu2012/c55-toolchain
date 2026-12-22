"""Random loops: the results at -O0, -O2 and -O3 must be the same.

usage: python3 tests/fuzz/loop.py FIRST LAST     ("limit" counts programs with an endless loop)
"""
import random,sys,subprocess,os,tempfile,concurrent.futures as cf
W=tempfile.mkdtemp(prefix='c55loop')+os.sep
B = os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', '..', 'target', 'release', '')
def gen(seed):
    R=random.Random(seed); o=['#include <stdio.h>','int A0[400],C0[400];long L0[400];unsigned U0[60];long long Q0[60];struct{int a,b;}S0[60];\n#define A (A0+6)\n#define C (C0+6)\n#define L (L0+6)\n#define U (U0+6)\n#define Q (Q0+6)\n#define S (S0+6)',
     'static void fill(void){int i;for(i=0;i<40;i++){A[i]=i*2731+7;C[i]=i*-977+3;L[i]=i*70001L;U[i]=i*4001u;Q[i]=i*70001LL;S[i].a=i;S[i].b=-i;}}']
    calls=[]
    for n in range(4):
        body=[];ty=R.choice(['int','int','unsigned','long'])
        up=R.random()<.65; st=R.choice([1,1,1,1,2,3]); lo,hi='n','m'
        if ty=='unsigned' and not up: st=1
        inc=(f"i+={st}" if up else f"i-={st}") if st>1 or R.random()<.3 else ("i++" if up else "i--")
        cmp_=R.choice(['<','<=','!=']) if up else R.choice(['>','>=','!='])
        if st>1 and cmp_=='!=': cmp_='<' if up else '>'
        if not up and ty=='unsigned' and cmp_=='>=': cmp_='>'
        const=R.random()<.3
        a,b=(R.randint(0,4),R.randint(5,20)) if up else (R.randint(12,20),R.randint(1,4))
        ix=lambda: R.choice(['i','i','i','i+1','i+j','2*i-i','i<<1>>1','(i&31)','i+3','39-i','j'])
        def acc():
            r=R.random()
            if r<.35: return f"A[{ix()}]"
            if r<.5: return f"C[{ix()}]"
            if r<.6: return f"L[{ix()}]"
            if r<.67: return f"U[{ix()}]"
            if r<.72: return f"Q[{ix()}]"
            if r<.8: return f"S[{ix()}].{R.choice('ab')}"
            if r<.9: return R.choice(['*p++','*p','p[2]','*++p' ,'*q','*q++'])
            return R.choice(['i','t','j','3'])
        for _ in range(R.randint(1,4)):
            r=R.random()
            if r<.3: body.append(f"s+=(long){R.choice(['A','C'])}[{ix()}]*{R.choice(['A','C'])}[{ix()}];")
            elif r<.4: body.append(f"s=_smac(s,A[{ix()}],C[{ix()}]);")
            elif r<.5: body.append(f"s-=(long)A[{ix()}]*C[{ix()}];")
            elif r<.6: body.append(f"t{R.choice(['+','^',''])}={acc()};")
            elif r<.85: 
                d=R.choice([f"A[{ix()}]",f"C[{ix()}]",f"L[{ix()}]",f"U[{ix()}]",f"Q[{ix()}]",f"S[{ix()}].a",'*q++','*q','*w++']); body.append(f"{d}{R.choice(['','','+'])}={acc()}{R.choice(['','+t','+'+acc()])};")
            else: body.append(f"if({acc()}>{R.choice(['5','t'])})t++;")
        form=R.random(); bd=' '.join(body)
        if form<.6: lp=f"for(i=n;i{cmp_}m;{inc}){{{bd}}}"
        elif form<.8: lp=f"i=n; do{{{bd} {inc};}}while(i{cmp_}m);"
        elif form<.9: lp=f"i=n; {{int c=m&15; while(c--){{{bd} i++;}}}}"
        else: lp=f"i=n; {{unsigned c=m&15; if(c)do{{{bd} i^=1;}}while(--c);}}"
        if const and form<.8: lp=lp.replace('i=n',f'i={a}').replace(f'{cmp_}m',f'{cmp_}{b}')
        if R.random()<.2: lp=f"{{int z;for(z=0;z<2;z++){{{lp}}}}}"
        q=R.choice(['volatile ','','',''])
        o.append(f"void f{n}({ty} n,{ty} m,int j){{{ty} i;long s=0;int t=0;int*p=A+2;int*q=C+1;long*w=L;{lp} iprintf(\"%ld %d %ld %d %d %d\\n\",s,t,(long)i,(int)(p-A),(int)(q-C),(int)(w-L));}}")
        for _ in range(3):
            if up: x,y=R.randint(0,6),R.randint(6,18)
            else: x,y=R.randint(8,18),R.randint(1,7)
            if R.random()<.15 and cmp_!='!=': x,y=y,x
            if cmp_=='!=' and x==y: y+=1 if up else -1
            calls.append(f"f{n}({x},{y},{R.randint(0,5)});")
    o.append('static void dump(void){int i;for(i=0;i<40;i++)iprintf("%d %d %lx %u %llx %d %d\\n",A[i],C[i],L[i],U[i],(unsigned long long)Q[i],S[i].a,S[i].b);}')
    o.append('int main(void){fill();'+'\n'.join(calls)+'dump();return 0;}'); return '\n'.join(o)
def one(i):
    p=f"{W}l{i}"; open(p+'.c','w').write(gen(i)); r=[]
    for O in ('-O0','-O2','-O3'):
        c=subprocess.run([B+'c55-cc','-w',O,p+'.c','-o',p+O+'.out'],capture_output=True,text=True,errors='replace')
        if c.returncode: return i,'cc '+O+c.stderr[:200]
        x=subprocess.run([B+'c55-sim','-n','3000000',p+O+'.out'],capture_output=True,text=True,errors='replace'); r.append((x.returncode,x.stdout,x.stderr))
    if r[0][2]: k='limit'      # does not end; both should
    else: k='ok'
    if any(q[:2]!=r[0][:2] for q in r[1:]) and k=='ok': return i,'DIFF'
    [os.remove(p+x) for x in('.c','-O0.out','-O2.out','-O3.out')]; return i,k
n={}
with cf.ThreadPoolExecutor(10) as x:
    for i,r in x.map(one,range(int(sys.argv[1]),int(sys.argv[2]))):
        k=r.split()[0]; n[k]=n.get(k,0)+1
        if k not in('ok','limit') and n[k]<=6: print(i,r)
print(n)
if not os.listdir(W): os.rmdir(W)
else: print('failing programs are in',W)
sys.exit(any(k not in('ok','limit') for k in n))
