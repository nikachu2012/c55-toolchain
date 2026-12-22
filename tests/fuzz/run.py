"""Random C programs with known results.

usage: python3 tests/fuzz/run.py FIRST LAST [FEATURES] [CC-OPTIONS]
gen.py writes each program together with the output computed in Python; the program is then built
with c55-cc and run on c55-sim. FEATURES: s = also structures, n = no long long. "gen" counts programs that
the generator could not finish. Needs `cargo build --release` first.
"""
import subprocess,sys,os,tempfile,concurrent.futures as cf
S=tempfile.mkdtemp(prefix='c55fuzz')
B = os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', '..', 'target', 'release', '')
os.makedirs(S,exist_ok=True)
a,b=int(sys.argv[1]),int(sys.argv[2]); feat=sys.argv[3] if len(sys.argv)>3 else ''; opts=sys.argv[4].split() if len(sys.argv)>4 else []
def one(i):
    p=f"{S}/{i}"
    try:
        g=subprocess.run([sys.executable,'-I',os.path.dirname(os.path.abspath(__file__))+'/gen.py',str(i),p+'.exp',feat],capture_output=True,text=True,timeout=30)
    except subprocess.TimeoutExpired: return i,'skip'
    if g.returncode: return i,'gen '+g.stderr[-200:]
    open(p+'.c','w').write(g.stdout)
    c=subprocess.run([B+'c55-cc','-w',*opts,p+'.c','-o',p+'.out'],capture_output=True,text=True)
    if c.returncode: return i,'cc '+c.stderr[:300]
    r=subprocess.run([B+'c55-sim','-n','200000000',p+'.out'],capture_output=True,text=True)
    if r.stdout!=open(p+'.exp').read(): return i,'DIFF '+r.stderr[:150]
    for x in ('.c','.out','.exp'): os.remove(p+x)
    return i,'ok'
n={}
with cf.ThreadPoolExecutor(10) as x:
    for i,r in x.map(one,range(a,b)):
        k=r.split()[0]; n[k]=n.get(k,0)+1
        if k not in('ok','skip') and n[k]<=6: print(i,r)
print(n)
if S and not os.listdir(S): os.rmdir(S)
else: print('failing programs are in',S)
sys.exit(any(k not in('ok','gen','skip') for k in n))
