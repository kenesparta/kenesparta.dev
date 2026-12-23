"""Check the publishing and secret recipes with synthetic values, and that no plaintext secret can be committed."""

import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
BUILD_SECRETS = (
    "DATABASE_URL",
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "ORIGIN_SECRET",
    "ORIGIN_SECRET_PREVIOUS",
    "SOPS_AGE_KEY",
)
# Everything the build may see: the recipe's allowlist and what the shell adds.
BUILD_ALLOWED = {
    "PATH", "HOME", "CARGO_HOME", "RUSTUP_HOME", "CARGO_TARGET_DIR", "TMPDIR",
    "PWD", "OLDPWD", "SHLVL", "_",
}
STALE_DSQL = {
    "DSQL_ENDPOINT": "ambient.invalid",
    "DSQL_USER": "blog_owner",
    "DSQL_SCHEMA": "blog",
}


def stub(path: Path, body: str) -> None:
    path.write_text("#!/bin/sh\nset -eu\n" + body.strip() + "\n", encoding="utf-8")
    path.chmod(0o700)


def install_probes(work: Path, jq: str) -> Path:
    tools = work / "tools"
    tools.mkdir()
    (tools / "env").symlink_to("/usr/bin/env")
    # Capture variable names only. The Make process gets a fresh environment
    # and the tools below are the only commands on its PATH.
    stub(tools / "cargo", r"""
printf 'cargo\n' >> calls
printf '%s\n' "$@" > cargo.args
env | while IFS='=' read -r name value; do printf '%s\n' "$name"; done >> cargo.keys
""")
    # sops exec-env inherits the parent environment unless --pristine is used.
    stub(tools / "sops", """
[ "$1" = exec-env ]
shift
if [ "$1" = --pristine ]; then
    shift
    [ "$#" = 2 ]
    printf '%s\\n' "$1" > sops.file
    # sops leaves the parent environment in place when the file has no variables.
    if [ -e sops.empty ]; then exec /bin/sh -c "$2"; fi
    # The local target must use the URL even if the file also defines DSQL.
    exec /usr/bin/env -i DATABASE_URL=lint-from-file DSQL_ENDPOINT=file.invalid \
        DSQL_USER=blog_owner DSQL_SCHEMA=blog /bin/sh -c "$2"
fi
[ "$#" = 2 ]
export DATABASE_URL=lint-from-file
exec /bin/sh -c "$2"
""")
    # Only the output lookup is simulated. Neither AWS nor Terraform state is used.
    # The recipe has to pick its own cluster out of two, with the real jq.
    stub(tools / "terraform", """
[ "$2 $3 $4" = "output -json dsql_endpoints" ]
printf '%s\\n' '{"other":"wrong.invalid","blog":"lint.invalid"}'
""")
    (tools / "jq").symlink_to(jq)
    executable = work / "target/debug/ingest"
    executable.parent.mkdir(parents=True)
    stub(executable, r"""
printf 'ingest\n' >> calls
printf '%s\n' "$@" > ingest.args
if [ "${DATABASE_URL:-}" = lint-from-file ]; then echo file-url; fi > ingest.db
if [ -n "${DSQL_ENDPOINT:-}" ]; then echo dsql; fi >> ingest.db
if [ "${DATABASE_URL+x}" ]; then echo url; fi >> ingest.db
if [ "${AWS_PROFILE:-}" = lint ] && [ "${DSQL_ENDPOINT:-}" = lint.invalid ] && [ "${DSQL_USER:-}" = blog_owner ] &&
   [ "${DSQL_SCHEMA:-}" = blog ]; then echo publish-db; fi >> ingest.db
""")
    return tools


def lines(path: Path) -> list[str]:
    return path.read_text(encoding="utf-8").splitlines() if path.exists() else []


def check_build_text() -> list[str]:
    """What blog/build names, for a variable that it forwards only when the shell sets it."""
    text = (ROOT / "Makefile").read_text(encoding="utf-8")
    recipe = re.search(r"^blog/build:.*\n((?:\t.*\n)+)", text, re.MULTILINE)
    names = set(re.findall(r"\b([A-Za-z_][A-Za-z0-9_]*)=", recipe[1])) if recipe else {"no recipe"}
    extra = sorted(names - BUILD_ALLOWED)
    return [f"SEC-033 blog/build can pass to Cargo: {', '.join(extra)}"] if extra else []


def check_rotation(work: Path, make: str) -> list[str]:
    """SEC-051: a new data key, then the new recipients, without a question, up to the first failure."""
    files = ("secrets/dev.enc.env", "secrets/prod.enc.env")
    steps = [step for file in files for step in (f"rotate --in-place {file}", f"updatekeys --yes {file}")]
    findings = []
    for failing in (None, *steps):
        case = work / f"rotate-{steps.index(failing) if failing else 'all'}"
        (case / "tools").mkdir(parents=True)
        stub(case / "tools/sops", f"""printf '%s\\n' "$*" >> calls\n[ "$*" != '{failing}' ]""")
        result = subprocess.run(
            [make, "-s", "-f", str(ROOT / "Makefile"), "secrets-rotate"], cwd=case,
            env={"PATH": str(case / "tools"), "LC_ALL": "C"}, stdin=subprocess.DEVNULL, capture_output=True,
        )
        expected = steps[: steps.index(failing) + 1] if failing else steps
        if lines(case / "calls") != expected or bool(result.returncode) != bool(failing):
            findings.append(f"SEC-051 secrets-rotate is wrong when {failing or 'nothing'} fails")
    return findings


