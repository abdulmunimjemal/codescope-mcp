"""code-review-graph's own co-change test (its functions, its rules) on other projects: one graph of today's project, as it does."""
import sys, json, logging
from pathlib import Path
logging.disable(logging.CRITICAL)
if __name__ == "__main__":
    from code_review_graph.eval.benchmarks import impact_accuracy as ia
    from code_review_graph.eval.runner import build_graph
    root, commits, out = Path(sys.argv[1]).resolve(), sys.argv[2].split(","), sys.argv[3]
    store = build_graph(root)
    rows = ia.run(root, store, {"name": root.name, "test_commits": [{"sha": s} for s in commits]})
    json.dump([r for r in rows if r["ground_truth_mode"] == ia.MODE_CO_CHANGE], open(out, "w"))
