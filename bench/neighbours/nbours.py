import sys,json,re,subprocess as sp
from concurrent.futures import ThreadPoolExecutor
B,p=sys.argv[1:3]
def run(*a): return sp.run([B,*a,"--root",f"nb/{p}"],capture_output=True,text=True).stdout
def one(t):
    hits=re.findall(r"^  (\S+?):(\d+) (\S+) \(",run("find",t["q"]),re.M)[:10]; rank=next((i for i,(f,l,n) in enumerate(hits) if f==t["file"] and n.split(".")[-1]==t["name"] and abs(int(l)-t["line"])<8),-1); names=set()
    if rank>=0:
        f,l,_=hits[rank]; names={m.split(".")[-1].lower() for m in re.findall(r"^  (?! )\S+?:\d+ (\S+)",run("callers",f"{f}:{l}","--all"),re.M)}
    h=sum(w.lower() in names for w in t["want"]); return dict(rank=rank,score=h/len(t["want"]),n=len(names),hit=h,want=len(t["want"]))
with ThreadPoolExecutor(3) as e: json.dump(list(e.map(one,json.load(open(f"nb/{p}.tasks.json")))),open(f"nb/{p}.ours.json","w"))
