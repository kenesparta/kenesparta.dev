"""Run the release scripts against stand-ins for aws, curl, gh, git and sleep."""

import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent
OLD, NEW = "repo@sha256:" + "a" * 64, "repo@sha256:" + "b" * 64
STAMP = "v1.2.3 · build 0123456"
COMMIT = "0123456" + "0" * 33

STUBS = {
    # `image` holds what the function runs; `broken` names an image that Lambda refuses.
    "aws": r"""
case "$*" in
*get-function*"--query Code.ResolvedImageUri"*) cat image ;;
*get-function*) echo "ORIGIN_SECRET=leaked" ;;
*update-function-code*)
  while [ "$1" != --image-uri ]; do shift; done
  if [ "$2" = "$(cat broken)" ]; then echo refused >&2; exit 1; fi
  printf %s "$2" > image ;;
esac""",
    # The page of the new image appears after `delay` failed attempts.
    "curl": r"""
echo x >> attempts
[ "$(wc -l < attempts)" -gt "$(cat delay)" ] || exit 22
if [ "$(cat image)" = "$NEW" ]; then echo "<footer>$PAGE</footer>"; else echo old; fi""",
    "sleep": "",
    "gh": r"""case "$2" in */git/ref/*) echo "$REF" ;; *) echo "$TAG" ;; esac""",
    "git": r"""exit "$NOT_ON_MAIN" """,
}


def run(script: str, args: list[str], env: dict[str, str], files: dict[str, str]):
    with tempfile.TemporaryDirectory(prefix="release-") as name:
        work = Path(name)
        (work / "bin").mkdir()
        for tool, body in STUBS.items():
            path = work / "bin" / tool
            path.write_text(f"#!/bin/bash\n{body}\n", encoding="utf-8")
            path.chmod(0o700)
        for file, content in files.items():
            (work / file).write_text(content, encoding="utf-8")
        path = f"{work / 'bin'}:{os.environ['PATH']}"
        result = subprocess.run(
            ["bash", str(ROOT / script), *args], cwd=work, env={"PATH": path, **env},
            capture_output=True, text=True, timeout=30,
        )
        image, output = (
            (work / file).read_text(encoding="utf-8") if (work / file).exists() else None
            for file in ("image", "output")
        )
        return result.returncode, result.stdout + result.stderr, image, output


def deploy(*args: str, page: str = STAMP, delay: int = 0, broken: str = "none", image: str = OLD):
    env = {"FUNCTION_NAME": "f", "IMAGE_URI": NEW, "SITE_URL": "https://site.invalid/",
           "STAMP": STAMP, "NEW": NEW, "PAGE": page, "GITHUB_OUTPUT": "output"}
    return run("deploy_lambda.sh", list(args), env, {"image": image, "delay": str(delay), "broken": broken})


def verify(*, kind: str = "tag", target: str = COMMIT, reason: str = "valid", off_main: int = 0,
           signed_as: str = "v1.2.3"):
    tag = {"tag": signed_as, "object": {"sha": target}, "verification": {"verified": reason == "valid", "reason": reason}}
    env = {"GITHUB_REPOSITORY": "o/r", "NOT_ON_MAIN": str(off_main), "TAG": json.dumps(tag),
           "REF": json.dumps({"object": {"type": kind, "sha": "c" * 40}})}
    return run("verify_release_tag.sh", ["v1.2.3", COMMIT], env, {})[:2]


def main() -> int:
    failures = []
    cases = 0

    def check(name: str, passed: bool, output: str) -> None:
        nonlocal cases
        cases += 1
        if not passed:
            failures.append(f"{name}\n{output}")

    for name, args, code, image in (
        ("a release that serves its page stays", {}, 0, NEW),
        ("a cached error does not undo a release", {"delay": 3}, 0, NEW),
        ("another release's page restores the old image", {"page": "v1.2.2 · build 0123456"}, 1, OLD),
        ("a site that never answers restores the old image", {"delay": 99}, 1, OLD),
        ("an image that Lambda refuses changes nothing", {"broken": NEW}, 1, OLD),
        ("a failed restore is reported", {"delay": 99, "broken": OLD}, 1, NEW),
    ):
        rc, output, now, saved = deploy(**args)
        check(name, (rc, now, saved) == (code, image, f"previous={OLD}\n") and "leaked" not in output
              and ("do it by hand" in output) == (args.get("broken") == OLD), output)

    # What the workflow runs after the deploy step was cancelled halfway.
    for name, args, code, image in (
        ("a cancelled release goes back to the old image", {}, 0, OLD),
        ("a cancelled release that cannot go back is reported", {"broken": OLD}, 1, NEW),
    ):
        rc, output, now, _ = deploy("restore", OLD, image=NEW, **args)
        check(name, (rc, now) == (code, image) and ("do it by hand" in output) == bool(rc), output)

    for name, args, code in (
        ("an annotated, signed tag on main passes", {}, 0),
        ("a lightweight tag is refused", {"kind": "commit"}, 1),
        ("an unsigned tag is refused", {"reason": "unsigned"}, 1),
        ("a tag for another commit is refused", {"target": "f" * 40}, 1),
        ("a tag signed as another version is refused", {"signed_as": "v9.9.9"}, 1),
        ("a commit that is not on main is refused", {"off_main": 1}, 1),
    ):
        rc, output = verify(**args)
        check(name, rc == code, output)

    for failure in failures:
        print(f"FAILED: {failure}", file=sys.stderr)
    print(f"Release scripts: {cases - len(failures)} of {cases} cases passed.")
    return bool(failures)


if __name__ == "__main__":
    sys.exit(main())
