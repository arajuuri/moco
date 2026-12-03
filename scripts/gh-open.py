#!/usr/bin/env python3
"""Open a prefilled GitHub "new pull request" or "new issue" page in the browser, for machines that can't run `gh`
(macOS 10.7, 10.14). Nothing is created until you press the button on GitHub, and no token is needed.

The repository comes from `git remote get-url origin`, or from --repo OWNER/NAME. The body is given with --body,
--body-file FILE, or on stdin (`--body-file -`).

Usage:
  scripts/gh-open.py pr    --title T [--body B | --body-file F] [--base main] [--head BRANCH] [--draft]
  scripts/gh-open.py issue --title T [--body B | --body-file F] [--type Bug] [--label L ...] [--assignee U]
  Both take --repo OWNER/NAME, --print (print the link, don't open it) and --no-check (skip the push check for pr).

Examples:
  scripts/gh-open.py pr --title "Fix the thing (closes #12)" --body-file /tmp/pr.md
  scripts/gh-open.py issue --title "Crash on start" --type Bug --body-file - <<'EOF'
  Steps to reproduce...
  EOF

`pr` compares --head (default: the current branch) with --base (default: main). Issue forms take `--type` (the
GitHub issue Type: Bug, Feature, Task...); GitHub ignores it if the repository has no such type. Priority, Size and
other project fields can't be prefilled; set them on the page.

A link over about 8000 characters is rejected by GitHub, so a long body is cut off with a note. Put the rest in a
comment, or shorten the body.
"""
import argparse, re, subprocess, sys
from urllib.parse import quote

MAX_URL = 8000
CUT_NOTE = "\n\n[Description cut off: the link was too long. Add the rest here.]"


def git(*args):
    try:
        return subprocess.check_output(["git"] + list(args), stderr=subprocess.DEVNULL).decode().strip()
    except Exception:
        return None


def repo_from_git():
    url = git("remote", "get-url", "origin")
    if not url:
        sys.exit("Can't read the git remote; pass --repo OWNER/NAME")
    m = re.search(r"github\.com[:/]([^/]+/[^/]+?)(?:\.git)?$", url)
    if not m:
        sys.exit("origin is not a GitHub remote (%s); pass --repo OWNER/NAME" % url)
    return m.group(1)


def read_body(args):
    if args.body is not None and args.body_file is not None:
        sys.exit("Give --body or --body-file, not both")
    if args.body_file == "-":
        return sys.stdin.read()
    if args.body_file:
        try:
            with open(args.body_file, encoding="utf-8") as f:
                return f.read()
        except OSError as e:
            sys.exit("Can't read %s: %s" % (args.body_file, e.strerror))
    return args.body or ""


def q(s):
    return quote(s, safe="")


def build(base_url, params, body):
    """The link, with the body cut down until it fits."""
    def make(b):
        return base_url + "?" + "&".join("%s=%s" % (k, q(v)) for k, v in params + [("body", b)] if v)
    url = make(body)
    if len(url) <= MAX_URL:
        return url, False
    lo, hi = 0, len(body)
    while lo < hi:  # the longest prefix that fits
        mid = (lo + hi + 1) // 2
        if len(make(body[:mid].rstrip() + CUT_NOTE)) <= MAX_URL:
            lo = mid
        else:
            hi = mid - 1
    return make(body[:lo].rstrip() + CUT_NOTE), True


def open_url(url):
    for cmd in (["open"], ["xdg-open"]):
        try:
            if subprocess.call(cmd + [url]) == 0:
                return True
        except OSError:
            continue
    return False


def check_pushed(head, check):
    """Warn when the branch is not on origin, since the compare page would show nothing to compare."""
    if not check:
        return
    if git("ls-remote", "--heads", "origin", head) == "":
        print("warning: branch %s is not on origin; run `git push -u origin %s` first" % (head, head), file=sys.stderr)
    else:
        local, remote = git("rev-parse", head), git("rev-parse", "origin/" + head)
        if local and remote and local != remote:
            print("warning: %s differs from origin/%s; push before you open the PR" % (head, head), file=sys.stderr)


def main():
    ap = argparse.ArgumentParser(description="Open a prefilled GitHub new-PR or new-issue page", epilog=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--repo", help="OWNER/NAME (default: from git remote origin)")
    sub = ap.add_subparsers(dest="cmd", required=True)
    for name in ("pr", "issue"):
        p = sub.add_parser(name)
        p.add_argument("--title", required=True)
        p.add_argument("--body")
        p.add_argument("--body-file", help="read the body from FILE, or from stdin with -")
        p.add_argument("--print", action="store_true", dest="only_print", help="print the link instead of opening it")
        if name == "pr":
            p.add_argument("--base", default="main")
            p.add_argument("--head", help="branch to compare (default: the current branch)")
            p.add_argument("--draft", action="store_true")
            p.add_argument("--no-check", action="store_true", help="don't check that the branch is pushed")
        else:
            p.add_argument("--type", help="issue Type, e.g. Bug, Feature, Task")
            p.add_argument("--label", action="append", default=[])
            p.add_argument("--assignee")
    args = ap.parse_args()

    repo = args.repo or repo_from_git()
    root = "https://github.com/" + repo
    body = read_body(args)
    if args.cmd == "pr":
        head = args.head or git("rev-parse", "--abbrev-ref", "HEAD")
        if not head or head == "HEAD":
            sys.exit("Not on a branch; pass --head BRANCH")
        if head == args.base:
            sys.exit("The head branch is the same as the base (%s); switch branches or pass --head" % head)
        check_pushed(head, not args.no_check)
        params = [("expand", "1"), ("title", args.title)]
        if args.draft:
            params.append(("draft", "1"))
        url, cut = build("%s/compare/%s...%s" % (root, q(args.base), q(head)), params, body)
    else:
        params = [("title", args.title), ("type", args.type), ("assignees", args.assignee)]
        params += [("labels", ",".join(args.label))] if args.label else []
        url, cut = build(root + "/issues/new", params, body)

    if cut:
        print("warning: the body was too long for a link and has been cut off", file=sys.stderr)
    print(url)
    if not args.only_print and not open_url(url):
        print("Couldn't open a browser; copy the link above.", file=sys.stderr)


if __name__ == "__main__":
    main()
