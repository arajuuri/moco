#!/usr/bin/env python3
"""Read-only GitHub issue and PR viewer for machines that can't run `gh` (macOS 10.7, 10.14).

No token needed: it uses the unauthenticated REST API (60 requests per hour per IP) on a public repo.
The repository comes from `git remote get-url origin`, or from --repo OWNER/NAME.

Usage:
  scripts/gh-read.py list [--state open|closed|all] [--issues|--prs] [--limit N]
  scripts/gh-read.py view NUMBER [--comments]
  scripts/gh-read.py --repo OWNER/NAME list
"""
import argparse, json, re, subprocess, sys, urllib.error, urllib.request

API = "https://api.github.com"


def repo_from_git():
    try:
        url = subprocess.check_output(["git", "remote", "get-url", "origin"], stderr=subprocess.DEVNULL).decode().strip()
    except Exception:
        sys.exit("Can't read the git remote; pass --repo OWNER/NAME")
    m = re.search(r"github\.com[:/]([^/]+/[^/]+?)(?:\.git)?$", url)
    if not m:
        sys.exit("origin is not a GitHub remote (%s); pass --repo OWNER/NAME" % url)
    return m.group(1)


def get(path):
    req = urllib.request.Request(API + path, headers={"Accept": "application/vnd.github+json", "User-Agent": "moco-gh-read"})
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            return json.load(r)
    except urllib.error.HTTPError as e:
        if e.code in (403, 429) and e.headers.get("X-RateLimit-Remaining") == "0":
            sys.exit("GitHub rate limit reached (60 requests per hour without a token); try again later")
        if e.code == 404:
            sys.exit("Not found (wrong repo or number, or the repo is private and needs a token)")
        sys.exit("GitHub returned HTTP %d" % e.code)
    except urllib.error.URLError as e:
        sys.exit("Request failed: %s" % e.reason)


def fetch_all(path, limit):
    out, page = [], 1
    sep = "&" if "?" in path else "?"
    while len(out) < limit:
        batch = get("%s%sper_page=100&page=%d" % (path, sep, page))
        out.extend(batch)
        if len(batch) < 100:
            break
        page += 1
    return out[:limit]


def label(i):
    kind = "PR" if "pull_request" in i else "issue"
    t = (i.get("type") or {}).get("name") or "-"
    return kind, t


def cmd_list(args, repo):
    items = fetch_all("/repos/%s/issues?state=%s" % (repo, args.state), args.limit)
    shown = 0
    for i in items:
        kind, t = label(i)
        if args.issues and kind != "issue":
            continue
        if args.prs and kind != "PR":
            continue
        status = (i.get("status") or {}).get("name")
        extra = "  [%s]" % status if status else ""
        state = "" if args.state == "open" else " (%s)" % i["state"]
        print("%-5s #%-4d %-12s %s%s%s" % (kind, i["number"], t, i["title"], state, extra))
        shown += 1
    if not shown:
        print("Nothing found.")


def cmd_view(args, repo):
    i = get("/repos/%s/issues/%d" % (repo, args.number))
    kind, t = label(i)
    print("%s #%d: %s" % (kind, i["number"], i["title"]))
    print("State: %s   Type: %s   Author: %s" % (i["state"], t, i["user"]["login"]))
    if i.get("labels"):
        print("Labels: " + ", ".join(l["name"] for l in i["labels"]))
    if i.get("status"):
        print("Project status: " + i["status"]["name"])
    print("Created: %s   Updated: %s" % (i["created_at"], i["updated_at"]))
    print(i["html_url"])
    print()
    print(i.get("body") or "(no description)")
    if args.comments and i["comments"]:
        for c in fetch_all("/repos/%s/issues/%d/comments" % (repo, args.number), 200):
            print("\n--- %s, %s ---" % (c["user"]["login"], c["created_at"]))
            print(c["body"])
    elif i["comments"]:
        print("\n(%d comments; use --comments to show them)" % i["comments"])


def main():
    p = argparse.ArgumentParser(description="Read-only GitHub issue and PR viewer (no token)")
    p.add_argument("--repo", help="OWNER/NAME (default: from git remote origin)")
    sub = p.add_subparsers(dest="cmd")
    sub.required = True
    l = sub.add_parser("list", help="list issues and PRs")
    l.add_argument("--state", choices=["open", "closed", "all"], default="open")
    g = l.add_mutually_exclusive_group()
    g.add_argument("--issues", action="store_true", help="issues only")
    g.add_argument("--prs", action="store_true", help="pull requests only")
    l.add_argument("--limit", type=int, default=100)
    v = sub.add_parser("view", help="show one issue or PR")
    v.add_argument("number", type=int)
    v.add_argument("--comments", action="store_true")
    args = p.parse_args()
    repo = args.repo or repo_from_git()
    {"list": cmd_list, "view": cmd_view}[args.cmd](args, repo)


if __name__ == "__main__":
    main()
