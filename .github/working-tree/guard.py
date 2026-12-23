"""Run from the checkout root. All arguments are data, including PR titles."""
import argparse
import hashlib
import re
import subprocess
from pathlib import Path


KIND = r"(?:feat|fix|docs|test|refactor|perf|build|ci|chore|style|revert|security|deps)"
# Dependabot and GitHub's Revert button generate the names after the first alternative.
BRANCH = re.compile(KIND + r"/[a-z0-9]+(?:-[a-z0-9]+)*|dependabot/\S+|revert-[0-9]+-\S+")
SUBJECT = re.compile(KIND + r"(?:\([a-z0-9][a-z0-9._/-]*\))?!?: \S[^\r\n]*|(?:Revert|Reapply) \"[^\r\n]+\"")
NUMBER = r"(?:0|[1-9][0-9]*)"
DEFAULT_RELEASE_PATTERN = rf"refs/tags/v{NUMBER}\.{NUMBER}\.{NUMBER}"
SHA = re.compile(r"[0-9a-f]{40}")
SHA256 = re.compile(r"[0-9a-f]{64}")


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def git(*args):
    return subprocess.check_output(["git", *args]).decode("utf-8", "replace").strip()


def branch(name):
    require(BRANCH.fullmatch(name), "Use type/kebab-case, for example fix/123-atomic-export.")


def subject(value, where):
    require(SUBJECT.fullmatch(value), f"Use type(scope): summary for {where}, for example fix(export): preserve existing files.")


def pr(args):
    # A fork's branch keeps the name its author gave it, and never reaches this repository.
    if not args.fork:
        branch(args.branch)
    subject(args.title, "the PR title")
    require(SHA.fullmatch(args.base) and SHA.fullmatch(args.head), "Supply full base and head commit SHAs.")
    require(git("rev-parse", "--is-shallow-repository") == "false", "Fetch full history to check all PR commits.")
    commits = git("log", "--no-merges", "--format=%H %s", f"{args.base}..{args.head}", "--")
    for entry in commits.splitlines():
        sha, _, message = entry.partition(" ")
        subject(message, f"commit {sha[:12]}")


def release(args):
    pattern = re.compile(args.tag_pattern)
    require(
        pattern.fullmatch(args.ref),
        "Expected refs/tags/vMAJOR.MINOR.PATCH without leading zeros or suffixes."
        if args.tag_pattern == DEFAULT_RELEASE_PATTERN
        else f"Tag ref {args.ref!r} does not match the required pattern.",
    )
    require(SHA.fullmatch(args.sha), "Supply the full reviewed commit SHA.")
    require(git("rev-parse", "--is-shallow-repository") == "false", "Fetch full history and tags before releasing.")
    oid = git("rev-parse", "--verify", args.ref)
    obj_type = git("cat-file", "-t", oid)
    if args.require_annotated or args.require_signed:
        require(obj_type == "tag", "Expected an annotated tag object, not a lightweight tag.")
    commit = git("rev-parse", "--verify", oid + "^{commit}")
    require(commit == args.sha, "Tag differs from the triggering commit. Stop and reconcile the remote ref.")
    result = subprocess.run(["git", "merge-base", "--is-ancestor", commit, args.base_ref])
    require(result.returncode == 0, f"Fetch {args.base_ref} and tag only a reviewed commit reachable from it.")
    if args.first_parent:
        first_parents = git("rev-list", "--first-parent", args.base_ref).splitlines()
        require(commit in first_parents, f"Commit {commit[:12]} is not on the first-parent history of {args.base_ref}.")
    if args.require_signed:
        tag_sig = subprocess.run(["git", "verify-tag", args.ref], capture_output=True, text=True)
        require(tag_sig.returncode == 0, "Tag signature verification failed. Configure trust and sign the release tag.")
        commit_sig = subprocess.run(["git", "verify-commit", commit], capture_output=True, text=True)
        require(commit_sig.returncode == 0, "Commit signature verification failed. Release only verified signed commits.")
    # The publisher must see this exact object, including the annotation.
    print(oid)


def sha256_file(path):
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(65536), b""):
            digest.update(chunk)
    return digest.hexdigest()


def safe_relpath(raw, base):
    require(raw and "\n" not in raw and "\r" not in raw, "Checksum entries must use single-line relative paths.")
    rel = Path(raw)
    require(not rel.is_absolute() and ".." not in rel.parts, f"Unsafe path in checksum manifest: {raw!r}")
    candidate = base / rel
    for parent in (base / Path(*rel.parts[:i]) for i in range(1, len(rel.parts) + 1)):
        require(not parent.is_symlink(), f"Refusing symlink in checksum path: {parent}")
    require(candidate.is_file(), f"Missing release artifact for checksum: {raw}")
    return candidate


