"""Random C programs with their expected output. usage: gen.py seed > prog.c, writes expected to argv[2]"""
import random,sys
R=random.Random(int(sys.argv[1])); feat=sys.argv[3] if len(sys.argv)>3 else ''
B={'int':(16,1),'unsigned':(16,0),'long':(32,1),'unsigned long':(32,0),'long long':(40,1),'unsigned long long':(40,0),'char':(16,1),'short':(16,1),'unsigned short':(16,0)}
TY=['int','unsigned','long','unsigned long','int','long','char','unsigned short']+([] if 'n' in feat else ['long long','unsigned long long'])
def wrap(v,t):
    b,s=B[t]; v&=(1<<b)-1
    return v-(1<<b) if s and v>>(b-1) else v
def prom(t):
    if ':' in t: return 'int' if t[0]=='i' or int(t.split(':')[1])<16 else 'unsigned'
    return {'char':'int','short':'int','unsigned short':'unsigned'}.get(t,t)
def common(a,b):
    a,b=prom(a),prom(b)
    if B[a][0]!=B[b][0]: return a if B[a][0]>B[b][0] else b
    return a if not B[a][1] else b
class E:
    def __init__(s,ty,txt,fn): s.ty,s.txt,s.fn=ty,txt,fn
def lit():
    t=R.choice(['int','int','unsigned','long','unsigned long']+([] if 'n' in feat else['long long']))
    b,s=B[t]
    v=R.choice([0,1,2,3,7,8,15,16,255,256,1000,(1<<(b-1))-1,R.getrandbits(b-1),R.getrandbits(8),R.getrandbits(4)])
    if s and R.random()<.4: v=-v
    suf={'int':'','unsigned':'u','long':'L','unsigned long':'UL','long long':'LL'}[t]
    txt=f"{v}{suf}" if v>=0 else f"({v}{suf})"
    return E(t,txt,lambda m:v)