def check_recipes(work: Path, make: str, jq: str) -> list[str]:
    tools = install_probes(work, jq)
    makefile = work / "Makefile"
    shutil.copyfile(ROOT / "Makefile", makefile)
    environment = {
        **dict.fromkeys((*BUILD_SECRETS, "LINT_UNLISTED_CREDENTIAL"), "lint-only"),
        "PATH": str(tools),
        "LC_ALL": "C",
    }
    findings = set()
    cases = (
        (None, {}), ("0", {}), ("false", {}), ("true", {}), ("0 1", {}), ("1", {}),
        (None, STALE_DSQL), ("0", STALE_DSQL), ("1", STALE_DSQL),
    )
    runs = [(target, *case, False) for target in ("blog/ingest", "blog/publish") for case in cases]
    runs.append(("blog/ingest", None, STALE_DSQL, True))
    for target, prune, extra_env, empty_file in runs:
        scenario = f"PRUNE={prune or 'unset'}"
        if extra_env:
            scenario += ", inherited DSQL"
        if empty_file:
            scenario += ", empty secrets file"
        case = work / target / scenario
        case.mkdir(parents=True)
        if empty_file:
            (case / "sops.empty").touch()
        (case / "target").symlink_to(work / "target", target_is_directory=True)
        command = [
            make, "-s", "-f", str(makefile), target,
            "PUBLISH_PROFILE=lint", "PUBLISH_INFRA=unused",
        ]
        if prune is not None:
            command.append(f"PRUNE={prune}")
        result = subprocess.run(
            command, cwd=case, env={**environment, **extra_env}, capture_output=True,
        )
        calls = lines(case / "calls")
        label = f"{target} ({scenario})"
        inherited = sorted(set(lines(case / "cargo.keys")) - BUILD_ALLOWED)
        if inherited:
            findings.add(f"SEC-033 {target} passes to Cargo: {', '.join(inherited)}")
        # Refusing ambiguous selectors or unsupported flags before a write is safe.
        if result.returncode and "ingest" not in calls and (extra_env or prune not in (None, "1")):
            continue
        if result.returncode or calls != ["cargo", "ingest"]:
            findings.add(f"{label} did not build and then invoke the standalone ingest binary")
            continue
        args = lines(case / "cargo.args")
        if "build" not in args or not {"--locked", "--frozen"}.intersection(args):
            findings.add(f"SEC-001 {target} must compile ingest with a locked dependency graph")
        ingest_args = lines(case / "ingest.args")
        if [arg for arg in ingest_args if arg != "--prune"] != ["content/posts"]:
            findings.add(f"{target} must read content/posts and nothing else")
        if target == "blog/ingest" and lines(case / "sops.file") != ["secrets/dev.enc.env"]:
            findings.add("SEC-035 blog/ingest must use the dev secrets file unless ENV says otherwise")
        actual = "--prune" in ingest_args
        if actual != (prune == "1"):
            findings.add(f"SEC-034 {label} {'added' if actual else 'omitted'} --prune")
        databases = set(lines(case / "ingest.db"))
        if empty_file:
            if databases:
                findings.add("SEC-035 blog/ingest falls back to an inherited database when its file is empty")
            continue
        if target == "blog/ingest" and databases != {"url", "file-url"}:
            findings.add("SEC-035 blog/ingest must select the database URL from its SOPS file")
        if target == "blog/publish" and databases != {"dsql", "publish-db"}:
            findings.add(
                "SEC-035 blog/publish must select the configured blog cluster and owner "
                "with DATABASE_URL unset"
            )
    return sorted(findings)


def check_secret_files() -> list[str]:
    """SEC-052: plaintext stays out of the repository, and the encrypted files stay in it."""
    def git(*args: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(["git", *args], cwd=ROOT, capture_output=True, text=True)

    findings = []
    for path in (
        ".env", ".env.local", "apps/backend/.env", "secrets/prod.env", "secrets/prod.env.bak",
        "secrets/dev.dec.env", "secrets/keys.txt", "keys.txt", "deploy.pem", "deploy.key",
        "prod.env", "apps/backend/prod.env", ".envrc",
    ):
        if git("check-ignore", "-q", "--no-index", path).returncode:
            findings.append(f"SEC-052 .gitignore would let {path} be committed")
    # NUL-separated: git quotes other names, and one with a space would be split.
    tracked = [path for path in git("ls-files", "-z", "secrets").stdout.split("\0") if path]
    if not tracked:
        findings.append("SEC-052 no encrypted file is tracked under secrets/")
    for path in tracked:
        if not (ROOT / path).is_file():
            findings.append(f"SEC-052 {path} is tracked but cannot be read")
        for number, line in enumerate(lines(ROOT / path), 1):
            name, separator, value = line.partition("=")
            # sops encrypts comments, and leaves an empty value or comment as it is.
            harmless = line in ("", "#") or line.startswith("#ENC[") or (separator and not value)
            if not harmless and not name.startswith("sops_") and not value.startswith("ENC["):
                # Without a separator the whole line may be the secret.
                what = name[:40] if separator and not name.startswith("#") else f"line {number}"
                findings.append(f"SEC-052 {path} holds {what} in plaintext")
    return findings


def main() -> int:
    make = shutil.which("make")
    jq = shutil.which("jq")
    if not make or not jq:
        sys.exit("security lint requires GNU Make and jq")
    with tempfile.TemporaryDirectory(prefix="blog-security-") as directory:
        work = Path(directory)
        findings = check_recipes(work, make, jq) + check_build_text() + check_rotation(work, make) + check_secret_files()
    for finding in findings:
        print(finding, file=sys.stderr)
    if findings:
        return 1
    print("Publishing and secret file checks passed.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