def checksums(args):
    if args.checksum_action == "write":
        manifest = Path(args.manifest)
        require(not manifest.is_symlink(), "Refusing symlink checksum manifest.")
        entries = []
        seen = set()
        for raw in args.files:
            path = Path(raw)
            require(not path.is_symlink() and path.is_file(), f"Expected a regular file to hash: {raw}")
            name = path.name
            require(name not in seen and "\n" not in name and "\r" not in name, f"Duplicate or invalid artifact name: {name!r}")
            seen.add(name)
            entries.append((name, sha256_file(path)))
        require(entries, "Supply at least one artifact file to hash.")
        entries.sort(key=lambda item: item[0])
        lines = [f"{digest}  {name}\n" for name, digest in entries]
        manifest.write_text("".join(lines), encoding="utf-8")
        print(f"Wrote {len(entries)} SHA-256 checksum(s) to {manifest}")
    else:
        manifest = Path(args.manifest)
        require(not manifest.is_symlink() and manifest.is_file(), f"Checksum manifest not found: {manifest}")
        base = Path(args.dir) if args.dir else manifest.parent
        lines = [line for line in manifest.read_text(encoding="utf-8").splitlines() if line.strip()]
        require(lines, "Checksum manifest is empty.")
        seen = set()
        for line in lines:
            parts = line.split("  ", 1)
            require(len(parts) == 2 and SHA256.fullmatch(parts[0]), f"Malformed SHA-256 checksum line: {line!r}")
            expected, raw_name = parts
            require(raw_name not in seen, f"Duplicate artifact in checksum manifest: {raw_name!r}")
            seen.add(raw_name)
            actual = sha256_file(safe_relpath(raw_name, base))
            require(actual == expected, f"SHA-256 mismatch for {raw_name}: expected {expected}, got {actual}")
        print(f"Verified {len(seen)} SHA-256 checksum(s) from {manifest}")


def check():
    for name in ("check.sh", "security.sh"):
        subprocess.run(["bash", str(Path(__file__).with_name(name))], check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    commands.add_parser("check", help="run the same project and security checks as CI")
    commands.add_parser("branch").add_argument("branch")
    commands.add_parser("subject").add_argument("subject")
    pull = commands.add_parser("pr", help="validate branch, PR title and all new non-merge commits")
    pull.add_argument("--fork", action="store_true", help="do not check the branch name of a fork")
    for field in ("branch", "title", "base", "head"):
        pull.add_argument(field)
    tag = commands.add_parser("release", help="check a full tag ref and commit against fetched origin/main")
    tag.add_argument("ref")
    tag.add_argument("sha")
    tag.add_argument("--base-ref", default="refs/remotes/origin/main", help="protected default branch ref")
    tag.add_argument("--tag-pattern", default=DEFAULT_RELEASE_PATTERN, help="full-match regex for allowed tag refs")
    tag.add_argument("--first-parent", action="store_true", help="require the commit on the first-parent history")
    tag.add_argument("--require-annotated", action="store_true", help="reject lightweight tags")
    tag.add_argument("--require-signed", action="store_true", help="verify annotated tag and commit signatures")
    sums = commands.add_parser("checksums", help="write or verify SHA-256 checksums for release artifacts")
    sums_sub = sums.add_subparsers(dest="checksum_action", required=True)
    sums_write = sums_sub.add_parser("write", help="compute SHA-256 checksums for artifact files")
    sums_write.add_argument("manifest")
    sums_write.add_argument("files", nargs="+")
    sums_verify = sums_sub.add_parser("verify", help="verify release artifacts against a SHA-256 manifest")
    sums_verify.add_argument("manifest")
    sums_verify.add_argument("--dir", help="directory holding the artifacts (defaults to manifest parent)")
    args = parser.parse_args()
    if args.action == "check":
        check()
    elif args.action == "branch":
        branch(args.branch)
    elif args.action == "subject":
        subject(args.subject, "the commit or PR title")
    elif args.action == "pr":
        pr(args)
    elif args.action == "checksums":
        checksums(args)
    else:
        release(args)


if __name__ == "__main__":
    try:
        main()
    except subprocess.CalledProcessError as error:
        raise SystemExit(f"{error.cmd[0]} failed ({error.returncode}). Fix the failing check above before continuing.")