class Prog:
    def __init__(s):
        s.g={}; s.arr={}; s.funcs=[]; s.out=[]
    fmt={}
    def ref(s,n,i): return s.fmt.get(n,n+'[{}]').format(i)
    def var(s,env):
        c=[(n,t,'v') for n,t in env.items()]+[(n,t,'g') for n,t in s.g.items()]+[(n,t,'a') for n,(t,k) in s.arr.items()]
        return R.choice(c)
    def expr(s,env,d,calls=True):
        r=R.random()
        if d<=0 or r<.12:
            if R.random()<.3: return lit()
            n,t,k=s.var(env)
            if k=='a':
                i=s.expr(env,0,False) if d<=0 else s.expr(env,d-1,calls and n not in s.fmt); L=s.arr[n][1]
                return E(t,s.ref(n,f"({i.txt}) & {L-1}"),lambda m,n=n,i=i,L=L:m[n][i.fn(m)&(L-1)])
            return E(t,n,lambda m,n=n:m[n])
        if r<.60:
            op=R.choice(['+','-','*','&','|','^','+','-','*'])
            a,b=s.expr(env,d-1,calls),s.expr(env,d-1,calls); t=common(a.ty,b.ty)
            f={'+':lambda x,y:x+y,'-':lambda x,y:x-y,'*':lambda x,y:x*y,'&':lambda x,y:x&y,'|':lambda x,y:x|y,'^':lambda x,y:x^y}[op]
            return E(t,f"({a.txt} {op} {b.txt})",lambda m:wrap(f(wrap(a.fn(m),t),wrap(b.fn(m),t)),t))
        if r<.68:
            op=R.choice(['/','%']); a,b=s.expr(env,d-1,calls),s.expr(env,d-1,calls)
            if R.random()<.5:
                k=R.choice([1,2,3,4,5,7,8,10,16,100,128,1024]); b=E('int',str(k),lambda m:k); t=common(a.ty,b.ty); bt=b.txt; bf=b.fn
            else:
                t=common(a.ty,b.ty); bt=f"({b.txt} | 1)"; bf=lambda m:wrap(b.fn(m),prom(b.ty))|1
            def f(m):
                x,y=wrap(a.fn(m),t),wrap(bf(m),t); q=abs(x)//abs(y)
                if (x<0)!=(y<0): q=-q
                return wrap(q if op=='/' else x-q*y,t)
            return E(t,f"({a.txt} {op} {bt})",f)
        if r<.77:
            op=R.choice(['<<','>>']); a=s.expr(env,d-1,calls); t=prom(a.ty); b=B[t][0]
            if R.random()<.6:
                k=R.randrange(b); kt=str(k); kf=lambda m:k
            else:
                c=s.expr(env,d-1,calls); mk=15 if b==16 else 31; kt=f"({c.txt} & {mk})"; kf=lambda m:c.fn(m)&mk
            return E(t,f"({a.txt} {op} {kt})",lambda m:wrap(wrap(a.fn(m),t)<<kf(m) if op=='<<' else wrap(a.fn(m),t)>>kf(m),t))
        if r<.85:
            op=R.choice(['<','<=','>','>=','==','!=']); a,b=s.expr(env,d-1,calls),s.expr(env,d-1,calls); t=common(a.ty,b.ty)
            f={'<':lambda x,y:x<y,'<=':lambda x,y:x<=y,'>':lambda x,y:x>y,'>=':lambda x,y:x>=y,'==':lambda x,y:x==y,'!=':lambda x,y:x!=y}[op]
            return E('int',f"({a.txt} {op} {b.txt})",lambda m:int(f(wrap(a.fn(m),t),wrap(b.fn(m),t))))
        if r<.89:
            a,b=s.expr(env,d-1,False),s.expr(env,d-1,False); op=R.choice(['&&','||'])
            return E('int',f"({a.txt} {op} {b.txt})",lambda m:int(bool(a.fn(m)) and bool(b.fn(m))) if op=='&&' else int(bool(a.fn(m)) or bool(b.fn(m))))
        if r<.92:
            c,a,b=s.expr(env,d-1,False),s.expr(env,d-1,False),s.expr(env,d-1,False); t=common(a.ty,b.ty)
            return E(t,f"({c.txt} ? {a.txt} : {b.txt})",lambda m:wrap(a.fn(m) if c.fn(m) else b.fn(m),t))
        if r<.95:
            a=s.expr(env,d-1,calls); t=prom(a.ty); op=R.choice(['-','~','!'])
            if op=='!': return E('int',f"(!{a.txt})",lambda m:int(not a.fn(m)))
            return E(t,f"({op}{a.txt})",lambda m:wrap(-a.fn(m) if op=='-' else ~a.fn(m),t))
        if r<.98 or not calls or not s.funcs:
            a=s.expr(env,d-1,calls); t=R.choice(TY)
            return E(t,f"(({t}){a.txt})",lambda m:wrap(a.fn(m),t))
        f=R.choice(s.funcs); args=[s.expr(env,d-2,False) for _ in f['p']]
        def call(m):
            v=[wrap(a.fn(m),t) for a,(_,t) in zip(args,f['p'])]
            return f['run'](m,v)
        return E(f['ret'],f"{f['n']}({', '.join(a.txt for a in args)})",call)
    # statements return (text lines, runner)
    def assign(s,env,d,ro=()):
        while True:
            n,t,k=s.var(env)
            if n not in ro: break
        e=s.expr(env,d); 
        if R.random()<.25:
            op=R.choice(['+','-','^','|','&','*']); ct=common(t,e.ty)
            f={'+':lambda x,y:x+y,'-':lambda x,y:x-y,'*':lambda x,y:x*y,'&':lambda x,y:x&y,'|':lambda x,y:x|y,'^':lambda x,y:x^y}[op]
        else: op=''
        if k=='a':
            i=s.expr(env,1,False); L=s.arr[n][1]
            # order of evaluation: index has no side effects, value may call functions that change globals
            tmp=E(e.ty,e.txt,e.fn)
            i2=R.randrange(L)
            if e.txt.find('f')>=0: i=E('int',str(i2),lambda m:i2)
            def run(m):
                v=e.fn(m); j=i.fn(m)&(L-1)
                m[n][j]=wrap(f(wrap(m[n][j],ct),wrap(v,ct)),t) if op else wrap(v,t)
            return [s.ref(n,f"({i.txt}) & {L-1}")+f" {op}= {e.txt};"],run
        def run(m):
            v=e.fn(m); m[n]=wrap(f(wrap(m[n],ct),wrap(v,ct)),t) if op else wrap(v,t)
        return [f"{n} {op}= {e.txt};"],run
    def stmt(s,env,d,ro=(),depth=0):
        r=R.random()
        if d<=0 or r<.55: return s.assign(env,R.randint(1,3),ro)
        if r<.72:
            c=s.expr(env,2); a,ra=s.block(env,d-1,ro,depth); b,rb=s.block(env,d-1,ro,depth)
            def run(m): (ra if c.fn(m) else rb)(m)
            return [f"if ({c.txt}) {{",*a,"} else {",*b,"}"],run
        if r<.9 and depth<2:
            i=f"i{len(env)}"; n=R.randint(1,9); t=R.choice(['int','unsigned','int','long']); env2=dict(env); env2[i]=t; dn=R.random()<.3
            a,ra=s.block(env2,d-1,ro+(i,),depth+1)
            def run(m):
                for k in (range(n,0,-1) if dn else range(n)): m[i]=k; ra(m)
                m[i]=None
            return [f"{{ {t} {i}; for ({i} = {n if dn else 0}; {i} {'> 0' if dn else f'< {n}'}; {i}{'--' if dn else '++'}) {{",*a,"} }"],run
        c=s.expr(env,2); k=R.choice([3,7]); cs=sorted(R.sample(range(k+1),R.randint(1,k))); L=[f"switch ((int)(({c.txt}) & {k})) {{"]; rs={}
        for x in cs:
            a,ra=s.block(env,d-1,ro,depth); L+= [f"case {x}:",*a,"break;"]; rs[x]=ra
        a,rd=s.block(env,d-1,ro,depth); L+=["default:",*a,"}"]
        def run(m): rs.get(c.fn(m)&k,rd)(m)
        return L,run
    def block(s,env,d,ro=(),depth=0):
        T=[];rr=[]
        for _ in range(R.randint(1,3)):
            t,r=s.stmt(env,d,ro,depth); T+=t; rr.append(r)
        def run(m):
            for r in rr: r(m)
        return T,run
    def func(s,n):
        ps=[(f"p{i}",R.choice(TY)) for i in range(R.randint(0,7))]; ls=[(f"v{i}",R.choice(TY)) for i in range(R.randint(1,6))]; ret=R.choice(TY)
        env=dict(ps+ls); inits=[s.expr(dict(ps),1,False) for _ in ls]
        body,rb=s.block(env,2); e=s.expr(env,2)
        def run(m,args):
            old={k:m.get(k) for k in env}; new={k:v for (k,_),v in zip(ps,args)}
            m.update(new)
            iv=[wrap(i.fn(m),t) for i,(_,t) in zip(inits,ls)]
            for (k,_),v in zip(ls,iv): m[k]=v
            rb(m); r=wrap(e.fn(m),ret); m.update(old); return r
        s.out.append(f"{ret} {n}({', '.join(f'{t} {p}' for p,t in ps) or 'void'})\n{{")
        for (k,t),i in zip(ls,inits): s.out.append(f"{t} {k} = {i.txt};")
        s.out+=body+[f"return {e.txt};\n}}"]
        s.funcs.append(dict(n=n,p=ps,ret=ret,run=run))
