import json,statistics as st
for k in ("ours","theirs-model","theirs-words"):
    A=[]
    for p in ("click","requests","rich","attrs"):
        try: r=json.load(open(f"nb/{p}.{k}.json"))
        except Exception as e: print(k,p,"missing"); continue
        A+=r; print(f"{k:13} {p:9} {st.mean(x['score'] for x in r):.3f}",end="  ")
    a=[x for x in A if x['rank']>=0]
    if A: print(f"| all {len(A)}: score {st.mean(x['score'] for x in A):.3f}, place found {len(a)/len(A):.3f}, callers then {st.mean(x['score'] for x in a):.3f}, names said {sum(x['n'] for x in a)}")
