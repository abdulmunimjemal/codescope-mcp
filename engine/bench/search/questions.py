"""make.py SRC OUT: a copy of a Python project without docstrings, and a question from each one that was there"""
import ast,sys,os,json,shutil,re
src,out=sys.argv[1:]; shutil.rmtree(out,ignore_errors=True); Q=[]
for d,ds,fs in os.walk(src):
    ds[:]=[x for x in ds if x not in('.git','node_modules','.venv','venv','docs','examples','tests','test','__pycache__','.tox') and not os.path.islink(os.path.join(d,x))]
    for f in fs:
        if not f.endswith('.py') or f.startswith('test_') or f=='conftest.py': continue
        p=os.path.join(d,f); rel=os.path.relpath(p,src)
        try: t=open(p,encoding='utf8').read(); m=ast.parse(t)
        except Exception: continue
        L=t.split('\n'); cut=[]
        for n in ast.walk(m):
            if isinstance(n,(ast.Module,ast.ClassDef,ast.FunctionDef,ast.AsyncFunctionDef)) and n.body and isinstance(n.body[0],ast.Expr) and isinstance(n.body[0].value,ast.Constant) and isinstance(n.body[0].value.value,str):
                e=n.body[0]; cut.append((e.lineno,e.end_lineno,e.col_offset,len(n.body)==1))
                if isinstance(n,ast.Module): continue
                q=re.split(r'(?<=[.!?])\s|\n\s*\n',e.value.value.strip())[0]; q=re.sub(r':\w+:|[`*]','',q); q=' '.join(q.split()).rstrip('.')
                if 4<=len(q.split())<=25 and n.name not in q and not n.name.startswith('__'): Q.append(dict(q=q,file=rel,name=n.name,line=n.lineno))
        for a,b,c,only in cut:
            for i in range(a-1,b): L[i]=''
            if only: L[a-1]=' '*c+'pass'
        o=os.path.join(out,rel); os.makedirs(os.path.dirname(o),exist_ok=True); open(o,'w').write('\n'.join(L))
os.system(f'cd {out} && git init -q && git add . && git -c user.name=t -c user.email=t@e commit -qm a')
seen={}; Q=[x for x in Q if not (x['q'] in seen or seen.setdefault(x['q'],1)==0)]
json.dump(Q,open(out+'.json','w')); print(out,len(Q))