p=Prog(); m={}
for i in range(R.randint(3,8)):
    t=R.choice(TY); p.g[f"g{i}"]=t; v=wrap(R.getrandbits(40),t) if R.random()<.7 else R.randrange(20); m[f"g{i}"]=v
    suf='LL' if B[t][0]==40 else 'L'
    p.out.append(f"{t} g{i} = ({t}){'('+str(v)+suf+')' if v>=0 else '(-'+str(-v-1)+suf+' - 1)'};")
for i in range(R.randint(1,3)):
    t=R.choice(TY); L=R.choice([4,8,16]); p.arr[f"a{i}"]=(t,L); v=[wrap(R.getrandbits(16),t) for _ in range(L)]; m[f"a{i}"]=v
    p.out.append(f"{t} a{i}[{L}] = {{ {', '.join(f'({t})({x}L)' for x in v)} }};")
if 's' in feat:
    # structures with plain members, bit fields and arrays, in arrays, 2-D arrays and through pointers
    for z in range(R.randint(1,3)):
        L=R.choice([2,4,8]); fs=[]; txt=[]; nm=f"s{z}"; own=R.choice(['A','P','M'])
        k=R.randint(1,5)
        for q in range(k):
            t=R.choice(TY); r=R.random(); f=f"m{q}"; key=f"{nm}_{q}"
            if r<.3:
                w=R.randint(1,16); un=R.random()<.6; t='unsigned' if un else 'int'
                B[f'{t}:{w}']=(w,int(not un)); txt.append(f"{t} {f}:{w};"); ty2=f'{t}:{w}'
                ref='.'+f
            elif r<.5: d=R.choice([2,3]); txt.append(f"{t} {f}[{d}];"); ref=f".{f}[{R.randrange(d)}]"; ty2=t
            else: txt.append(f"{t} {f};"); ref='.'+f; ty2=t
            base={'A':nm+'[{}]','P':f'(p{nm} + ({{}}))[0]','M':nm+'M[({})>>1][({})&1]'}[own]
            p.arr[key]=(ty2,L); p.fmt[key]=base.replace('({})','({0})')+ref if own=='M' else base+ref; m[key]=[0]*L
        p.out.append(f"struct {nm} {{ {' '.join(txt)} }} "+(f"{nm}M[{L//2}][2];" if own=='M' else f"{nm}[{L}], *p{nm} = {nm};"))
nf=R.randint(1,3)
for i in range(nf): p.func(f"f{i}")
body,rb=p.block({},3)
sys.setrecursionlimit(10000)
rb(m)
print("#include <stdio.h>"); print("\n".join(p.out)); print("int main(void)\n{"); print("\n".join(body))
exp=[]
def show(ty,e,v):
    if B[ty][0]==40: print(f'iprintf("%llx\\n", (unsigned long long){e});'); exp.append(f"{v&0xffffffffff:x}")
    else: print(f'iprintf("%lx\\n", (unsigned long){e});'); exp.append(f"{v&0xffffffff:x}")
for n,t in p.g.items(): show(t,n,m[n])
for n,(t,L) in p.arr.items():
    print(f"{{ int i; for (i = 0; i < {L}; i++) iprintf(\"%llx\\n\", (unsigned long long){p.ref(n,'i')}); }}")
    exp+= [f"{x&0xffffffffff:x}" for x in m[n]]
print("return 0;\n}")
open(sys.argv[2],'w').write("\n".join(exp)+"\n")
