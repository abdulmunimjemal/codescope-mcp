import json,glob,re,subprocess as sp,sys,statistics as st
from concurrent.futures import ThreadPoolExecutor
B=sys.argv[1]; SHOW=len(sys.argv)>2
def git(r,*a): return sp.run(["git","-C",r,*a],capture_output=True,text=True).stdout
def one(f):
    out=[]
    for x in json.load(open(f)):
        if x['status']!='ok': continue
        r='repos/'+x['repo']; sha=x['commit']; seed=x['seed_file']
        ch=set(git(r,'diff','--name-only',sha+'~1',sha).split('\n'))-{''}
        sp.run(["git","-C",r,"checkout","-qf",sha+"~1"],check=True)
        s=sp.run([B,"history",seed,"--root",r],capture_output=True,text=True).stdout
        got={m[1] for m in re.finditer(r"^    (?:\d+ times?|.*?): (\S+)",s,re.M)}-{seed}; want=ch-{seed}; h=len(got&want)
        p,c=h/max(len(got),1),h/len(want); out.append((x['repo'],p,c,2*p*c/max(p+c,.001),x['f1'],seed,sha[:8],len(got),len(want),h))
    sp.run(["git","-C",r,"checkout","-qf","-"]); return out
with ThreadPoolExecutor(3) as e: R=[o for o in e.map(one,sorted(glob.glob('crg-*.json')))]
for o in R: print(f"{o[0][0]:12} {len(o)} F1 {st.mean(x[3] for x in o):.3f}  theirs {st.mean(x[4] for x in o):.3f}")
A=[x for o in R for x in o]; print(len(A),"F1",round(st.mean(x[3] for x in A),3),"P",round(st.mean(x[1] for x in A),3),"R",round(st.mean(x[2] for x in A),3)," theirs",round(st.mean(x[4] for x in A),3), "better/worse", sum(x[3]>x[4]+.001 for x in A), sum(x[3]<x[4]-.001 for x in A))
