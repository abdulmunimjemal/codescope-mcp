import sys, json, logging
from pathlib import Path
logging.disable(logging.CRITICAL)
if __name__ == "__main__":
    from code_review_graph.eval.runner import build_graph
    from code_review_graph.search import hybrid_search
    from code_review_graph.tools.query import query_graph
    p, emb = sys.argv[1], sys.argv[2] == "model"
    root = Path("nb", p).resolve(); store = build_graph(root, embed=emb); out = []
    for t in json.load(open(f"nb/{p}.tasks.json")):
        a = None; rank = -1
        for i, h in enumerate(hybrid_search(store, t["q"], limit=10)):
            qn = h.get("qualified_name") or ""
            if qn.split("::")[0].endswith("/" + t["file"]) and qn.split("::")[-1].split(".")[-1] == t["name"] and abs((h.get("line_start") or t["line"]) - t["line"]) < 8: a, rank = qn, i; break
        r = 0; names = set()
        if a:
            v = query_graph(pattern="callers_of", target=a, repo_root=str(root), detail_level="standard")
            names = {(x.get("name") or "").lower() for x in (v.get("data") or v.get("results") or [])}
            r = sum(w.lower() in names for w in t["want"]) / len(t["want"])
        out.append(dict(rank=rank, score=r, n=len(names), hit=sum(w.lower() in names for w in t["want"]), want=len(t["want"])))
    json.dump(out, open(f"nb/{p}.theirs-{sys.argv[2]}.json", "w"))
