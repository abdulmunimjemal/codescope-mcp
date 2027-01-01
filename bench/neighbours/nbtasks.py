import json,ast,sys
for p in sys.argv[1:]:
    Q=json.load(open(f'nb/{p}.json')); S=json.load(open(f'nb/{p}.oracle.json'))['sites']; enc={}
    def around(f,l):
        if f not in enc:
            enc[f]=[(n.lineno,n.end_lineno,n.name) for n in ast.walk(ast.parse(open(f'nb/{p}/{f}').read())) if isinstance(n,(ast.FunctionDef,ast.AsyncFunctionDef))]
        v=[x for x in enc[f] if x[0]<=l<=x[1]]; return max(v)[2] if v else None
    T=[]
    for q in Q:
        t=open(f"nb/{p}/{q['file']}").read().split('\n'); ln=q['line']
        while not t[ln-1].lstrip().startswith(('def ','async def ','class ')): ln+=1
        if t[ln-1].lstrip().startswith('class '): continue
        want=sorted({around(s['file'],s['line']) for s in S if s['kind']=='call' and any(r['f']==q['file'] and r['l']==ln for r in s['raw'])}-{None,q['name']})
        if want: T.append(dict(q=q['q'],file=q['file'],name=q['name'],line=ln,want=want))
    json.dump(T,open(f'nb/{p}.tasks.json','w')); print(p,len(T))
