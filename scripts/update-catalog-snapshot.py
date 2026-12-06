#!/usr/bin/env python3
"""Regenerate crates/moco-core/src/catalog_snapshot.json from https://models.dev/api.json.

Keeps a curated set of providers, only models with tool calling, and only the fields moco reads.
Usage: scripts/update-catalog-snapshot.py [--only ID] [path-to-api.json]   (downloads if no path is given)
--only ID refreshes just that provider and leaves the rest of the snapshot as it is.
"""
import json, sys, urllib.request

KEEP = ["anthropic", "openai", "google", "google-vertex", "openrouter", "deepseek", "groq", "xai", "mistral", "togetherai", "cerebras", "fireworks-ai", "amazon-bedrock"]

# models.dev lists the AWS access-key variables for Bedrock and project/location/ADC vars for Vertex; moco uses API keys.
ENV_OVERRIDE = {
    "amazon-bedrock": ["AWS_BEARER_TOKEN_BEDROCK"],
    "google-vertex": ["GOOGLE_VERTEX_API_KEY"],
}

def load(path):
    if path:
        return json.load(open(path))
    with urllib.request.urlopen("https://models.dev/api.json", timeout=60) as r:
        return json.load(r)

def trim(data, keep):
    out = {}
    for pid in keep:
        p = data.get(pid)
        if not p:
            continue
        models = {}
        for mid, m in p.get("models", {}).items():
            if not m.get("tool_call"):
                continue
            if m.get("status") == "deprecated":
                continue
            mod = m.get("modalities") or {}
            out_mod = mod.get("output") or []
            if out_mod and "text" not in out_mod:
                continue
            c = m.get("cost") or {}
            modalities = {"input": mod.get("input", [])}
            if out_mod:
                modalities["output"] = out_mod
            entry = {
                "id": mid,
                "name": m.get("name", mid),
                "reasoning": bool(m.get("reasoning")),
                "modalities": modalities,
                "limit": {"context": (m.get("limit") or {}).get("context", 0), "output": (m.get("limit") or {}).get("output", 0)},
            }
            if m.get("status"):
                entry["status"] = m["status"]
            if m.get("release_date"):
                entry["release_date"] = m["release_date"]
            if (m.get("provider") or {}).get("npm"):
                entry["provider"] = {"npm": m["provider"]["npm"]}
            if "input" in c and "output" in c:
                entry["cost"] = {k: c[k] for k in ("input", "output", "cache_read", "cache_write") if k in c}
                tiers = [
                    {**{k: t[k] for k in ("input", "output", "cache_read", "cache_write") if k in t}, "tier": {"size": t["tier"]["size"]}}
                    for t in c.get("tiers", [])
                    if t.get("tier", {}).get("type") == "context"
                ]
                if tiers:
                    entry["cost"]["tiers"] = tiers
            models[mid] = entry
        prov = {"id": pid, "name": p.get("name", pid), "env": ENV_OVERRIDE.get(pid, p.get("env", [])), "models": models}
        for k in ("npm", "api"):
            if p.get(k):
                prov[k] = p[k]
        out[pid] = prov
    return out

if __name__ == "__main__":
    args = sys.argv[1:]
    only = args[args.index("--only") + 1] if "--only" in args else None
    if only:
        del args[args.index("--only"):args.index("--only") + 2]
    dest = "crates/moco-core/src/catalog_snapshot.json"
    snap = trim(load(args[0] if args else None), [only] if only else KEEP)
    if only:
        snap = {**json.load(open(dest)), **snap}
    with open(dest, "w") as f:
        json.dump(snap, f, separators=(",", ":"), sort_keys=True)
    print(dest, sum(len(p["models"]) for p in snap.values()), "models in", len(snap), "providers")
