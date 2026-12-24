# Security ledger

A running record of every security-relevant change to this repository and of
the findings that are still open. It exists so that a decision taken under
pressure ("why does `blog/publish` build before it opens the tunnel?") is never
lost, and so that the next audit starts from what the last one found rather than
from zero.

To report a vulnerability in the site itself, email `kenesparta@pm.me`.

## Conventions

- Every entry has a stable id, `SEC-NNN`, assigned once and never reused.
  Reference it from code comments, commit messages and the other docs
  (`CLAUDE.md`, `README.md`, the `Makefile`).
- Severity is the impact if exploited, not the effort to fix: **High** = credential
  or production compromise, **Medium** = meaningful hardening gap with a realistic
  path, **Low** = defence in depth / hygiene.
- Status is one of **Fixed** (with the date), **Pending** (decided, not yet
  applied — say what is blocking), **Open** (found, not yet decided), **Accepted**
  (deliberately not fixed — say why).
- An entry records: the finding, the change (files), how it was verified, and
  follow-ups. Add one whenever you touch secrets handling, the Makefile
  `blog/*`/`secrets*` targets, the workflows, CI trust (action pins, tokens),
  response headers, or bump a dependency because of an advisory.

## Entries

### SEC-001 — Production DB credentials were exposed to the whole build graph

**Severity:** High · **Status:** Fixed 2026-08-23 · **Where:** `Makefile`

**Finding.** `make blog/publish` ran
`sops exec-env secrets/prod.enc.env 'cargo run … --bin ingest …'`. `cargo run`
compiles before it runs, so every `build.rs` and every proc-macro of the ~370
crates in the dependency graph executed with the production `DATABASE_URL` in
its environment — and it did so while the SSH tunnel had production Postgres
reachable on `127.0.0.1:5433`. That is precisely the payload a malicious crate
harvests: a single compromised transitive dependency would have turned into a
production database compromise. `make blog/ingest` had the same shape with the
dev credentials. (The 54 build scripts in the current lockfile were read during
the audit and are benign; the fix removes the exposure regardless of that.)

**Change.**
- New target `blog/build` compiles the ingest binary with **no secret in its
  environment**: `env -u DATABASE_URL cargo build --locked -p backend
  --no-default-features --features ingest --bin ingest`. `env -u` also strips a
  `DATABASE_URL` inherited from the shell profile (one is exported there), so
  the build sees none at all. `--locked` makes the build fail instead of
  silently rewriting `Cargo.lock`, so the binary links only what the committed
  lockfile pins.
- `blog/ingest` and `blog/publish` now depend on `blog/build` and execute the
  built binary (`$(INGEST_BIN)`, `target/debug/ingest`, honouring
  `CARGO_TARGET_DIR`) under `sops exec-env`. For `blog/publish` this also means
  the tunnel is opened **after** the build, only for the seconds the ingest runs.
- `CLAUDE.md` and `README.md` document the invariant so it is not folded back
  into a `cargo run`.

**Verification.** `make -n blog/ingest` / `make -n blog/publish` show the build
step ahead of `sops exec-env` and no `cargo` invocation inside it;
`make blog/build` compiles with `DATABASE_URL` absent from the environment
(checked with the same `env -u` wrapper); `make blog/ingest` runs through sops to
the binary and fails only at the database connection when the dev Postgres is
down (`PoolTimedOut`).

**Follow-ups.** None required. If the ingest ever needs a release build, change
`INGEST_BIN` and add `--release` to `blog/build` — keep the build/run split.

### SEC-002 — Leftover GitHub Actions secrets `SOPS_AGE_KEY` and `AWS_ROLE_ARN`

**Severity:** High · **Status:** Fixed 2026-08-23 · **Where:** GitHub →
Settings → Secrets and variables → Actions

**Finding.** The repository still stores two Actions secrets from the retired
ECR/Terraform pipeline: `AWS_ROLE_ARN` (OIDC role, present since `19cfd66`,
2025-10-28) and `SOPS_AGE_KEY` (referenced from `e0ef34d`, 2026-07-24). Neither
has been referenced by any workflow since `c9b205c` (2026-07-27, "publish images
to GHCR instead of ECR"); the pipeline of the time authenticated with the
repo's own `GITHUB_TOKEN` only. `SOPS_AGE_KEY` is the **age private key** — it
decrypts `secrets/prod.enc.env`, i.e. the production `DATABASE_URL`. Stored but
unused, it is pure attack surface: anyone able to push a workflow file (a stolen
token with `workflow` scope, a compromised action in a workflow that references
it) can exfiltrate it. `AWS_ROLE_ARN` is not secret in itself, but it points at
an IAM role whose trust policy may still accept this repository's OIDC tokens.

**Change.** Both secrets deleted on 2026-08-23 with
`gh secret delete SOPS_AGE_KEY` / `gh secret delete AWS_ROLE_ARN`
(`-R kenesparta/kenesparta.dev`). The repository now has **no** Actions
secrets; the workflow needs none (`GITHUB_TOKEN` only). `README.md` ("Required
Secrets") states that these two must not be re-created — the age private key
belongs only in `~/.config/sops/age/keys.txt`.

**Verification.** `gh secret list -R kenesparta/kenesparta.dev` prints nothing;
`grep -rn 'SOPS_AGE_KEY\|AWS_ROLE_ARN' .github/` matches nothing.

**Follow-ups.**
- ~~Confirm in AWS that the `github_actions_deploy` IAM role and the GitHub OIDC
  provider from the deleted `tf/` were actually destroyed (no AWS session was
  available during the audit).~~ Done 2026-08-23: the role was **not** destroyed —
  it was migrated into personal-infra's state and kept for `typst-resume`, still
  trusting this repository. Restricting its trust policy is **SEC-013**.
- Optional, cheap: rotate the age key (`age-keygen`, replace the recipient in
  `.sops.yaml`, `make secrets-rotate`). The key was stored in GitHub for about a
  month and used by CI for three days, all under the owner's control, so this is
  belt-and-braces rather than a response to a known exposure.
- *2026-10-28:* images publish to private ECR again (personal-infra spec
  AD-15), so the repository has one Actions secret, `AWS_ECR_PUSH_ROLE_ARN` —
  the ARN of the OIDC push role (see SEC-013's note), an identifier rather than
  a credential. "No Actions secrets" above was true until then. `SOPS_AGE_KEY`
  and `AWS_ROLE_ARN` stay deleted and must not be re-created; the Verification
  grep still matches nothing.

### SEC-007 — Yanked and unsound crates shipped because `cargo audit` only warned

**Severity:** Medium · **Status:** Fixed 2026-08-23 · **Where:** `Cargo.lock`,
`.github/workflows/audit.yml`

**Finding.** The release binary compiled `spin 0.9.8`, a **yanked** version
(via `multer` → `axum`), and `event-listener 5.4.1`, flagged **unsound**
(RUSTSEC-2026-0221, via `async-lock` → `reactive_graph` → `leptos`). CI's
`cargo audit` reported both on every run and still exited 0: yanked/unsound
are warnings by default, and nothing denied them. The workflow's comments also
referred to a `.cargo/audit.toml` that does not exist.

**Change.**
- `cargo update -p spin -p event-listener`: `spin 0.9.8 → 0.9.9`
  (published 2026-07-13 by `zesterer`, spin's long-time maintainer) and
  `event-listener 5.4.1 → 5.4.2` (2026-07-27, `zeenix`, smol-rs), which also
  dropped `concurrent-queue`. Targeted on purpose — a blanket `cargo update`
  would have moved 82 crates at once; Dependabot (SEC-003) now does that
  incrementally under review.
- `audit.yml` runs `cargo audit --deny yanked --deny unsound`. `unmaintained`
  deliberately stays a warning: the two today (`paste`, `proc-macro-error2`)
  arrive through leptos and cannot be fixed here. Ignores, if ever needed, go in
  `.cargo/audit.toml` with a reason and a SEC entry; the flags are not loosened.

**Verification.** Both new versions' lockfile checksums match the crates.io
index. `cargo audit --deny yanked --deny unsound` exits 0 with only the two
unmaintained warnings; `cargo check --locked` passes for `ssr` and for
`hydrate` on `wasm32-unknown-unknown`; the 4 unit tests pass; `make blog/build`
(`--locked`) still builds.

**Follow-ups.** `paste` and `proc-macro-error2` disappear when leptos drops
them — watch the leptos 0.8.x changelog. Consider `cargo deny` (`sources`,
`bans`, licences) as the lockfile policy this audit enforced by hand.

### SEC-003 — Actions pinned to mutable tags, with `packages: write` and auto-deploy behind them

**Severity:** Medium · **Status:** Fixed 2026-08-23 · **Where:**
`.github/workflows/*.yml`, `.github/dependabot.yml`, repository settings

**Finding.** All six Actions were referenced by major tag (`@v4`, `@v7`, `@v2`,
`@v3`, `@v6`). A tag is a pointer whoever controls the action's repository can
move — the 2025 `tj-actions/changed-files` compromise did exactly that. Here the
`publish-image` workflow runs with `packages: write`, and the host redeploys
whatever `:latest` becomes within 10 minutes, so a moved tag was a direct path
to production. The repository allowed any action (`allowed_actions: all`) and
did not require SHA pinning; `audit.yml` and `publish-image.yml` also disagreed
on `actions/checkout` (v4 vs v7).

**Change.**
- Every `uses:` is a full commit SHA with the release as a trailing comment:
  `actions/checkout@3d3c42e5…` (v7.0.1, both workflows),
  `taiki-e/install-action@288e7469…` (v2.86.1 — deliberately a week-old
  release rather than the one cut the same day),
  `docker/login-action@c94ce9fb…` (v3.7.0),
  `docker/setup-buildx-action@8d2750c6…` (v3.12.0),
  `docker/build-push-action@10e90e36…` (v6.19.2). Each SHA was resolved from
  the tag through the GitHub API and checked to be a commit object.
- Repository settings (Actions → General): **Require actions to be pinned to
  a full-length commit SHA** = on (`sha_pinning_required: true`), and
  **Allow select actions** = GitHub-owned + verified creators +
  `docker/*`, `taiki-e/install-action@*`. Both fail closed: a workflow that
  regresses to a tag, or pulls an action outside that list, does not run.
- `.github/dependabot.yml`: weekly, grouped updates for `github-actions`
  (bumps SHA and comment together), `cargo` (one PR for minor/patch,
  `wasm-bindgen` excluded because it is pinned to the cargo-leptos CLI), `npm`
  (`apps/backend/end2end`) and `docker`. Dependabot security updates enabled
  (alerts already were). `audit.yml` runs on every Dependabot PR.

**Verification.** Push of the pinned workflows triggered `audit.yml`
(run 32653534901): success, all steps green. After the settings change a
`workflow_dispatch` run (32653595115) succeeded under
`sha_pinning_required` + the allow-list. Dependabot reports 0 open alerts; the
13 in its history are all *fixed* and belong to npm lockfiles that no longer
exist (`site/`, `web/`, the pre-pnpm `package-lock.json`).

**Follow-ups.** Dependabot PRs need a human review, not an auto-merge: a
bumped SHA is only as trustworthy as the release behind it. When a
`publish-image` change needs a new action, add it to the allow-list pattern
before tagging, or the release will fail closed.

### SEC-005 — Raw database errors were rendered to visitors

**Severity:** Medium · **Status:** Fixed 2026-08-23 · **Where:**
`apps/backend/src/app/api.rs`, `app/pages/blog/{blog_post,blog_list}.rs`

**Finding.** A repository failure surfaced as
`RepositoryError::Infrastructure(sqlx_err.to_string())`, travelled through
`ServerFnError::new(error)` and was rendered on the page
(`"Error loading post: " {e.to_string()}`) and in the server-function JSON —
Postgres/SQLx wording ("error returned from database: relation … does not
exist", pool timeouts) shown to any visitor.

**Change.** The server functions map every use-case failure to one constant,
`service unavailable`; the full error keeps going to the server log
(`tracing::error!`) and nowhere else. The two pages render a generic message
and no longer interpolate the error at all — belt and braces should a future
server function leak again. The blog list error branch now also sets HTTP 500
(it returned 200 before), matching the post page.

**Verification.** `api.rs` regression tests drive the real server functions
against a repository that fails with Postgres-flavoured text, inside a reactive
owner carrying the DI container: the client-visible message must contain
`service unavailable` and must not contain the database wording. Reverting the
`map_err` makes the test fail ("database detail leaked"), so the test does
catch the bug it guards against.

**Follow-ups.** None. If a new server function is added, route its errors
through the same constant.

### SEC-004 — No security response headers anywhere in the chain

**Severity:** Medium · **Status:** Fixed 2026-08-23 · **Where:**
`apps/backend/src/security.rs` (new), `http.rs`, `app.rs`, the e2e suite

**Finding.** Verified live: `https://kenesparta.dev/` answered with only
`content-type` and `vary`. The app set nothing, Caddy only gates on
`X-Origin-Verify`, and the blog CloudFront distribution has no
response-headers policy — no HSTS, no `nosniff`, no CSP, no referrer or
framing policy, end to end.

**Change.** The app owns its markup, so it sets the headers
(`src/security.rs`, mounted in `http::build_app` outside the redirect/rewrite
middlewares so their responses are covered too):

- On every response: `Strict-Transport-Security` (belt-and-braces — `.dev` is
  browser-preloaded), `X-Content-Type-Options: nosniff`,
  `X-Frame-Options: DENY`, `Referrer-Policy: strict-origin-when-cross-origin`,
  `Permissions-Policy` (camera, microphone, geolocation, payment all off) and
  `Cross-Origin-Opener-Policy: same-origin`.
- A **Content-Security-Policy, enforced**, per request. Leptos hydrates via an
  inline `<script type="module">`, so the leptos `nonce` feature (ssr-only) has
  `leptos_axum` generate a nonce per render; `shell()` builds the policy around
  it (`security::provide_csp`) and `<HydrationScripts>` stamps it on the
  script — Async-mode resource-serialization scripts get it too. The policy:
  `script-src 'self' 'nonce-…' 'wasm-unsafe-eval'` (no `unsafe-inline`
  anywhere), fonts/images from the CDN, `connect-src 'self'` (plus the
  cargo-leptos reload websocket, only under `LEPTOS_WATCH`),
  `frame-ancestors 'none'`, `object-src 'none'`, `base-uri`/`form-action`
  `'self'`. Responses that are not rendered pages — assets, 308 redirects, the
  crawler endpoints — get `default-src 'none'; frame-ancestors 'none'`.
- `main.rs`'s router moved to `http::build_app` so tests can drive the real
  app without a socket; `composition::wire(pool)` split out of `compose` so
  they can build the container over a lazy pool.

**Verification.** Enforced, not report-only, on the strength of: unit tests on
the policy string; router tests (`tower::ServiceExt::oneshot` over the real
app) asserting the nonce in the header equals the nonce on the hydration
script, fresh per request, on `/` and on the 404 page, with the fallback
policy on redirects and crawler endpoints; and a Playwright chromium suite
against the running server + dev DB — hydration on `/`, `/blog` and a
published post page with **zero** CSP violations or page errors, wasm loading
under `'wasm-unsafe-eval'`, client-side routing and the server-function fetch
working under the policy (18/18, three consecutive runs). The post-page tests
self-skip when the database has no published post, so they do not depend on
this machine's drafts.

**Follow-ups.** After the next deploy, click through the live site once with
the browser console open — the only environmental difference from the verified
setup is CloudFront/Caddy in front. If leptos ever adds a second inline-script
mechanism, the nonce covers it only if the framework stamps it; the e2e suite
would catch that as a violation.

*2026-12-24:* SEC-057 replaces the page policy above. Pages carry no script, so
the policy has no script source and no nonce. The other headers and the fallback
policy still apply.

### SEC-006 — Mutable trust anchors in the Docker builds

**Severity:** Medium · **Status:** Fixed 2026-08-23 · **Where:** `Dockerfile`, `Dockerfile.dev`

**Finding.** Both stages pulled by tag (`rust:1.98-bookworm`, distroless `cc-debian12`) — tags any
registry compromise can move — and the cargo-leptos installer was `curl | sh` with no verification.

**Change.** Both `FROM`s carry tag **and** digest (Dependabot's docker ecosystem bumps them
together); `Dockerfile.dev` now uses the same digest-pinned base as the production builder. The
installer is downloaded to a file, verified against its pinned sha256
(`d12461e2…b796ee`, v0.2.46), and only then run — the script itself embeds a sha256 per platform
tarball, so the pin extends the chain of custody to the cargo-leptos binary. Bumping cargo-leptos
now means re-pinning this hash alongside the wasm-bindgen version (the comment says so in place).

**Verification.** A probe image built from the exact `FROM @digest` + installer instructions:
digest pull, `sha256sum -c`, install and `cargo leptos --version` all succeed; the distroless
digest pulls. (Build log in the entry's commit message context; the instructions are byte-identical
to the Dockerfile's.)

### SEC-008 — Release tags were unprotected and unsigned

**Severity:** Low · **Status:** Fixed 2026-08-23 · **Where:** GitHub ruleset, repo-local git config

**Finding.** Pushing any `v*` tag deploys to production within ~10 minutes, yet any write-scoped
credential could create one, and the existing tags were lightweight (unsigned) — the only
unauthenticated link in an otherwise 100 %-signed history.

**Change.** GitHub ruleset `protect-release-tags` (id 21245040, active): creating, moving or
deleting `refs/tags/v*` is restricted to repository admins. Locally, `tag.gpgSign = true` in this
repo's git config, so `git tag vX.Y.Z -m vX.Y.Z` produces a signed annotated tag (the `-m` is now
required); CLAUDE.md and the workflow header document the new one-liner.

**Verification.** Ruleset readback shows `enforcement=active`, admin bypass
(`current_user_can_bypass: always` — the owner's release flow keeps working); `git config
tag.gpgSign` → true. The signing itself rides the same key every commit already uses.

### SEC-009 — Dev containers published ports on every interface

**Severity:** Low · **Status:** Fixed 2026-08-23 · **Where:** `docker-compose.dev.yml`, `docker-compose.yml`

**Finding.** `"5432:5432"` (Postgres, `blog`/`blog`), `"3000:3000"`, `"3001:3001"` bind 0.0.0.0 —
on a laptop that means the coffee-shop LAN can reach the dev database with known credentials.

**Change.** Every published port is now `127.0.0.1:`-prefixed, including the root compose's
smoke-test port. That file's healthcheck was also removed: distroless has no curl and no shell, so
it had reported "unhealthy" since the day it was written (health in production is
CloudFront/Caddy's concern).

**Verification.** `docker compose config` validates both files; `docker ps` on the dev database
shows `127.0.0.1:5432->5432/tcp`.

### SEC-010 — Build context included `secrets/` and `.claude/`

**Severity:** Low · **Status:** Fixed 2026-08-23 · **Where:** `.dockerignore`

**Finding.** `COPY . .` shipped `secrets/` (encrypted — but a decrypted `*.dec*` left behind by
tooling would ride along into a builder layer) and the ~2 200-file `.claude/` directory into every
build context.

**Change.** Both excluded. The runtime stage never copied them, so this is exposure trimming for
the builder stage plus faster context uploads.

### SEC-011 — Publish tunnel: control socket in /tmp, TOFU host keys

**Severity:** Low · **Status:** Fixed 2026-08-23 · **Where:** `Makefile` (`blog/publish`)

**Finding.** The ssh ControlMaster socket lived at a fixed path in world-writable `/tmp`: any
local process could pre-create it, ssh would then silently disable multiplexing, and the EXIT trap
could no longer close the tunnel — leaving production Postgres forwarded on `127.0.0.1:5433` after
`make` returned. Both ssh invocations also used `StrictHostKeyChecking=accept-new` (trust on first
use).

**Change.** The socket moved to `~/.ssh/kdev-pg-tunnel.sock` (0700 directory), with a stale-socket
`rm -f` after the initial `-O exit`. Host key checking is `yes`: the origin's ed25519 key is
already in `known_hosts`, so nothing ever TOFUs again — if the host is ever rebuilt, update
`known_hosts` deliberately (personal-infra owns the host key).

**Verification.** `ssh-keygen -F origin.kenesparta.dev` confirms the pinned key; `make -n
blog/publish` shows socket path, `rm -f`, and `StrictHostKeyChecking=yes` on both invocations.

### SEC-012 — Public server function accepted an unbounded limit

**Severity:** Low · **Status:** Fixed 2026-08-23 · **Where:** `apps/backend/src/app/api.rs`

**Finding.** `get_published_posts(limit)` is a public endpoint and handed the client's `limit`
straight to `LIMIT $1` — `i32::MAX` returned the whole table (harmless today, unbounded by
contract).

**Change.** The client value is folded into `[1, 100]` at the boundary. The complete listings
(sitemap, feed, llms.txt) call the use case directly server-side and are unaffected.

**Verification.** A probe repository asserts any limit it receives is within `[1, 100]`; the test
feeds `i32::MAX`, `101`, `0`, `-5`, `i32::MIN` and `None` through the real server function.
Reverting the clamp makes it fail ("unclamped client limit reached the repository: 2147483647").

### SEC-013 — The migrated OIDC deploy role still trusted this repository

**Severity:** Medium · **Status:** Fixed 2026-08-31 (applied in `../personal-infra` as
`58c0c95`, confirmed live in AWS) · **Where:** AWS IAM role `github-actions-ecr-ecs-deploy`,
fixed via `../personal-infra` (`terraform/iam.tf`, spec AD-5)

**Finding.** Chasing SEC-002's follow-up with a live AWS session: the old pipeline's IAM role was
never destroyed. Its state was migrated verbatim into personal-infra (AD-9, addresses preserved)
and the role deliberately survives Phase 7 because `typst-resume` publishes the CV through it —
its only remaining permission is write/delete on the `cdn.kenesparta.dev` S3 bucket. But its
trust policy still accepted `repo:kenesparta/kenesparta.dev:ref:refs/heads/main` and
`:ref:refs/tags/*`. This repository's CI needed no AWS access then (see the 2026-10-28 note), so
the entries were pure leftover: any workflow added here — or a compromised action running inside
one (the SEC-003 scenario) — could assume the role over OIDC and overwrite or delete the
published CV and the blog's static assets. The GitHub OIDC *provider* remains in the account,
correctly: two roles legitimately federate through it (`typst-resume` → CDN bucket,
`cnayp-discord-bot` → its legal-pages bucket), and neither trusts this repository.

**Change.** In `../personal-infra` (all infra changes are made there): the two `kenesparta.dev`
`sub` entries removed from the role's trust policy, leaving `typst-resume` alone; spec
`03-decisions.md` AD-5 amended to record the scoping so it is not re-added. Nothing to change in
this repository — no workflow has referenced the role since SEC-002 deleted `AWS_ROLE_ARN`.

**Verification.** Before: enumerating all roles whose trust policy names
`token.actions.githubusercontent.com` found exactly the two above, with this repository present
only on `github-actions-ecr-ecs-deploy`. Plan reviewed: the only diff is the two removed `sub`
lines. After: confirmed against live AWS on 2026-08-31 (the SSO
administrator profile of the old account, closed in November 2026).
`aws iam get-role --role-name github-actions-ecr-ecs-deploy` returns a trust policy whose `sub`
list is exactly `repo:kenesparta/typst-resume:ref:refs/heads/main` and
`…:ref:refs/tags/*` — the two `kenesparta.dev` entries are gone. The Before sweep was re-run over
**every** role in the account: still exactly two federate through GitHub OIDC
(`github-actions-ecr-ecs-deploy` → typst-resume, `github-actions-cnayp-bot-site` →
cnayp-discord-bot), and no role's trust policy names `kenesparta.dev` at all. The Terraform code
behind it landed as `58c0c95` in personal-infra, so state and reality agree.

**Follow-ups.**
- ~~Run `make apply` in `../personal-infra` (the saved `tf.plan`), then flip this entry to
  Fixed.~~ Done — applied and verified against live AWS on 2026-08-31 (see Verification).
- Still open, and **not this repository's to fix** — carried here only because this audit found
  it. The same live sweep confirmed the asymmetry below is real: `github-actions-cnayp-bot-site`
  carries **both** subject spellings, while `github-actions-ecr-ecs-deploy` carries only the
  plain one. GitHub has begun issuing **immutable** OIDC subject claims
  (`repo:kenesparta@8525741/<repo>@<id>:…` — see the `cnayp-bot` role's comment in `iam.tf`,
  which lists both spellings because the plain-name form was already being denied for that
  repo). `typst-resume`'s trust lists only the plain spelling; if its claims switch, the CV
  publish starts failing with an opaque `Not authorized to perform
  sts:AssumeRoleWithWebIdentity`. Adding the id-form spellings for `typst-resume` mirrors the
  scoping commit `8f19d8e` in personal-infra.
- *2026-10-28 (personal-infra spec AD-15):* this repository's CI has AWS access again, through a
  role of its own. `publish-image.yml` assumes `github-actions-ecr-push-kenespartadev` over OIDC,
  trusted only from `refs/tags/v*` of this repository and allowed to push to the `kenespartadev`
  ECR repository and nothing else; its ARN is the repository secret `AWS_ECR_PUSH_ROLE_ARN`. The
  finding stays fixed: this repository still has **no** trust on `github-actions-ecr-ecs-deploy`,
  which remains `typst-resume`-only. The Verification sweep's "exactly two" and "no role names
  `kenesparta.dev`" are as of 2026-08-31; a re-run now should also find the per-image push roles,
  with this repository named on its own one only. The subject-spelling hazard above applies to
  the new role too — a plain-spelling-only trust would fail every release opaquely if GitHub
  switches this repository's claims to the immutable form.

### SEC-014 — A yanked transitive turned the weekly audit red; pins drifted for a week

**Severity:** Low · **Status:** Fixed 2026-08-31 · **Where:** `Cargo.lock`, `Cargo.toml`,
`Dockerfile`, `Dockerfile.dev`, `.github/workflows/*.yml`

**Finding.** The scheduled `audit.yml` run of 2026-08-31 (33393110703) **failed**: `chacha20
0.10.1` had been yanked upstream and sat in the graph via `rand 0.10.2` ← `sqlx-postgres 0.9.0`.
No vulnerability — a yank, caught exactly as SEC-007 intended when it turned `--deny yanked` on;
this is the control firing, not a gap. Alongside it, a week of unattended drift: the
`rust:1.98-bookworm` digest had moved (the tag was rebuilt 2026-08-25 over a newer
`buildpack-deps:bookworm`, so the pin was holding the build on an older Debian package set), the
five pinned Actions were behind, and all five Dependabot PRs (#1–#5) were closed unmerged on
2026-08-31 in favour of one reviewed manual pass — the SEC-007 precedent.

**Change.** All applied by hand and verified together:
- **Yanked crate:** `cargo update -p chacha20` → 0.10.2 (0.10.0 and 0.10.1 are both yanked; 0.10.2
  is the only clean 0.10.x). One package, no other movement.
- **Cargo group** (what Dependabot #3 had batched): `tokio 1.52.3 → 1.53.1`,
  `async-trait 0.1.89 → 0.1.92`, `serde_json 1.0.150 → 1.0.151`, `thiserror 2.0.18 → 2.0.20`,
  `uuid 1.23.5 → 1.26.0`. `async-trait` and `thiserror-impl` bring `syn 3.0.4` (proc-macro only).
- **`toml 0.8 → 1`** (Dependabot #4). The crate has exactly one caller,
  `toml::from_str` in `bin/ingest.rs`; `from_str` is unchanged in 1.x. This also **de-duplicated**
  the lockfile — 0.8 and 1.1 were both present — dropping `toml_edit`, `toml_write`,
  `toml_datetime 0.6`, `serde_spanned 0.6` and `winnow 0.7`. Net: 375 → 371 crates.
- **Docker base** (Dependabot #5): the `rust:1.98-bookworm` digest `e70e2eec…` → `82150a52…` in
  **both** `Dockerfile` and `Dockerfile.dev`, keeping them identical as SEC-006 requires. The
  distroless `cc-debian12` digest was re-checked against the live tag and is **unchanged**, so it
  stays. cargo-leptos stays at **0.2.46** deliberately — see the follow-up.
- **Action pins** (Dependabot #2), each SHA resolved from its release tag through the GitHub API
  and confirmed to be a commit object, SHA and `# vX.Y.Z` comment moved together:
  `docker/login-action` v3.7.0 → **v4.6.0**, `docker/setup-buildx-action` v3.12.0 → **v4.3.0**,
  `docker/build-push-action` v6.19.2 → **v7.3.0**, `taiki-e/install-action` v2.86.1 → **v2.86.7**.
  `actions/checkout` was already at the current v7.0.1. The three Docker majors are all the same
  upstream change — Node 24 runtime, ESM, and removal of deprecated inputs/envs; the workflow was
  read against those removals and uses none of them (`setup-buildx` is invoked with no inputs at
  all, and neither `DOCKER_BUILD_NO_SUMMARY` nor `DOCKER_BUILD_EXPORT_RETENTION_DAYS` appears),
  so the majors are inert here. `install-action` is v2.86.7 (2026-08-24), not the current v2.87.2
  (2026-08-30): SEC-003 deliberately takes a week-old release of this action rather than a fresh
  cut, and that rule is kept.

**Verification.** `cargo audit --deny yanked --deny unsound` exits **0** (previously 1), leaving
only the two known `unmaintained` warnings that arrive through leptos. `cargo check --locked`
passes for `ssr` and for `hydrate` on `wasm32-unknown-unknown`; **10/10** unit tests pass,
including the SEC-004, SEC-005 and SEC-012 regression tests; `make blog/build` (`--locked`,
`DATABASE_URL` stripped) links the new `toml`. Because the ingest connects to Postgres *before* it
parses, compiling proves nothing about parsing — so `toml 1.1.4` was run against the real
`content/posts/*.md` frontmatter in isolation, confirming the inline comment after
`status = "draft"`, the `default_author` fallback, the tags array and `deny_unknown_fields` all
still behave. The lockfile delta was diffed package-by-package against its baseline: every
addition and removal above is accounted for and nothing else moved. Both new image digests were
re-resolved from their live tags; the new rust index is the official `rust-lang/docker-rust`
build of 2026-08-25 and carries a `linux/amd64` manifest.

**Follow-ups.**
- The **Docker image was not built** as part of this change — the local Docker daemon was down —
  and the Playwright e2e suite was not run for the same reason (it needs the dev database). Both
  are exercised by the next `v*` tag; the first release after this commit is worth watching rather
  than assuming, since it is the first to run the three Docker action majors.
- **cargo-leptos stays on 0.2.46** (0.3.7 is current) as a deliberate security decision, not
  neglect. 0.2.x carries `wasm-bindgen-cli-support` as a compiled-in Cargo dependency, so the
  pinned installer sha256 covers the whole chain down to the bindgen binary. 0.3.x dropped that
  dependency: it reads the wasm-bindgen version out of `Cargo.lock` and **downloads the matching
  CLI tarball from GitHub releases at build time** (`src/ext/exe.rs:618`, `:677`), which would put
  an unverified binary back inside the Docker builder — precisely what SEC-006 closed. Revisit
  only with a way to pin that download; the payoff would be dropping the manual
  `wasm-bindgen = "=0.2.104"` coupling.
- `paste` and `proc-macro-error2` remain `unmaintained` warnings via leptos (SEC-007), unchanged.
- *2026-12-24:* the build no longer uses cargo-leptos (SEC-057), so its pin and the reason to hold
  it at 0.2.46 no longer apply.

### SEC-015 — TypeScript 7 stopped including `@types/node` implicitly; the week's pins reviewed

**Severity:** Low · **Status:** Fixed 2026-09-13 · **Where:** `Cargo.lock`,
`apps/backend/end2end/{package.json,pnpm-lock.yaml,tsconfig.json}`, `.github/workflows/audit.yml`

**Finding.** The week's three Dependabot PRs (#6 actions, #7 npm, #8 cargo), reviewed as SEC-003
requires — a bumped pin is only as trustworthy as the release behind it — and applied as one manual
pass on `main` with the PRs closed by the commits, the SEC-014 precedent. Two of the three are
routine. The npm one crosses **two TypeScript majors** (5.9.3 → 7.0.2, the native compiler) and
**six `@types/node` majors** (20 → 26), and TypeScript 6.0 changed the default of `types` from
"every package under `node_modules/@types`" to `[]`. The e2e `tsconfig.json` relied on the old
default: under 7.0.2, `tsc --noEmit` fails with three `TS2591: Cannot find name 'process'` in
`playwright.config.ts`. Nothing in CI runs `tsc` — Playwright compiles the specs with its own
pipeline — so merged as-is the bump would have degraded silently into editor errors and left the
suite's only static check broken without anyone noticing.

**Change.**
- **Cargo group (#8):** `serde`/`serde_core`/`serde_derive` 1.0.228 → 1.0.229 (`serde_derive`
  moves to `syn 3`; 3.0.4 was already in the lock via `async-trait`/`thiserror-impl` since SEC-014,
  so no new crate), `toml` 1.1.4 → 1.1.5 (a `DeValue::make_owned` fix; the only caller is
  `toml::from_str` in `bin/ingest.rs`), `tower-http` 0.7.0 → 0.7.1. Every 0.7.1 change lives in a
  module this app does not use — `fs` (`ServeDir` now propagates I/O errors instead of answering
  404; `leptos_axum`'s own `ServeDir` is tower-http **0.6.11**, untouched), `decompression`,
  `request-id`, `set-header` — while this crate is used for `CompressionLayer` and `TraceLayer`
  only, so the bump is inert. Side effect in the lock: `errno 0.3.14` and `winapi-util 0.1.11`
  re-resolved `windows-sys` 0.52.0 → 0.61.2; both versions stay in the graph, both are Windows-only
  and absent from the linux/amd64 image and the macOS builds. 371 → 371 crates.
- **npm group (#7):** `typescript` 5.9.3 → 7.0.2 and `@types/node` 20.19.43 → 26.4.1 (the major of
  the Node that runs the suite, 26.8.2 here), pulling `undici-types` 8.3.0 and the twenty
  `@typescript/typescript-<os>-<arch>` optional platform binaries TS 7 ships as. Plus the fix:
  `"types": ["node"]` in `tsconfig.json`, with a comment saying why. The rest of that config survives
  7.0 — `target: es2016` (only ES5 went), `module: commonjs` (only amd/umd/system/none went),
  `esModuleInterop: true` (`false` is now an error), `strict`, `skipLibCheck`.
- **Actions group (#6):** `taiki-e/install-action` v2.86.7 → **v2.87.5** in `audit.yml`, SHA and
  comment together. Released 2026-09-04 — nine days old, so the SEC-003 week-old rule holds;
  v2.87.6 … v2.87.12 (2026-09-05 … 09-12) exist and were skipped for that reason. Between the two
  pins the changelog is `@latest` manifest updates plus support for one new tool (`kache`, 2.87.0);
  `cargo-audit@latest` did not move, so the job installs the same cargo-audit as before.

**Verification.**
- Pin: `5bf6ce01…` is the commit object tag `v2.87.5` points at (`Release 2.87.5`, Taiki Endo, an
  ancestor of the action's `main`; unsigned, as every release commit of that action is,
  `b6ff5808…` included). `audit.yml` ran on the PR with the new pin (run 34166118815) and passed —
  the pin was exercised end to end, not just resolved.
- Cargo: 8/8 lockfile checksums — the five bumped crates plus `syn 3.0.4`, `windows-sys 0.61.2`,
  `http-range-header 0.4.2` — match the crates.io sparse index, and the publishers are the crates'
  owners (`dtolnay` for serde and syn, `epage` for toml, `seanmonstar` for tower-http, `kennykerr`
  for windows-sys); serde 1.0.229 dates from 2026-07-18, tower-http 0.7.1 from 2026-08-31, toml
  1.1.5 from 2026-09-02. `cargo check --locked` passes for `ssr` and for `hydrate` on
  `wasm32-unknown-unknown`; **13/13** unit tests pass (10 backend, 3 bc-blog); `make blog/build`
  (`--locked`, `DATABASE_URL` stripped) links; `cargo audit --deny yanked --deny unsound` exits 0
  with the two known `unmaintained` warnings. Cargo's four `future-incompat` warnings are all
  `proc-macro-error2 2.0.1`, the same leptos transitive SEC-007 tracks at the same version — not
  new. The PR's own audit run (34166139973) was green as well.
- npm: **27/27** `sha512` integrity values in the new lockfile match `registry.npmjs.org`.
  `@playwright/test`, `playwright`, `playwright-core` and `undici-types` carry npm provenance
  attestations; `typescript`, its platform packages and `@types/node` do not (neither did 5.9.3).
  Dependabot's "new releaser" note: 7.0.2 was pushed by `microsoft1es` (`npmjs@microsoft.com`),
  5.9.3 by `typescript-bot`, 7.0.1-rc by `typescript-deploys` — all three sit in the package's
  maintainer list, TS 7 is built and released from `microsoft/typescript-go`, and 7.0.2 has been
  `latest` since 2026-07-08. With the fix `tsc --noEmit` exits 0 under 7.0.2 (1 without it);
  `playwright test --list` still enumerates 54 tests in 3 files.
- Not run: the Playwright suite itself, for the reason SEC-014 gives — the local Docker daemon was
  down, so no dev database. The bump cannot change its behaviour: Playwright never loads the
  `typescript` package, and `@types/node` is declarations only.

**Follow-ups.**
- Dependabot proposes this action weekly and each bump has to clear the week-old rule by hand:
  v2.87.12 is the current tip and becomes eligible on 2026-09-19.
- `@types/node` 26.5.1 was already `latest` at review time (Dependabot had resolved a week earlier)
  and will come next week. Keep it on the major of the Node that runs the suite.
- The e2e `tsconfig.json` is still the full `tsc --init` scaffold with every option commented out;
  TS 7 tolerates it, but it could shrink to the seven options it actually sets. Cosmetic.

### SEC-016 — `rustls` TLS 1.3 advisory kept the audit red for 16 days; the week's pins reviewed

**Severity:** Low · **Status:** Fixed 2026-09-30 · **Where:** `Cargo.lock`,
`apps/backend/end2end/pnpm-lock.yaml`, `.github/workflows/{audit,publish-image}.yml`

**Finding.** `cargo audit` has failed on every run since the evening of 2026-09-14 — four
Dependabot PR runs and the scheduled `main` runs of 09-21 (35597087367) and 09-28 (36424986386) —
on **RUSTSEC-2026-0285** (CVSS 5.3): `rustls` 0.23.13 … 0.23.44 accepted a plaintext TLS 1.3
handshake message placed in the same record after a key-changing one (e.g. `EncryptedExtensions`
behind `ServerHello`), against RFC 8446 §5.1. The transcript stays authenticated, so a
network-position attacker cannot alter or complete a handshake with it; a peer just gets to skip
encryption for those messages without the connection being torn down. The lock had `rustls
0.23.41`, reached only through sqlx's `tls-rustls-aws-lc-rs` — the Postgres client, in the server
and the ingest CLI. **Not reachable in practice:** personal-infra's `postgres:18` sets no `ssl`
option (image default `ssl = off`, no certificate — `postgres_settings` in its
`group_vars/all.yml`), and the `DATABASE_URL` its `env.j2` renders carries no `sslmode`, so sqlx's
default `prefer` gets `N` to its `SSLRequest` and continues in plaintext on the internal `web`
network; `rustls` never runs a handshake. The dev database is the same (`show ssl` → `off`). Hence
Low, and fixed by upgrading rather than by an ignore in `.cargo/audit.toml`. The red scheduled
runs went unaddressed for two weeks; it surfaced through the failing Dependabot PRs.
Those three PRs (#10 npm, #12 actions, #13 cargo) were reviewed as SEC-003 requires and applied as
one manual pass on `main`, the SEC-014 / SEC-015 precedent.

**Change.**
- **Advisory:** `cargo update -p rustls` → `rustls` 0.23.41 → **0.23.45**. It requires
  `aws-lc-rs ^1.18` and `rustls-webpki ^0.103.14`, so `aws-lc-rs` 1.17.1 → 1.18.1, `aws-lc-sys`
  0.42.0 → 0.45.0 (its `^0.45` requirement) and `rustls-webpki` 0.103.13 → 0.103.15 move with it —
  forced, nothing else. 371 → 371 crates.
- **Cargo group (#13):** `toml` 1.1.5 → 1.1.6 (parser/display allocation work; the only caller is
  `toml::from_str` in `bin/ingest.rs`), `thiserror`/`thiserror-impl` 2.0.20 → 2.0.21 (a parsing fix
  for generic unit variants in `#[error]` strings; the 1.0.69 copy leptos pulls is untouched),
  `uuid` 1.26.0 → 1.26.1 (v7 counter placement, a `Timestamp` → `SystemTime` overflow panic). This
  code calls only `Uuid::new_v4` and `Uuid::parse_str`, so the uuid fixes are inert here.
- **npm group (#10):** `@playwright/test` / `playwright` / `playwright-core` 1.62.1 → 1.63.0 and
  `@types/node` 26.4.1 → 26.5.1 (still the Node 26 major that runs the suite), with `undici-types`
  8.3.0 → 8.9.0. Playwright 1.63 no longer lists `fsevents` as an optional dependency, so the lock
  loses it: 27 → 26 packages. Lockfile only; `package.json` ranges already allowed both.
- **Actions group (#12)**, SHA and `# vX.Y.Z` comment together:
  `taiki-e/install-action` v2.87.5 → **v2.87.15** in `audit.yml`; `docker/setup-buildx-action`
  v4.3.0 → **v4.4.1** and `docker/build-push-action` v7.3.0 → **v7.4.0** in `publish-image.yml`.
  install-action v2.87.15 was released 2026-09-18, twelve days old, so the SEC-003 week-old rule
  holds. The PR's pin is taken as is rather than re-resolved to v2.87.19 (2026-09-23, the newest
  release a week old today): the rule sets a minimum age, not a newest-eligible target. Every
  changelog line from v2.87.6 through v2.87.15 is an `Update <tool>@latest` manifest bump, and
  `cargo-audit@latest` is not among them. The Docker minors add a BuildKit image pre-pull before
  builder creation (skipped for explicit endpoints in 4.4.1), use official Buildx releases for the
  cloud driver, and in build-push v7.4.0 **stop workflow-command injection through metadata log
  output**. They remove no input or env var, and the workflow passes `setup-buildx` no inputs.

**Verification.**
- Pins: each SHA was resolved from its tag through the GitHub API, is a commit object and equals
  the PR's: `4076c08d…` is `Release 2.87.15` (Taiki Endo, an ancestor of the action's `main`;
  unsigned, like every release commit of that action); `f87e5991…` and `c3c9e263…` are
  GitHub-verified signed merge commits, identical to each Docker repo's `master` HEAD. The PR's
  own audit run could not exercise the install-action pin (it was red for the reason above); the
  push of this change runs `audit.yml` with it.
- Cargo: the group delta was diffed against PR #13 and is **identical** line for line. All 8
  bumped checksums in the lock match the crates.io sparse index, and none of the versions is
  yanked. Each was published by that crate's own maintainer: `ctz` (rustls, 2026-09-14), `cpu`
  (rustls-webpki, 08-21), `justsmth` (aws-lc-rs and aws-lc-sys, 09-01), `epage` (toml, 09-10),
  `KodrAus` (uuid, 09-10), `dtolnay` (thiserror, 09-23). `cargo audit --deny yanked --deny unsound`
  exits **0**, down from 1, with only the two known `unmaintained` warnings. `cargo check --locked`
  passes for `ssr` and for `hydrate` on `wasm32-unknown-unknown`. **13/13** unit tests pass
  (10 backend, 3 bc-blog), and `make blog/build` links.
- **Docker image built** this time (the daemon was up, unlike SEC-014/015): the production
  `Dockerfile` compiled `aws-lc-sys` 0.45.0, `aws-lc-rs` 1.18.1, `rustls` 0.23.45 and
  `rustls-webpki` 0.103.15 in the `rust:1.98-bookworm` builder with no new system packages, and
  finished both the `release` and `wasm-release` profiles. That was a native arm64 build, not the
  CI's linux/amd64, and the image was deleted afterwards.
- Runtime: `make blog/ingest` against the dev database ran the migrations over the new sqlx/TLS
  stack and parsed the real `content/posts/*.md` frontmatter with `toml` 1.1.6 (1 upserted). That
  image then ran on the dev network against the same database: migrations applied, `/` and `/blog`
  answered 200.
- npm: **26/26** `sha512` integrity values in the new lock match `registry.npmjs.org`. The three
  Playwright packages and `undici-types` carry npm provenance attestations (published from GitHub
  Actions); `@types/node` does not, as before. `pnpm install --frozen-lockfile` is clean,
  `tsc --noEmit` exits 0, and `playwright test --list` enumerates 54 tests in 3 files. **The suite
  itself ran for the first time since SEC-014**, Playwright 1.63.0 on Chromium against the
  image above: **16 passed, 2 skipped**. The two skips are the post-page tests, which skip by
  design when the database has no published post (the dev DB holds one draft). Firefox and
  WebKit were not run; their browsers are not installed locally.

**Follow-ups.**
- A new advisory looked exactly like "Dependabot PRs are failing CI" for two weeks. Check the
  weekly scheduled `audit.yml` result as part of the Monday Dependabot pass. GitHub sends
  scheduled-workflow failure notifications only to whoever last edited the cron line.
- sqlx will attempt TLS the day the Postgres server offers it, with no client change. If
  personal-infra ever enables `ssl` on the shared Postgres, set `sslmode=verify-full` in the
  rendered `DATABASE_URL` rather than relying on `prefer`, which accepts an unauthenticated TLS
  downgrade to plaintext.
- `@types/node` 26.6.3 is current. Dependabot resolved #10 on 2026-09-14 and did not refresh it, so
  the 26.6 line comes next week.

### SEC-017 — The home page discloses the running release tag and commit

**Severity:** Low · **Status:** Accepted 2026-09-30 · **Where:** `.github/workflows/publish-image.yml`,
`Dockerfile`, `apps/backend/src/app/{constants.rs,pages/home.rs}`

**Finding.** The home page now ends in a footer naming the release and commit it was built from
(`v0.5.3 · build 17b2c7e`), at the owner's request. On a closed-source service that is
fingerprinting help: it maps the live site to a known version. Here it discloses almost nothing
new. The repository is public, every release is a public signed tag, and the image already
carries `org.opencontainers.image.source`. The one new fact is *which* release is live, i.e.
whether a fix has rolled out yet. That window is the host's 10-minute poll (personal-infra
AD-5), and the site has no login, admin surface or write path to aim at. Accepted on that basis.
Revisit if the repository ever goes private.

**Change.**
- `publish-image.yml` passes `APP_VERSION=${{ github.ref_name }}` and `APP_BUILD=${{ github.sha }}`
  as `build-args` of `docker/build-push-action`. No new action, permission, token or secret.
- `Dockerfile` declares both as `ARG` just above the compile `RUN`, which sees them as environment
  variables. They are not interpolated into its command text. `.git/` stays out of the build
  context (SEC-010); the build args are how the build learns the tag and commit.
- `app/constants.rs` reads them with `option_env!` at compile time into `APP_VERSION` (falling back
  to `"dev"`) and `APP_BUILD` (`None`). Unset and empty both count as absent. `pages/home.rs` renders
  them as one text node in `<footer class="home__footer">`, shortening the commit to seven
  characters. Nothing is read at runtime.

**Why the new inputs cannot inject anything.** `github.ref_name` can only be a tag the `on:` filter
`v[0-9]+.[0-9]+.[0-9]+` admits (digits and dots; in Actions filter patterns `+` repeats the
preceding character and `.` is literal). Only repository admins can create `v*` tags (SEC-008).
`github.sha` is 40 hex characters. Both reach the action as `with:` inputs, never through a
`run:` shell. Inside the build they are plain environment variables of a `RUN` that does not
mention them. In the page they are a compile-time `&'static str`, which Leptos escapes as text.

**Verification.**
- The production `Dockerfile` was built locally with `--build-arg APP_VERSION=v0.0.0
  --build-arg APP_BUILD=<HEAD>` (native arm64, not CI's linux/amd64) and run against the dev
  database. The SSR HTML of `/` carries `<footer class="home__footer">v0.0.0 · build 17b2c7e</footer>`.
  `/about` and `/blog` have no footer.
- Both values, the version and the full 40-character commit, are present in the image's
  `kenespartadev.wasm`, so the hydrate build saw the same build args as the server build.
- Hydration: `/` hydrates with no console error or warning. Navigating from `/about` to `/` by its
  link made **zero** document requests, so `HomePage` was rendered by the wasm alone, and it
  rendered the identical footer.
- Tests: 12/12 backend unit tests, including two new `release_stamp` tests (full commit
  shortened to seven characters; no commit → version only). The Chromium e2e suite passed 19 with
  2 skipped against that image. The 19 include three new tests: the stamp is on `/` in either
  its `dev` or its `vX.Y.Z · build <7 hex>` form, and absent from `/about` and `/blog`. The two
  skips are the post-page tests, as in SEC-016. `cargo fmt --check`, the `hydrate` wasm check and
  `tsc --noEmit` are clean. Clippy's one warning (`result_large_err`, `seo.rs:246`) predates this
  change.
- Workflow side, verified on the first release to use it, **v0.5.4** (2026-09-30, tag on
  `3ebfac7`). Publish run 36765713015 passed `--build-arg APP_VERSION=v0.5.4 --build-arg
  APP_BUILD=3ebfac75…` to `docker buildx build` and pushed `:v0.5.4` and `:latest` as
  `sha256:9ee5609c…d242a`. At 19:40:58Z, eight minutes after the push (the host's poll), the live
  `https://kenesparta.dev/` served `<footer class="home__footer">v0.5.4 · build 3ebfac7</footer>`.
  Live `/about` and `/blog` carry no footer.

**Follow-ups.** None. The unstamped path (local `cargo leptos watch`, `Dockerfile.dev`, a
`docker build` without args) renders `dev`. The constants treat unset and empty build args alike,
so it does not matter which one Docker produces for an `ARG` given no value.

### SEC-018 — The e2e suite moved from npm/pnpm to PyPI/uv, hardened on arrival

**Severity:** Low · **Status:** Fixed 2026-10-03 · **Where:** `apps/backend/end2end/`,
`apps/backend/Cargo.toml`, `.github/dependabot.yml`

**Finding.** Not a vulnerability. It is a change of trust boundary, recorded because a lockfile and
its Dependabot ecosystem are CI trust (SEC-003). At the owner's request the Playwright suite is
now Python (`pytest-playwright`, sync API) managed by uv. Its dependencies come from PyPI instead
of the npm registry, and the Node toolchain (pnpm, TypeScript, `@types/node`) leaves the
repository. Nothing in it reaches the image: `.dockerignore` already excludes
`apps/backend/end2end/` (SEC-010). Python packaging has two install-time risks the npm lock did not
cover by default: an sdist runs its build backend (arbitrary code) when installed, and a resolver
happily takes a release uploaded minutes ago. Both are closed in `pyproject.toml`, at the owner's
request to pin and harden the Python dependencies.

**Change.**
- Removed `package.json`, `pnpm-lock.yaml`, `tsconfig.json`, `playwright.config.ts` and the three
  `*.spec.ts`. Added `pyproject.toml`, `.python-version` (3.14), `uv.lock`, `tests/conftest.py`
  and three `test_*.py` modules. It is a 1:1 port: 21 tests, the same selectors and the same
  assertions, including the SEC-004 CSP/hydration checks and the open-redirect guard.
- **Exact pins.** `playwright==1.63.0`, `pytest==9.1.1`, `pytest-playwright==0.9.0`. The 16
  transitive packages are pinned in `uv.lock` with the sha256 of every file, and uv verifies those
  hashes on every install. `requires-python = "==3.14.*"`: minor pin, patch floating, because
  Python patch releases are security fixes (the `rust-toolchain.toml` convention).
- **`--locked` everywhere.** `end2end-cmd = "uv run --locked pytest"`, and every documented
  command uses it. A lockfile that no longer matches `pyproject.toml` fails the run instead of
  being re-resolved, the posture of `cargo build --locked` and `pnpm install --frozen-lockfile`.
- **Wheels only** (`[tool.uv] no-build = true`). uv will not build an sdist, so no third-party
  `setup.py` or build backend ever runs on a developer machine (the SEC-001 concern, for Python).
  It costs nothing: 17 of the 19 packages ship a pure-Python wheel, and `greenlet` and
  `playwright` ship cp314 wheels for macOS arm64, Linux x86_64/aarch64 and Windows.
- **7-day cooldown** (`[tool.uv] exclude-newer = "7 days"`). The resolver ignores any release
  younger than a week, the window in which compromised uploads are usually caught and yanked. It
  is the SEC-003 "week-old release" rule enforced by the tool rather than by review. uv records it
  as a span (`exclude-newer-span = "P7D"`), not a date, so `--locked` keeps passing as time moves.
  It applied at once: `charset-normalizer` 3.5.2 (uploaded 2026-09-30) was held back to 3.5.1.
- `end2end-dir` → `apps/backend/end2end`. cargo-leptos changes into the workspace root before
  spawning `end2end-cmd`, so the old `end2end` resolved to a directory that has not existed since
  the 2026-07-12 workspace migration. `cargo leptos end-to-end` could not have run either suite.
- Dependabot: the `npm` entry became `uv`, with the same directory and weekly grouped schedule,
  plus `cooldown: default-days: 7` so it never proposes a release the lock would reject. No
  Dependabot PR was open.
- The open-redirect tests send absolute URLs on purpose. Resolved against `base_url`,
  `//evil.com/` is protocol-relative, and the probe would go to evil.com instead of the app.

**Verification.**
- Lockfile: 19 third-party packages, all from `https://pypi.org/simple`, none yanked. All
  **115/115** file hashes in `uv.lock` equal the sha256 PyPI's JSON API reports for that file.
  The newest upload in the lock is `idna` 3.20 (2026-09-17). An OSV batch query and `uv audit
  --locked` (experimental in uv 0.12.22) both report no vulnerabilities and no adverse status.
- Wheels only: a probe project with this `pyproject.toml` plus the sdist-only `sgmllib3k==1.0.0`
  fails to resolve ("building from source is disabled"). The same probe with `no-build = false`
  builds and installs the sdist, so the setting is what blocks it.
- `uv lock --locked` and `uv sync --locked` pass on the committed lock. `.github/dependabot.yml`
  validates against the schemastore Dependabot schema (`check-jsonschema`), `cooldown` included.
- `playwright` 1.63.0 is the same Playwright release the npm suite ran (SEC-016), so the cached
  Chromium build 1243 was reused and no browser was downloaded.
- `cargo leptos end-to-end` under the dev secrets built the app, started the server and ran
  `uv run --locked pytest` on the hardened lock: **19 passed, 2 skipped**, identical to the npm
  suite's last result (SEC-017). The skips are the post-page tests, because the dev database has
  no published post. Port 3000 was released afterwards. Chromium only; Firefox and WebKit are not
  installed locally, as before. `ruff check` and `ruff format --check` are clean (run once
  through `uvx`, not a dependency).

**Follow-ups.**
- **Weaker provenance than npm had.** The npm Playwright packages carried npm provenance
  attestations (SEC-016). On PyPI, `playwright` 1.63.0 and `pytest-playwright` 0.9.0 publish
  none (the integrity API returns 404); `pytest` 9.1.1 has one from `pytest-dev/pytest`
  `deploy.yml`. Hash pinning still guarantees every machine installs the same bytes, but nothing
  ties those bytes to Microsoft's build. Re-check when either project adopts Trusted Publishing.
- **No scheduled audit for the Python lock yet** (done in SEC-020). `audit.yml` audits only `Cargo.lock`. A
  `uv audit --locked` job would mirror it, but it needs a uv install in CI (a new third-party
  action to SHA-pin under SEC-003) and `uv audit` is still experimental. Until then, run it by
  hand in the Monday Dependabot pass.
- cargo-leptos 0.2.46 orphans the server it started when `end2end-cmd` fails to spawn. That
  happened once here. The stale `target/debug/backend` kept :3000, and the next run's server
  died with `AddrInUse` while its tests ran against the orphan. If a run logs `AddrInUse`, kill
  the leftover process before trusting the result.
- Review the first `uv` Dependabot PR as SEC-003 requires. It is the first time this lockfile
  changes outside a reviewed pass.

### SEC-019 — Dependabot proposed an install-action release younger than the week-old rule

**Severity:** Low · **Status:** Fixed 2026-10-04 · **Where:** `.github/workflows/audit.yml`,
`.github/dependabot.yml`

**Finding.** Dependabot PR #14 moved `taiki-e/install-action` in `audit.yml` from v2.87.15 to
v2.87.22, released 2026-09-29: five days old at review, so it fails the SEC-003 week-old rule for
this action. The release itself is clean (below). The gap is that the rule lived only in review:
the `github-actions` entry had no cooldown, so Dependabot always proposed the newest cut and the
rule had to be re-applied by hand each time (SEC-015's follow-up already said so). PR #14 was
opened by the SEC-018 push changing `dependabot.yml`, not by the Monday schedule.

**Change.**
- PR #14 retargeted to **v2.87.21** (`4cef1412…`, released 2026-09-26, eight days old) and
  squash-merged, SHA and `# v2.87.21` comment together. For this job the two releases are the same:
  everything between them is other tools' `@latest` manifests.
- `.github/dependabot.yml`: the `github-actions` entry gets `cooldown: default-days: 7`, the same
  window as the `uv` entry (SEC-018). Dependabot now proposes only releases at least a week old,
  for all five pinned actions, so the rule is enforced where the PRs come from. The cooldown
  applies to version updates only; a Dependabot security update still arrives at once.

**Verification.**
- v2.87.21: the tag resolves through the GitHub API to commit `4cef1412…` (a commit object),
  `Release 2.87.21` by Taiki Endo, an ancestor of the action's `main`. It is unsigned, like every
  release commit of this action (SEC-016). From the old pin to it: 47 commits, all by `taiki-e`,
  touching only `CHANGELOG.md` and files under `manifests/`; `cargo-audit`'s manifest is not among
  them, so the job installs the same cargo-audit as before.
- v2.87.22, rejected for age only: its tag resolves to `83ac0ad6…`, the PR's SHA, and its 13
  further commits are likewise changelog and manifests. It turns a week old on 2026-10-06.
- The PR's `cargo-audit` job ran green with the v2.87.21 pin, and `.github/dependabot.yml`
  validates against the schemastore Dependabot schema with both cooldowns.

**Follow-ups.** None. The `cargo` and `docker` entries keep no cooldown: the week-old rule was
only ever stated for actions, and crate bumps get the lockfile review of SEC-014 … SEC-016.

### SEC-020 — The Python lock had no scheduled audit

**Severity:** Low · **Status:** Fixed 2026-10-07 · **Where:** `.github/workflows/audit.yml`

**Finding.** SEC-018's follow-up: `audit.yml` audited only `Cargo.lock`. A new advisory against a
package in `apps/backend/end2end/uv.lock` would surface only if someone ran `uv audit` by hand. The
SEC-016 lesson applies: an advisory nobody is told about stays open for weeks.

**Change.**
- `audit.yml` gets a `uv-audit` job next to `cargo-audit`, on the same triggers: the weekly
  schedule, `workflow_dispatch`, and pushes/PRs touching the workflow, Cargo files or (new path
  filters) `apps/backend/end2end/{pyproject.toml,uv.lock}`. Dependabot's `uv` PRs are therefore
  audited before review, as the cargo ones are.
- uv comes from the **same pinned `taiki-e/install-action`** (`4cef1412…`, v2.87.21), so no new
  action is trusted and the repository's allowed-actions setting is unchanged. It verifies the uv
  binary against the sha256 in its own bundled `manifests/uv.json`. The tool version is explicit,
  `uv@0.12.19` (released 2026-09-25, past the week-old rule): `uv audit` is experimental, and an
  unpinned tool could change its exit codes under the job. Dependabot cannot bump a `tool:` input,
  so it moves by hand.
- The step runs `uv audit --frozen`: it audits `uv.lock` exactly as committed, the way
  `cargo audit` reads `Cargo.lock`. `--locked` would also check the lock against `pyproject.toml`,
  but it needs a Python 3.14 interpreter (tested: it refuses to run without one), which uv would
  download onto the runner. `uv run --locked` enforces lock freshness locally instead.

**Verification.**
- uv 0.12.19 (the exact version the job installs) was run in a stripped environment standing in
  for the runner: no `.venv`, no Python 3.14 on `PATH`, Python downloads disabled. On the real lock
  `uv audit --frozen` exits **0** ("no known vulnerabilities … in 19 packages"); on a probe project
  locking `urllib3==1.26.4` it lists 22 advisories and exits **1**. So the job fails when it
  should, and it needs no interpreter. Under the same conditions `uv audit --locked` and
  `uv lock --check` exit 2 asking for Python 3.14.
- 0.12.19 reads the committed lock (`revision = 5`, written by uv 0.12.22). The two `uv audit`
  fixes in 0.12.20 … 0.12.22 (`--no-default-groups`, the offline error message) do not apply to
  this project.
- The workflow validates against the schemastore GitHub-workflow schema, and `actionlint` reports
  nothing.

**Follow-ups.**
- **No yanked-release check.** `cargo-audit` runs `--deny yanked` (SEC-007); `uv audit` has no
  equivalent. Its "adverse project statuses" are PEP 792 project-level states (quarantined,
  archived, deprecated), not yanked releases. A probe locking the yanked `requests==2.32.0` got
  only a `uv lock` warning. The exact pins make this more likely to matter: PEP 592 lets an `==` pin
  keep resolving to a yanked release. Until uv reports yanks, check them in the Monday pass (PyPI's
  JSON API, as SEC-018 did).
- When bumping `uv@0.12.19`, re-run the vulnerable-lock probe first: the job's value rests on the
  exit code.
- While building the job, `actionlint` was run once through `uvx --from actionlint-py`, which
  built that package from its sdist locally. That is the build-time code execution SEC-018 forbids
  inside the project. It did not touch the repository or CI. Run one-off tools wheel-only
  (`uvx --no-build …`). `actionlint-py` publishes no wheel (`--no-build` refuses it), so use
  actionlint's own release binary for that check instead.

### SEC-021 — Four `rustls` advisories landed hours after the week's PRs went green; the pins reviewed

**Severity:** Low · **Status:** Fixed 2026-10-15 · **Where:** `Cargo.lock`, `Dockerfile`,
`Dockerfile.dev`, `.github/workflows/audit.yml`

**Finding.** On 2026-10-14 RustSec published four advisories against `rustls` 0.23.45, all
patched in 0.23.46 (released by `ctz` at 09:54Z that day):
- **RUSTSEC-2026-0346** (CVSS 4.0): the derived `Debug` of `Tls12ClientSessionValue` /
  `Tls13ClientSessionValue` printed the TLS 1.2 master secret or the TLS 1.3 resumption PSK. It
  leaks only through a custom `ClientSessionStore` that formats those values.
- **-0347** (2.3): a client's application data buffered before an ECH rejection went to the outer,
  `public_name` server.
- **-0348** (3.7): with the non-default `brotli` feature, a five-byte header could make certificate
  decompression allocate 1 GiB before authentication.
- **-0349** (3.7): an unauthenticated ServerHello pinned later ClientHellos for that name to a
  classical X25519 share, a silent downgrade from X25519MLKEM768.

`cargo audit` on `main` exits 1. The week's three Dependabot PRs (#15 docker, #16 actions,
#17 cargo) had all run `audit.yml` green at 07:03Z, before the fix and the advisories existed, so
nothing on the PRs showed it; the first red would have been the scheduled run of 2026-10-19.
**Not reachable**, for SEC-016's reason: `rustls` arrives only through sqlx's
`tls-rustls-aws-lc-rs`, and neither the production nor the dev Postgres offers TLS, so no
handshake ever runs. Independently of that, this graph enables only the `aws-lc-rs`, `std` and
`tls12` features (no `brotli`), and the app configures no ECH and no custom session store. Hence
Low, fixed by upgrading rather than by an ignore. The three PRs were reviewed as SEC-003 requires
and applied as one pass on a release branch, the SEC-014 … SEC-016 precedent.

**Change.**
- **Advisories:** `cargo update -p rustls` → 0.23.45 → **0.23.46**. One package: its
  `aws-lc-rs` and `rustls-webpki` requirements are already met by the lock.
- **Cargo group (#17):** `tokio` 1.53.1 → 1.53.3, `serde_json` 1.0.151 → 1.0.154, `toml` 1.1.6 →
  1.1.8 (with `serde_spanned` 1.1.2, `toml_datetime` 1.1.2, `toml_parser` 1.1.5, `toml_writer`
  1.1.3), `uuid` 1.26.1 → 1.28.0. **The PR's description did not match its lockfile:** it
  announces tokio 1.53.2 and serde_json 1.0.152, while its `Cargo.lock` carries 1.53.3
  (2026-10-13) and 1.0.154 (2026-10-11). Dependabot chose its targets, then let `cargo update` lock
  the newest. What was reviewed is what is locked. The changes that touch this code:
  - `toml` 1.1.7 rejects duplicate keys when deserializing into a `Table`, and 1.1.8 always
    encodes keys when serializing. The only caller is `toml::from_str` into a typed struct in
    `bin/ingest.rs`.
  - `uuid` 1.27 makes `parse_str` accept a case-insensitive `urn:uuid:` prefix, and `find_by_id`
    (`persistence/blog_postgres.rs`) parses a client-supplied id with it. A URN spelling of an
    existing id now finds that post instead of "not found": the same row the bare id returns,
    still bound as a parameter. 1.28 only adds optional serde adapters.
  - `tokio` 1.53.2 and 1.53.3 move waker drops outside locks and deprecate `AsyncFd::new` and its
    siblings, which this code does not call.
  - `serde_json`'s three patches fix number edge cases (`-0` under `arbitrary_precision`,
    comparison with `f32::INFINITY`), the reported position of invalid UTF-8, and
    `preserve_order` under `no_std`.

  Side effect: the group update alone re-points `errno` and `winapi-util` from `windows-sys`
  0.61.2 to 0.52.0, the reverse of SEC-015's flip. Local cargo 1.99 does the same, so it is not a
  Dependabot artefact. The `rustls` update then re-pointed both back, so the final lock moves
  exactly the nine packages above and nothing else (371 → 371 crates). Both edges are
  Windows-only and absent from the linux, wasm32 and macOS graphs.
- **Docker base (#15):** `rust:1.99-bookworm` `59037199…` → **`114c7a44…`** in both Dockerfiles,
  kept identical as SEC-006 requires. That index was built on 2026-10-06 from
  `rust-lang/docker-rust` `079baa4c` (Rust 1.99.0) over a newer `buildpack-deps:bookworm`. The tag
  moved again hours before this review (`e12566d5…`, built 2026-10-15 for Rust 1.99.1, docker-rust
  `1b9592f0`). The PR's digest is taken as is, as SEC-016 did with its action pin: a reviewed pin,
  not the newest one. Dependabot proposes the 1.99.1 rebuild next. The distroless `cc-debian12`
  digest was re-checked against its live tag and is unchanged.
- **Actions (#16):** `taiki-e/install-action` v2.87.21 → **v2.87.26** in both `audit.yml` jobs,
  SHA and `# vX.Y.Z` comment together. Released 2026-10-06, nine days old: the SEC-019 cooldown
  worked, and the pin needed no retargeting by hand.

**Verification.**
- Action pin: tag `v2.87.26` resolves through the GitHub API to commit `f7e5d7c9…` (a commit
  object), `Release 2.87.26` by Taiki Endo, an ancestor of the action's `main` (32 ahead, 0
  behind). It is unsigned, like every release commit of this action. The 62 commits from the old
  pin, by `taiki-e` and `dependabot[bot]`, touch only `CHANGELOG.md`, `manifests/*.json`, the
  action's own CI workflows and its manifest generator (`tools/codegen`). No runtime file
  (`action.yml`, `main.sh`) changed, and neither did `cargo-audit.json`. `uv.json` did, so it was
  diffed between the two pins: the `0.12.19` entry the uv job installs is identical, and only
  `0.12.20` … `0.12.23`, `0.12` and `latest` moved. Both jobs therefore install the same binaries
  as before. PR #16's own audit run (38525817612) was green with the new pin.
- Image digest: `114c7a44…` resolves in Docker Hub to an OCI index with a `linux/amd64` manifest,
  annotated with docker-rust revision `079baa4c…` and base `buildpack-deps:bookworm`.
- Cargo: the lock after the local group update was byte-identical to PR #17's. All **9/9**
  bumped checksums in the final lock match the crates.io sparse index, and none of the versions
  is yanked. Each was published by that crate's own maintainer: `ctz` (rustls, 10-14),
  `Darksonn` (tokio, 10-13), `dtolnay` (serde_json, 10-11), `epage` (the toml crates, 10-08 and
  10-09), `KodrAus` (uuid, 10-10). `cargo audit --deny yanked --deny unsound` exits **0**, down
  from 1, with only the two known `unmaintained` warnings. `cargo check --locked` passes for `ssr`
  and for `hydrate` on `wasm32-unknown-unknown`. **15/15** unit tests pass (12 backend, 3
  bc-blog), and `cargo fmt --check` is clean. `make blog/build` links, and `make blog/ingest`
  against the dev database ran the migrations and parsed the real `content/posts/*.md`
  frontmatter with `toml` 1.1.8 (1 upserted).
- `cargo leptos end-to-end` under the dev secrets built the app, served it against the dev
  database and ran the Chromium suite: **19 passed, 2 skipped**, the SEC-017/018 result. The skips
  are the post-page tests, by design, because the dev database holds no published post.
- **Not run: the Docker image build.** The daemon was up, but pulling the new `114c7a44…` base
  stalled at 22 MB of its ~480 MB of layers and was abandoned. The build itself is unchanged apart
  from the `FROM` digest, and the release's publish run is the first to build on it; check that
  run before trusting the rollout.
- Python side of the Monday pass: no `uv` Dependabot PR this week. `uv audit --frozen` reports
  nothing in 19 packages, and none of the 19 locked releases is yanked on PyPI (JSON API, the
  SEC-020 follow-up). The scheduled `audit.yml` run of 2026-10-12 (38262910171) was green.

**Follow-ups.**
- **The base image does not supply the compiler.** `rust-toolchain.toml` names the channel
  `1.99`, and the image's preinstalled toolchain is named `1.99.0`. So during
  `cargo leptos build`, rustup in the builder syncs the `1.99` channel and downloads a toolchain of
  its own (v0.5.6, run 37229869568: "syncing channel updates for 1.99-x86_64-unknown-linux-gnu",
  7 components). The digest pins the Debian packages, the linker, rustup and the cargo-leptos
  install, but not the compiler: the next release compiles with whatever 1.99.x is current, which
  is 1.99.1 from today, although this change pins a 1.99.0 image. That follows the repository's
  patch-floating convention (SEC-018 cites it), and rustup checks the download against the sha256s
  in the channel manifest from `static.rust-lang.org`, the same anchor the official image's own
  install trusts. So it is recorded here rather than opened as a finding. If the compiler should
  be pinned as well, set an exact `channel = "1.99.1"` and move it together with the image tag.
  1.99.1 fixes three regressions and no advisory. One of them is an x86_64 miscompilation of
  `bool` returns across FFI.
- When reviewing a Dependabot cargo PR, read the versions from its `Cargo.lock` diff, not from its
  title or body (#17 above).

### SEC-022 — The emSign distrust, a `ctutils` timing fix and fifteen `zstd` advisories turned both audit jobs red

**Severity:** Low · **Status:** Fixed 2026-10-26 · **Where:** `Cargo.toml`, `Cargo.lock`,
`.github/workflows/audit.yml`, `apps/backend/end2end/pyproject.toml`, `apps/backend/end2end/uv.lock`

**Finding.** The scheduled `audit.yml` run of 2026-10-26 (40321211895) failed in **both** jobs:
- `cargo-audit`: **RUSTSEC-2026-0381** (`webpki-roots` 1.0.9 still bundles `emSign ECC Root CA -
  G3`) and **-0382** (`rustls-webpki` 0.103.15 may accept paths through the distrusted emSign
  intermediates, whose private keys are now public), both in the advisory database since
  2026-10-20; and **-0385** (`ctutils` 0.4.2: `Choice` mask generation could compile to a branch
  on the secret, and `u128` comparisons branched on 32-bit targets), since 2026-10-23.
- `uv-audit`: **GHSA-6q48-6c7w-9gw2** / PYSEC-2026-4320, the same emSign compromise in `certifi`
  2026.7.22.

At 13:45Z the same day RustSec assigned a batch of advisories against the `zstd` stack, so the
`cargo-audit` runs of Dependabot's #21 (cargo) and #22 (uv), opened that evening, reported 7
vulnerabilities and 10 denied warnings: the three above, plus RUSTSEC-2026-0391 (`zstd` 0.13.3),
-0398 and -0403 (`zstd-safe` 7.2.4), -0410 (`zstd-sys` 2.0.16, a wasm allocator shim), and eight
`unsound` against `zstd-safe` (-0395 … -0406: use-after-free, double free and out-of-bounds reads
in `try_clone`, dictionaries, `Seekable`, `train_from_buffer`). Their fixes are semver-major
(`zstd` 0.14.3, `zstd-safe` 8.2.0). None of the open PRs touched these crates: the red came from
`main`, and #22's `uv-audit` was green only because it happens to remove `certifi` (below). For
six days nothing showed the first two advisories, because nothing triggered the workflow between
weekly runs. That is the SEC-016 lesson again, at a weekly cadence.

**Not reachable**, each for its own reason, hence Low and fixed by upgrading or removing rather
than by an ignore:
- `rustls-webpki`, `webpki-roots`: SEC-016's reason. They arrive only through sqlx's
  `tls-rustls-aws-lc-rs`, and neither Postgres offers TLS, so no certificate path is ever built.
- `ctutils`: through `digest` → `hmac`/`hkdf`/`md-5`/`sha2` in `sqlx-postgres`, i.e. the password
  exchange with Postgres over the internal `web` network. Timing it needs code already running
  on the instance.
- `zstd`: `tower-http`'s `compression-full` compiled in a zstd *encoder*, but production never
  negotiates it. CloudFront forwards only gzip and br to the origin: against `kenesparta.dev`,
  `Accept-Encoding: zstd` comes back uncompressed and a browser's `gzip, deflate, br, zstd` gets
  `br`. No decompression feature is enabled.
- `certifi`: test tooling only (`requests` ← `pytest-base-url` ← `pytest-playwright`). The suite
  speaks plain HTTP to a local server, and none of it is in the image.

**Change.** The three Dependabot PRs (#19 actions, #21 cargo, #22 uv) were reviewed as SEC-003
requires and applied, with the advisory fixes, as one pass on `release/v0.5.8`, the SEC-014 …
SEC-021 precedent:
- **zstd, removed:** `tower-http` features `compression-full` → `compression-br`,
  `compression-deflate`, `compression-gzip` (plus `trace`), commented at the dependency. The lock
  loses exactly `zstd` 0.13.3, `zstd-safe` 7.2.4 and `zstd-sys` 2.0.16 (371 → 368 crates), and
  with them the only C code compiled for compression. Rejected: keeping zstd through
  `cargo update -p async-compression -p compression-codecs`, which reaches `zstd-safe` 8.2.0 but
  moves 10 packages, among them `brotli` 8 → 9 and `brotli-decompressor` 5 → 6, both majors, for a
  codec no visitor receives.
- **Advisories:** `cargo update --precise`, three packages and nothing else moved:
  `rustls-webpki` 0.103.15 → **0.103.16**; `webpki-roots` 1.0.9 → **1.0.11**, one past the minimal
  fix: 1.0.10 removed `emSign ECC Root CA - G3`, and 1.0.11 also removes `emSign Root CA - C1` and
  `emSign ECC Root CA - C3`, the rest of the same CCADB removal; `ctutils` 0.4.2 → **0.4.4**, the
  security-only release (0.4.5 and 0.4.6 followed within three days, adding a `primitives` API and
  Thumb-1 hardening).
- **Cargo group (#21):** `tokio` 1.53.3 → 1.54.1, `pulldown-cmark` 0.13.4 → 0.13.5, `uuid` 1.28.0
  → 1.29.0, read from the PR's `Cargo.lock` (SEC-021's follow-up); this time the title agrees.
  - `tokio` 1.54.0 was **yanked**; 1.54.1 reverts its "remove the runtime handle from timers". The
    minor's behaviour changes (panics on zero-capacity `BufReader`/`BufStream`/pipes, zero rejected
    by `set_max_buf_size`, `copy_bidirectional_with_sizes` and `max_io_events_per_tick`, accepted
    sockets starting readable) touch nothing in `apps/` or `crates/`.
  - `pulldown-cmark` 0.13.5 backports fixes for hostile input (pulldown-cmark#1179: exponential
    growth with wikilinks, panics, two quadratic parses) and #1021, a parse change for an
    all-spaces line between a reference definition and a paragraph. The ingest renders only the
    author's own posts, without wikilinks, so this is hygiene.
  - `uuid` 1.29 only adds versioned constructors to `NonNilUuid`.
  - As in SEC-021, the group update re-points `errno` and `winapi-util` from `windows-sys` 0.61.2
    to 0.52.0, and this time nothing flips them back. Both edges are Windows-only, and 0.52.0 was
    already locked.
- **Actions (#19):** `taiki-e/install-action` v2.87.26 → **v2.87.28** in both `audit.yml` jobs,
  SHA and `# vX.Y.Z` comment together.
- **e2e (#22):** `playwright` 1.63.0 → 1.64.0, `pytest-playwright` 0.9.0 → 0.10.0. 0.10.0 makes
  `pytest-base-url` an optional extra and provides `--base-url`, the `base_url` ini option and the
  `base_url` fixture itself. The lock therefore drops `pytest-base-url`, `requests`, `urllib3`,
  `idna`, `charset-normalizer` and **`certifi`** (19 → 13 packages), which clears the uv advisory
  by removal. The suite does not use `--verify-base-url`, the one feature that now needs the extra.

The local updates reproduced each PR exactly: the #21 lock delta, #19's `audit.yml` and #22's
`pyproject.toml` and `uv.lock` (re-locked under the 7-day `exclude-newer`) are byte-identical.

**Verification.**
- `cargo audit --deny yanked --deny unsound` exits **0**, with only the two known `unmaintained`
  warnings. With the same database (1,378 advisories) the base lock gives 7 vulnerabilities, 10
  denied warnings, exit 1.
- All six bumped checksums match the crates.io sparse index, and none of the versions is yanked.
  Publishers: `ctz` (rustls-webpki 10-20, webpki-roots 10-23), `Darksonn` (tokio 10-21),
  `Martin1887` (pulldown-cmark 10-21), `KodrAus` (uuid 10-23); `ctutils` 0.4.4 (10-23) came through
  crates.io trusted publishing from `RustCrypto/utils` (Actions run 39881770254).
- `cargo fmt --check` is clean; `cargo check --locked` passes for `ssr` and for `hydrate` on
  `wasm32-unknown-unknown`; **15/15** unit tests pass; `make blog/build` links, and
  `make blog/ingest` against the dev database ran the migrations and upserted the one post.
- `pulldown-cmark`: the post in `content/posts/` rendered with the ingest's options
  (tables, footnotes, strikethrough) is byte-identical under 0.13.4 and 0.13.5 (9,647 bytes).
- Compression: the dev build on a local port answers `zstd` uncompressed, a browser's mix with
  `br`, and `gzip` and `deflate` with those. That is what production already did behind CloudFront.
- e2e: with Playwright 1.64's Chromium headless shell installed,
  `uv run --locked pytest --base-url http://127.0.0.1:3100` against the dev build and database
  gave **19 passed, 2 skipped**, the SEC-021 result. The skips are the post-page tests, by design,
  because the dev database holds only a draft. The run also exercises the `--base-url` that
  pytest-playwright now provides. A first `cargo leptos end-to-end` failed 16 tests for an
  unrelated reason: another local project's container holds `127.0.0.1:3000`, so
  `localhost:3000` reached that site.
- Python: `uv audit --frozen` (local uv 0.13.5) reports nothing in 13 packages. Every file hash in
  `uv.lock` matches PyPI's JSON API, none of the 13 releases is yanked (SEC-020 follow-up), and
  `playwright` 1.64.0 (uploaded 10-13) and `pytest-playwright` 0.10.0 (10-08) are past the
  week-old window.
- Action pin: tag `v2.87.28` resolves through the GitHub API to commit `1168f681…` (a commit
  object), `Release 2.87.28` by Taiki Endo, 2026-10-12, an ancestor of the action's `main`. It is
  unsigned, like every release commit of this action. The 32 commits from the old pin, by
  `taiki-e` and `dependabot[bot]`, touch `CHANGELOG.md`, `manifests/*.json`, the action's
  manifest-refresh schedule and its codegen's `minisign-verify` requirement. No runtime file
  changed, nor did `cargo-audit.json`. In `uv.json` only `0.12.24`, `0.13.0`, `0.12`, `0.13` and
  `latest` moved; the `0.12.19` entry the uv job installs is identical.
- Docker: `docker build .` succeeded locally, the first local image build since SEC-014. It pulled
  the pinned `114c7a44…` base, built the wasm (1m 21s) and the native release (1m 42s) (not under
  `--locked`, as this entry said until SEC-046), and compiled the new `ctutils`, `rustls-webpki`, `webpki-roots`, `tokio` and `uuid`
  and no `zstd` crate. The runtime image runs as `nonroot`. It was an `arm64` build on Apple
  Silicon; the publish run builds `amd64`. Inside the builder, rustup synced the `1.99` channel to
  1.99.1, as SEC-021's follow-up predicted.

**Follow-ups.**
- Re-enable `compression-zstd` only if CloudFront starts forwarding zstd (a personal-infra cache
  policy change), and only with `zstd-safe` ≥ 8.2.0 in the lock, which needs `compression-codecs`
  ≥ 0.4.40 and currently brings the `brotli` majors above.
- Advisories reach `main` up to a week before the scheduled run reports them; this time it was six
  days. A daily `schedule` would cost one short job a day. That decision is open, not taken here.

### SEC-023 — A `pulldown-cmark` wikilink advisory turned the audit red on `main` and on two of the week's PRs

**Severity:** Low · **Status:** Fixed 2026-11-04 · **Where:** `Cargo.lock`,
`.github/workflows/audit.yml`, `apps/backend/end2end/pyproject.toml`, `apps/backend/end2end/uv.lock`

**Finding.** The scheduled `audit.yml` run of 2026-11-02 (41465124752) failed `cargo-audit` on
**RUSTSEC-2026-0433**: `pulldown-cmark` 0.13.5, quadratic parsing of nested image wikilinks with
`Options::ENABLE_WIKILINKS` (CVSS 7.5, denial of service, patched in 0.13.6). Once a wikilink
closed, `disable_all_links` left the enclosing `![[` openers on the wikilink stack, so
`![[![[![[…]]]]]]` made each of them rescan everything inside it. The advisory is dated 2026-10-28
(the upstream PR), but it entered the advisory database at 11:07Z on 2026-11-02 (`857a4a90`), and
the scheduled run caught it 3.5 hours later. That evening Dependabot opened #24 (actions), #25
(cargo) and #26 (uv). #25 is the fix and ran green. #24 and #26 ran red, on the same advisory
inherited from `main`, as in SEC-022.

**Not reachable**, hence Low:
- `pulldown-cmark` is compiled only for the `ingest` CLI (feature `ingest`).
  `cargo tree -p backend --features ssr -i pulldown-cmark` matches no package, so it is not in the
  server binary or the production image.
- The ingest's options are tables, footnotes and strikethrough. The wikilink stack is only pushed
  under `ENABLE_WIKILINKS` (`src/parse.rs` 611 and 630 in 0.13.6).
- The input is the author's own posts in `content/posts/`.

**Change.** The three PRs were reviewed as SEC-003 requires and applied as one pass on
`release/v0.5.9`, following the SEC-014 … SEC-022 precedent:
- **#25:** `pulldown-cmark` 0.13.5 → **0.13.6** (`cargo update -p pulldown-cmark --precise`, only
  that package moves). The crate diff is the fix itself: four lines in `src/parse.rs` that clear
  `wikilink_stack` when a wikilink closes, plus its tests and the version bump. `build.rs` is
  unchanged. Published 2026-10-30, five days old at review. That is fine here: the week-old rule
  covers actions and the uv lock, not crates (SEC-019), and this release is the advisory fix.
- **#24:** `taiki-e/install-action` v2.87.28 → **v2.87.32** in both `audit.yml` jobs, SHA and
  `# vX.Y.Z` comment together.
- **#26:** `playwright` 1.64.0 → **1.64.1**, pin and lock together.

The local updates reproduce each PR byte for byte: #25's lock delta, #24's `audit.yml`, and #26's
`pyproject.toml` and `uv.lock`, the lock re-locked under the 7-day `exclude-newer` with local uv
0.13.7.

**Verification.**
- `cargo audit --deny yanked --deny unsound` exits **0**, with only the two known `unmaintained`
  warnings. With the same database (1,403 advisories), the base lock gives RUSTSEC-2026-0433 and
  exit 1.
- `pulldown-cmark` 0.13.6: the lock checksum `3db2be46…` matches the crates.io sparse index and the
  downloaded `.crate`, and the version is not yanked. `Martin1887` published it, as with 0.13.5.
  Its `.cargo_vcs_info.json` names `014b61d3…`, which is what upstream's tag `v0.13.6` resolves to.
  That commit sits two commits after `v0.13.5`, and the compare touches only the fix, its spec and
  tests, and the version.
- `pulldown-cmark`: the post in `content/posts/`, rendered with the ingest's options, is
  byte-identical under 0.13.5 and 0.13.6 (9,647 bytes).
- `cargo fmt --check` is clean. `cargo check --locked` passes for `ssr` and for `hydrate` on
  `wasm32-unknown-unknown`, **15/15** unit tests pass, `make blog/build` links, and
  `make blog/ingest` against the dev database upserted the one post.
- Action pin: tag `v2.87.32` resolves through the GitHub API to commit `5488ac5a…` (a commit
  object), `Release 2.87.32` by Taiki Endo, 2026-10-26: nine days old, so the SEC-019 cooldown held.
  It is an ancestor of the action's `main` and unsigned, like every release commit of this action.
  The 85 commits since the old pin, all by `taiki-e`, touch `CHANGELOG.md`, the action's own CI
  script `tools/ci/tool-list.sh`, and `manifests/*.json`. No runtime file changed, nor did
  `cargo-audit.json`, and the `0.12.19` entry of `uv.json` that the uv job installs is identical.
- Python: all 8 `playwright` 1.64.1 wheel hashes in `uv.lock` match PyPI's JSON API. The release
  is not yanked and was uploaded 2026-10-22, past the week-old window. `uv audit --frozen` reports
  nothing in 13 packages.
- e2e: with Playwright 1.64.1's Chromium,
  `uv run --locked pytest --base-url http://127.0.0.1:3100` against the dev build and database
  gave **19 passed, 2 skipped**, the SEC-022 result. The skips are the post-page tests, by design.

**Follow-ups.** None new. SEC-022's open question about a daily `schedule` gains no evidence
from this case. The advisory reached the database on the day of the weekly run, so a daily run
would have reported it at the same time.

### SEC-024 — A SQLite advisory against a crate that no build compiles turned the audit red; Rust 1.100 and the week's pins

**Severity:** Low · **Status:** Fixed 2026-11-29 (see SEC-028) · **Where:** `.cargo/audit.toml`, `rust-toolchain.toml`,
`Cargo.toml`, `clippy.toml`, `Dockerfile`, `Dockerfile.dev`, `Cargo.lock`,
`.github/workflows/audit.yml`, `apps/backend/end2end/pyproject.toml`, `apps/backend/end2end/uv.lock`

**Finding.** The scheduled `audit.yml` run of 2026-11-09 (42642221156) failed `cargo-audit` on
**RUSTSEC-2026-0459** (CVE-2026-119375, GHSA-72w2-rjgg-q729): SQLite before 3.54.0 can return
uninitialized page-cache memory when a process opens a database file together with a `-wal`
file whose page size differs. `libsqlite3-sys` 0.6.0 … 0.38.2 bundles affected SQLite, and the
lock holds 0.30.1. The advisory got its id in the database at 09:58Z that day (`c5ed5561`), and
the run reported it about five hours later. That evening Dependabot opened #28 (actions), #29
(cargo) and #30 (uv). All three ran red `cargo-audit` on the advisory inherited from `main`, as in
SEC-022 and SEC-023, and green `uv-audit`.

**No upgrade can fix it this week.** The fix is `libsqlite3-sys` ≥ 0.39.0, and `sqlx-sqlite` 0.9.0,
the newest release, requires `>=0.30.1, <0.38.0`. Upstream raised the bound to `<0.40.0` on
`main` on 2026-11-08 (launchbadge/sqlx#4502), but no release contains it.

**Not reachable**, because the crate is compiled into nothing:
- `cargo tree -i libsqlite3-sys --target all --all-features -e all` matches no package, nor does
  it for `sqlx-sqlite` or `sqlx-mysql`. That covers every feature of every workspace member and
  every target: the server, the wasm bundle, the ingest CLI and the tests. Cargo does fetch their
  sources: the image build logs `Downloaded libsqlite3-sys v0.30.1`. But it compiles none of
  them. There is no `Compiling` line, so no build script runs, and there is no fingerprint in
  the local target directory.
- It is locked only because sqlx 0.9.0's `chrono`, `uuid` and `migrate` features carry weak
  references (`sqlx-sqlite?/chrono`, …), and Cargo writes weakly referenced optional dependencies
  into `Cargo.lock` even when nothing enables them. This is the same reason the 2026-08-23
  verification record found `sqlx-sqlite` in the lock and in no build graph.
- Even if it were built, nothing here opens a SQLite file. The vulnerable bundled copy is
  compiled only under sqlx's `sqlite` or `sqlite-bundled` feature, and the workspace enables
  `postgres` alone.

**Change.** The week's three Dependabot PRs were reviewed as SEC-003 requires and applied, with the
advisory handling and a toolchain bump, as one pass on `release/v0.5.10`, the SEC-014 … SEC-023
precedent:
- **Advisory, ignored:** a new `.cargo/audit.toml` ignores `RUSTSEC-2026-0459` and nothing else.
  The reason and the removal condition sit next to the ID. This is the path the `audit.yml`
  comment prescribes ("put it in .cargo/audit.toml with the reason and a SEC entry"), and the
  workflow's path filters already watch that file. The `--deny yanked --deny unsound` flags are
  unchanged. Rejected: a `[patch]` of sqlx to its git `main`, which would swap a reviewed
  crates.io release for an unreleased tree to fix a crate no build compiles.
- **Rust 1.99 → 1.100** (released 2026-11-12): `rust-toolchain.toml` `channel`, the workspace
  `rust-version` and clippy's `msrv`, plus both Dockerfiles, kept identical as SEC-006 requires:
  `rust:1.99-bookworm@114c7a44…` → **`rust:1.100-bookworm@ade39a71…`**. `README.md` and
  `CLAUDE.md` follow. No code change was needed (below). The image was published on release day.
  The week-old rule does not cover the `docker` ecosystem (SEC-019), and the bump was requested.
- **Cargo group (#29):** `toml` 1.1.8 → **1.2.1**, with `serde_spanned` 1.1.2 → 1.1.3,
  `toml_datetime` 1.1.2 → 1.1.3 and `toml_writer` 1.1.3 → 1.2.0, read from the PR's `Cargo.lock`
  (SEC-021's follow-up); the title agrees. The changelogs list performance work only: a
  deserializer `size_hint` (1.2.1) and serializer buffer and allocation changes (1.2.0). The
  ingest only deserializes (`toml::from_str` in `bin/ingest.rs`). `toml` is also compiled into
  the server, through `leptos_config` → `config`, but `get_configuration(None)` in `main.rs`
  reads only the environment, so it parses nothing there.
- **Actions (#28):** `taiki-e/install-action` v2.87.32 → **v2.89.1** in both `audit.yml` jobs,
  SHA and `# vX.Y.Z` comment together. Released 2026-11-02, ten days old at review, so the SEC-019
  cooldown held. Unlike the last three bumps, this range changes the runtime script `main.sh`
  (below).
- **e2e (#30):** `pytest` 9.1.1 → **9.2.0**, pin and lock together.

The local updates reproduce each PR byte for byte: #29's lock delta, #28's `audit.yml`, and #30's
`pyproject.toml` and `uv.lock`, the lock re-locked under the 7-day `exclude-newer` with local uv
0.13.8.

**Verification.**
- `cargo audit --deny yanked --deny unsound` exits **0**, with only the two known `unmaintained`
  warnings. With the same database (1,490 advisories) and no `audit.toml`, it reports
  RUSTSEC-2026-0459 and exits 1.
- Base image: `ade39a71…` is the OCI index that `rust:1.100-bookworm` and `rust:1.100.0-bookworm`
  both resolve to, with `linux/amd64`, `arm64`, `arm/v7`, `386` and `ppc64le` manifests. They are
  annotated with docker-rust revision `3f4c9cd6…` and base `buildpack-deps:bookworm`, built
  2026-11-12 20:23Z. That commit is "chore: Update Rust version to 1.100.0" by Scott Schafer,
  signature verified by GitHub. PR #295 merged it into docker-rust's default branch `main`,
  where it is the head. Its `stable/bookworm/Dockerfile` sets `RUST_VERSION=1.100.0`. The
  distroless `cc-debian12` digest is unchanged.
- Toolchain: under rustc/cargo 1.100.0, `cargo fmt --check` is clean, and `cargo check --locked`
  passes for `ssr`, for `hydrate` on `wasm32-unknown-unknown` and for `ingest`. Clippy reports
  exactly what 1.99 reports for the same code: `result_large_err` at `seo.rs:246`, and the
  future-incompatibility report for `proc-macro-error2` 2.0.1 (E0365, `pub use proc_macro;`,
  rust-lang/rust#127909), which arrives through `leptos_macro` and is not new. **15/15** unit
  tests pass. The release notes' compatibility items were read against this code. The never-type
  fallback was already `!` under edition 2024. Nothing here uses `box` patterns or custom
  allocators. Cargo's new build-directory layout leaves the uplifted artifacts where they were,
  so `make blog/build` still leaves `target/debug/ingest` where `INGEST_BIN` expects it, and
  cargo-leptos 0.2.46 builds the server binary, the wasm, the JS glue and the CSS.
- `make blog/ingest` against the dev database ran the migrations and upserted the one post, so
  `toml` 1.2.1 parses the real `content/posts/*.md` frontmatter.
- Cargo: all four bumped checksums match the crates.io sparse index. None is yanked, and `epage`
  published all four (2026-11-04 and 11-06), as with the `toml` crates in SEC-021.
- Action pin: tag `v2.89.1` resolves through the GitHub API to commit `682ce6c3…` (a commit
  object), `Release 2.89.1` by Taiki Endo, 2026-11-02. It is an ancestor of the action's `main`
  and unsigned, like every release commit of this action. Between the pins are 66 commits: 62 by
  `taiki-e`, plus four from outside contributors that add new tools (`similarity-rs`, `mold`,
  `ld.mold`, `yq`). Besides `manifests/`, the changelog, `TOOLS.md`, the action's own CI and its
  codegen, they change **`main.sh`** in two places:
  - `yq` joins the list of tools whose binary is renamed.
  - The `cargo-binstall` fallback now looks the binary up on `PATH` instead of assuming
    `${cargo_bin}`, and puts the downloaded one first on `PATH`.

  Neither path runs for these jobs: both tools are installed from a manifest, and binstall is
  only the fallback for tools without one. `action.yml` and `manifests/cargo-audit.json` are
  byte-identical at both pins. In `uv.json` only `0.13`, `0.13.6` and `latest` moved, and the
  `0.12.19` entry the uv job installs is identical. Both jobs therefore install the same
  binaries as before.
- Python: both `pytest` 9.2.0 file hashes in `uv.lock` match PyPI's JSON API, and the release was
  uploaded 2026-10-27, past the week-old window. All 13 locked releases match PyPI and none is
  yanked (SEC-020 follow-up). `uv audit --frozen` reports nothing in 13 packages. 9.2.0's breaking
  changes miss this suite: every `parametrize` call passes only the name and the values, the ini
  options are strings, and the one session fixture is a module-level function.
- e2e: with the 1.100 debug build serving the dev database on `127.0.0.1:3100` (another local
  container holds `:3000`), `uv run --locked pytest --base-url http://127.0.0.1:3100` gave
  **19 passed, 2 skipped**, the SEC-023 result. The skips are the post-page tests, by design. A
  rerun with `-W error::pytest.PytestRemovedIn10Warning` gave the same result, so none of 9.2.0's
  new deprecations fires.
- Docker: `docker build .` succeeded locally on the pinned `ade39a71…` base. It was an `arm64`
  build on Apple Silicon; the publish run builds `amd64`. It took three attempts, for reasons
  outside this change:
  - The first stalled for 26 minutes before BuildKit ran a single step; the cause was not
    determined.
  - The second hung in `rustup target add wasm32-unknown-unknown`. That was release-day trouble
    at `static.rust-lang.org`: a request from a container got a 503 after 24 s, while the next
    fetched the same `rust-std` tarball at 5 MB/s.
  - The third passed that step in 170 s. Inside the builder, rustup then synced the `1.100`
    channel and downloaded its own 1.100.0 (SEC-021's follow-up). cargo-leptos built the wasm
    (`wasm-release`, 35 s) and the native release (1m 26s), not under `--locked` as this entry
    said until SEC-046. It compiled `toml`
    1.2.1, and none of `libsqlite3-sys`, `sqlx-sqlite` or `sqlx-mysql`.

  The runtime image (81.5 MB) runs as `nonroot`. Run against the dev database, it applied the
  migrations and served `/`, `/blog`, `/about`, `/sitemap.xml` and `/llms.txt` with 200 and an
  unknown path with 404, logging no warning or error. If the release's publish run fails in a
  rustup download, re-run it.

**Follow-ups.**
- SEC-028 completed the SQLite follow-up with SQLx 0.9.1 and removed the audit exception.
- `proc-macro-error2`'s E0365 report will become a hard error in a future Rust release. When it
  does, the toolchain bump needs a leptos release whose macros no longer depend on it (SEC-007
  tracks the crate as `unmaintained`).
- SEC-021's compiler follow-up still holds at 1.100. `channel = "1.100"` and the image's
  preinstalled `1.100.0` are different toolchain names, so the builder's rustup syncs the channel
  itself. Today both are 1.100.0.
- Cargo 1.100 stabilizes a minimum publish age for dependency resolution (RFC 3923), which could
  enforce the week-old rule for crates the way `exclude-newer` does for the uv lock. It is not
  adopted here. SEC-019 left crates to lockfile review, and the fixes of SEC-022 and SEC-023 were
  younger than a week when they were needed. That decision is open.

### SEC-025 — The move to Lambda and Aurora DSQL: the origin check moves into the app, production loses its database password, and the SDK's credential log is capped

**Severity:** Medium · **Status:** Fixed 2026-11-16, live since `v0.6.0` · **Where:**
`apps/backend/src/{origin_gate,dsql,migrations,configuration,composition,telemetry,http,main}.rs`,
`apps/backend/src/bin/ingest.rs`, `apps/backend/migrations/`, `Dockerfile`,
`.github/workflows/publish-image.yml`, `Makefile`, `Cargo.toml`, `apps/backend/Cargo.toml`, `Cargo.lock`

**Finding.** personal-infra rev 2.33 moves this site from its Lightsail host to the Lambda function
`blog` (AD-18), and its data from the host's Postgres to Aurora DSQL (AD-19). Four security
properties change with it:

- **The origin check had to move.** Caddy refused any request without CloudFront's
  `X-Origin-Verify`. The new origin is a Function URL, a public HTTPS endpoint with nothing in
  front of it but CloudFront.
- **The production database had a password.** It lived in `secrets/prod.enc.env` and personal-infra's
  Ansible Vault, and `make blog/publish` reached it through an SSH tunnel (SEC-001, SEC-011). DSQL
  takes IAM tokens only.
- **The AWS SDK logs credentials.** At `RUST_LOG=info`, `aws-config` logs the credentials it
  loaded: the access key id and the account id, with the secret redacted. That was found on the
  first real run against DSQL, 2026-11-16.
- **`Configuration` derived `Debug`**, so a `{:?}` would have printed the whole `DATABASE_URL`,
  password included.

**Change.**

- **`origin_gate`.** It answers 403 unless `X-Origin-Verify` equals `ORIGIN_SECRET`, or
  `ORIGIN_SECRET_PREVIOUS` while personal-infra rotates the secret.
  - It compares in constant time, and the secret type's `Debug` prints `<redacted>`.
  - It fails closed: on Lambda (`AWS_LAMBDA_FUNCTION_NAME` set), a missing or empty `ORIGIN_SECRET`
    stops the server at startup. Off Lambda it is disabled, since nothing sits in front.
  - It is mounted inside the security headers and the access log, so a refusal is logged and still
    carries the headers.
- **`dsql`.** It mints an IAM token per connection with `aws-sdk-dsql`, signing locally, and renews
  it before any request once it is ten minutes old (personal-infra G52).
  - The function connects as `blog_app`, which may only `SELECT`.
  - `make blog/publish` connects as `blog_owner`, mapped by `AWS IAM GRANT` to the owner's SSO role
    and to CI's push role. DSQL refuses `SET ROLE`, so each caller is its own role. *(2026-11-27:
    personal-infra revoked CI's mapping, and that role can no longer connect.)*
  - No database password exists for production any more, and the SSH tunnel is gone.
- **Migrations run only from `ingest`.** The baseline is one DDL statement, `-- no-transaction`,
  with locking off, because DSQL has no advisory locks. The web server never migrates.
- **`DatabaseConfig` gets a hand-written `Debug`** that prints `Url(<redacted>)`.
- **`telemetry::init` caps `aws_config`, `aws_sdk_dsql`, `aws_sigv4` and `aws_smithy_runtime*` at
  `warn`**, whatever `RUST_LOG` says. Credentials do not belong in a log, debugging included.
- **New dependencies:** `aws-config` 1.8 and `aws-sdk-dsql` 1.81, default features off, server-only.
  The wasm bundle does not link them.
- **The image and the deploy.** The Lambda Web Adapter is pinned by digest in the `Dockerfile`, as
  SEC-003 requires of every image. `publish-image.yml` builds without provenance or SBOM, and deploys
  by digest.

**Verification (2026-11-16).**

- `cargo test` passed, including 7 gate tests, 5 configuration tests and 1 DSQL test.
- `cargo clippy -D warnings` raised nothing new. The `result_large_err` in `seo.rs` predates this
  change, and CI does not run clippy.
- `cargo audit --deny yanked --deny unsound` passed with the new dependencies.
- **Against the real cluster:** `ingest` as `blog_owner` applied the baseline and upserted the post.
  - The tables are owned by `blog_owner`.
  - `has_table_privilege('blog_app', …)` is `SELECT` only.
  - After the cap, the run logged no credential line.

**Follow-ups.**

- **`make blog/publish`'s wrapper is untested.** It reads the profile and endpoint from
  personal-infra. The owner runs it once.
- **`DATABASE_URL` in `secrets/prod.enc.env`** feeds nothing on the new path. Remove it after
  personal-infra's N13, when the old host is gone.
- **SEC-011** (the tunnel's control socket) retires with the tunnel.

### SEC-026 — ECR's scan found libssl3 and libc6 advisories in the distroless runtime, four with no Debian fix

**Severity:** Medium · **Status:** Fixed 2026-11-29, live since `v0.6.2` · **Where:** `Dockerfile`, `Dockerfile.dev`

**Finding.** personal-infra's SEC-11 gates each release on ECR's scan of the pushed digest: a critical or high
finding stops it before the deploy. `v0.6.1`, the first release through that gate, stopped there (run
`46211621511`). `gcr.io/distroless/cc-debian12@e5d81ddd…` carries libssl3 `3.0.20-1~deb12u2` and libc6
`2.36-9+deb12u14`, with one critical and eight high advisories. Debian's security archive fixes the critical one
and four of the highs in openssl `3.0.22`, but the pinned digest is still distroless's current `latest`. Three
openssl highs and the glibc one (CVE-2026-84243, gettext's `LANGUAGE`) have no fix in bookworm or trixie. The
binary uses rustls and never loads libssl3. The live `v0.6.0` is on the same digest: it scanned clean only because
basic scanning runs once, at push, before these advisories were published.

**Change.** Budget's recipe, which met the same advisories first:

- The build moves to `rust:1.100-alpine3.24`, the index budget pins.
- The server links musl dynamically (`-C target-feature=-crt-static`), so the C library that runs is a package
  the scan can see. The flag is set for the two musl triples only, so the wasm build is untouched, and a
  `readelf` check fails the build if the binary comes out linked any other way.
- The runtime is `scratch` plus Alpine's `alpine-release`, `ca-certificates-bundle`, `musl` and `libgcc`,
  installed with their apk database, which is what the scan reads. No shell, no OpenSSL, no glibc.
- The user is `65532` by number, since `scratch` has no `/etc/passwd`.
- `Dockerfile.dev` moves to the same base and C toolchain.

**Verification (2026-11-29, an arm64 build on the owner's machine).**

- The server needs `libgcc_s.so.1` and `libc.musl-aarch64.so.1`, nothing else. The image is 56 MB.
- Against a throwaway Postgres with the baseline migration applied: `/`, `/blog`, `/about`, `/sitemap.xml` and
  `/robots.txt` answered 200, and an unknown path 404.
- The wasm is 726,978 bytes against the live 728,181, so `wasm-opt` still runs, and `/pkg/*` is served
  brotli-compressed.

**Follow-ups, closed with `v0.6.2` (2026-11-29, run `46228665556`).** The amd64 build passed, ECR's scan of
`sha256:38bfa90f…` reported no finding at any severity, and the function was updated to that digest. `v0.6.3` passed
the same gate on 2026-12-09 (run `48218336631`). DSQL over TLS works, but not through Alpine's CA bundle, as this
entry assumed: sqlx's `tls-rustls-aws-lc-rs` feature trusts the Mozilla roots compiled into the binary
(`webpki-roots`). Only the AWS SDK's HTTP client would read the bundle.

### SEC-027 — A `url` advisory turned the audit red on `main`

**Severity:** Low · **Status:** Fixed 2026-11-29 · **Where:** `Cargo.lock`

**Finding.** The `audit.yml` run on `main` of 2026-11-29 (`46228361295`), started by SEC-026's push, failed
`cargo-audit` on **RUSTSEC-2026-0592**: `url` 2.5.8, a stack overflow in `Url::origin()` on nested `blob:` URLs
(dated 2026-11-20, patched in 2.5.9). auruming's `main` was red on the same advisory.

**Not reachable**, hence Low. `url` is in the server binary, through `aws-config`, `aws-sdk-dsql` and
`leptos_router`. Of those, only `leptos_router` calls `origin()` on the server (`location/server.rs`), on the
request path parsed against its `http` base. A path that starts with `/` stays `http`, so a request never reaches
the `blob:` branch.

**Change.** `cargo update -p url --precise 2.5.9`, which also moves `form_urlencoded` 1.2.2 → 1.2.3 and nothing
else. The crate diff is the fix (`origin.rs` takes a `blob:` URL's inner origin only for `http`, `https` and
`file`) plus parser changes toward the URL Standard. No `unsafe`, process, filesystem or network code was added,
and there is no build script.

**Verification.** `cargo audit --deny yanked --deny unsound` passes with the three allowed warnings. The workspace
tests and the `ssr` tests of `backend` pass.

### SEC-028 — SQLx 0.9.1 allows the SQLite audit exception to be retired

**Severity:** Low · **Status:** Fixed 2026-11-29 · **Where:** `Cargo.lock`, `.cargo/audit.toml` (removed)

**Finding.** Dependabot PR #36 upgraded SQLx to 0.9.1. Its optional SQLite driver accepts
`libsqlite3-sys` versions from 0.30.1 through 0.40.x, so Cargo kept 0.30.1 and SEC-024's
exception still masked RUSTSEC-2026-0459. The PR's failing audit also predated the `url` fix in SEC-027.

**Change.** Brought the PR up to date with `main`, updated `libsqlite3-sys` to 0.40.0 and removed
the sole audit exception. The SQLx update selects `whoami` 2.1.0 because 2.1.2 with the
`std` feature requires a newer `web-sys` than the pinned hydration toolchain permits.

**Verification.** `cargo audit --deny yanked --deny unsound` passed with three maintenance warnings.
The 14 new or changed crate archives matched their crates.io checksums. All 31 workspace tests
passed with the ingest and server features enabled. Ingest applied the embedded migration to a
fresh PostgreSQL database and updated the same post on a second run.

**Follow-ups.** None for RUSTSEC-2026-0459.

### SEC-029 — Both audit jobs use install-action v2.90.3

**Severity:** Low · **Status:** Fixed 2026-11-29 · **Where:** `.github/workflows/audit.yml`

**Finding.** PR #32 changes the third-party installer that runs in both audit jobs. SEC-003
requires review of its upstream release, including the binaries it selects on the GitHub runner.

**Change.** Updated both `taiki-e/install-action` pins from v2.89.1 to commit
`cfdb7ed4ccc7c7dce37759eae89dc5674b469b39` (v2.90.3).

**Verification.** The upstream tag resolves to that commit. The release was published on
2026-11-08, beyond the seven-day cooldown. The installer changes include Linux distribution
detection and an opt-in `skip` fallback. The diff preserves the `cargo-audit` manifest and
the checksums for the pinned `uv@0.12.19`. `actionlint` passed, and both GitHub audit jobs
succeeded with this pin. [Upstream comparison](https://github.com/taiki-e/install-action/compare/v2.89.1...v2.90.3)

**Follow-ups.** None.

### SEC-030 — Three `serde_json` advisories and two yanks turned the audit red on `main`

**Severity:** Low · **Status:** Fixed 2026-12-08, live since `v0.6.3` · **Where:** `Cargo.lock`

**Finding.** `cargo-audit` failed on `main` from 2026-12-06 (run `47711066680`), first for the yanked
`pin-project-lite` 0.2.17 alone, then also for `serde_json` 1.0.154: **RUSTSEC-2026-0649** (a `RawValue` read from
a `Map` skips validation) and **RUSTSEC-2026-0650** (a crafted `RawValue` key bypasses the recursion limit and
overflows the stack). On 2026-12-08 the database added **RUSTSEC-2026-0659** (a `bool` map key can yield a
non-UTF-8 error message), and `serde`, `serde_core` and `serde_derive` 1.0.229 were yanked.

**Not reachable**, hence Low, although axum and sqlx do enable `raw_value` in the server. Server-function arguments
arrive URL-encoded and are read by `serde_qs`; no handler extracts JSON. What the server parses with `serde_json` is
the `tags` column, which only `ingest` writes, and its own log fields. Nothing reads a `RawValue` from a `Map` or a
map with `bool` keys. This was judged by reading the code, not by sending payloads.

**The yanks.** `pin-project-lite` 0.2.7 to 0.2.18 were yanked for a soundness bug
([#100](https://github.com/taiki-e/pin-project-lite/issues/100): `project_replace` together with `PinnedDrop`). No
crate in the graph combines the two on one type. `serde` 1.0.229 was yanked for a wrong minimum Rust version
([#3088](https://github.com/serde-rs/serde/issues/3088)), not for security.

**Change.** `serde_json` 1.0.154 → 1.0.157, `pin-project-lite` 0.2.17 → 0.2.19, and `serde`, `serde_core` and
`serde_derive` 1.0.229 → 1.0.230. `serde` 1.0.230 was hours old when it was taken. The week-old rule is stated for
actions, not crates (SEC-019), and there was no older choice: `aws-smithy-types` 1.9.4 requires `^1.0.229`, so
1.0.228 does not resolve.

**Verification.**

- The archives match the index checksums and, apart from the files cargo generates, the tagged upstream source. The
  publishers are those of earlier releases. The diffs add no process or network code; `serde_json`'s build script now
  writes two generated files to `OUT_DIR`.
- crates.io records `pin-project-lite` 0.2.19 as published from commit `0b63b659`, the parent of the tagged
  `84b4841c`, which changes only the changelog and the version. Earlier releases show the same pattern.
- `cargo audit --deny yanked --deny unsound` passes with 0.23.0, the version CI installs, leaving the two allowed
  warnings that come through leptos (SEC-007).

### SEC-031 — `chrono` is unmaintained; `crates/utc-time` replaces it

**Severity:** Low · **Status:** Fixed 2026-12-08, live since `v0.6.3` · **Where:** `crates/utc-time/` (new),
`apps/backend/src/persistence/timestamptz.rs` (new), the crates that used `chrono`, `Cargo.lock`

**Finding.** **RUSTSEC-2026-0543**: `chrono` is unmaintained and no version is patched. It only warned, but it parsed
the posts' dates, read every timestamp from the database and was compiled into both the server and the wasm bundle.

**Change.** The owner chose to maintain the replacement. `utc-time` holds a UTC instant and does what the site used
`chrono` for: the clock, Unix timestamps, RFC 3339, RFC 2822 and `strftime`-style formats. It forbids `unsafe` and
depends on `thiserror`, plus `js-sys` in the browser. sqlx's `chrono` feature went too, so `timestamptz.rs` encodes
the column with the same eight bytes sqlx did. The lock loses `chrono` and eight crates that only it needed.

It differs from `chrono` on purpose in three places, all stricter: the parser refuses U+2212 as a minus sign, a
second 60 anywhere but 23:59 UTC, and an instant outside the years 0000 to 9999 in UTC. With that range every value
can be written; `chrono`'s `to_rfc2822` panics past the year 9999.

**Verification (2026-12-08).**

- Against `chrono` 0.4.45, the text, fields and timestamps are equal on all 3,652,425 midnights of the range and on
  3,000,000 random instants. Of 6,000,000 generated date strings the two parsers disagree only on the three cases
  above.
- The old and the new server, on one Postgres 18, returned the same bytes for `/sitemap.xml`, `/feed.xml`,
  `/llms.txt`, `/blog` and the post pages, once the CSP nonce is masked. The old and the new `ingest` wrote the same
  dates.
- The Playwright suite passes on the release build, and the wasm renders the same dates as the server.
- Reviewers tried to break the crate and its tests: one wrong error kind in the parser and 27 of 164 deliberate
  faults that no test noticed, most importantly in the `timestamptz` codec. The parser is fixed, and the tests now
  cover what was missed.

**Follow-ups.** No advisory database will ever name this crate: its bugs are this repository's to find. Aurora DSQL
was not exercised; the bytes and the type OID it receives are the ones sqlx's codec sent. `v0.6.3` runs the codec in
production, where no post is published yet, so `/blog`, `/feed.xml` and `/sitemap.xml` decode no date. The draft's
URL answers 404, and a failed read would answer with the error page instead. That 404 proves a successful read only
if the draft SEC-025 upserted on 2026-11-16 is still in the table, which was not checked. The next
`make blog/publish` is the codec's first write to DSQL.

### SEC-032 — The week's action pins and base image, and the pins #37 merged without an entry

**Severity:** Low · **Status:** Fixed 2026-12-08, live since `v0.6.3` ·
**Where:** `.github/workflows/audit.yml`, `.github/workflows/publish-image.yml`, `Dockerfile`, `Dockerfile.dev`

**Finding.** Dependabot PRs #39 and #40 move the Rust base image and two actions, one of which assumes the AWS role in
the release job. PR #37, merged on 2026-12-06, had moved `install-action` and `amazon-ecr-login` with no entry here,
and the ledger had never named `configure-aws-credentials` or `amazon-ecr-login` at all.

**Change.**

| Pin | From | To | Published | PR |
|---|---|---|---|---|
| `taiki-e/install-action` | v2.90.3 | v2.90.8 `fe3acb53` | 2026-11-21 | #37 |
| `taiki-e/install-action` | v2.90.8 | v2.90.11 `073e1fd0` | 2026-11-26 | #40 |
| `aws-actions/amazon-ecr-login` | v2.1.7 | v2.2.0 `7290e214` | 2026-11-17 | #37 |
| `aws-actions/configure-aws-credentials` | v6.3.0 | v6.3.1 `45666896` | 2026-11-25 | #40 |
| `rust:1.100-alpine3.24` | `8d0e82ab` | `18f97694` | 2026-11-30 | #39 |

The `Dockerfile` comment that called the base "the same index as budget's" is gone: it stopped being true here.

**Verification.** Every SHA is the commit its upstream tag names, and every release was at least a week old.

- `install-action`: `action.yml`, `main.sh` and the checksums of `uv@0.12.19` are the same from v2.90.3 to v2.90.11.
  #37 did move the `cargo-audit` that `audit.yml` installs, from 0.22.2 to 0.23.0, whose checksums match the RustSec
  release. It still fails the job on a yanked crate and on a vulnerability.
- `configure-aws-credentials`: `action.yml` and the OIDC, assume-role and credential-export sources are unchanged. The
  one change in its own code aborts a proxied request whose `CONNECT` is refused.
- `amazon-ecr-login`: one new input, `ecr-private-token-type`, whose default keeps the old behaviour. The `registry`
  output means the same.
- For both AWS actions the bundled `dist/` was compared with the source diff and the locked npm packages, not rebuilt.
- The base image is Docker's official one for that tag. Rust goes from 1.100.0 to 1.100.1 and `zstd-libs` from 1.5.7 to
  1.6.0; no other package changes. Releases already compiled with 1.100.1, which rustup downloads for the `1.100`
  channel whatever the image carries. An arm64 build on the new digest served the pages, the feeds and the
  brotli-compressed bundle from a throwaway Postgres.

**Follow-ups.** `v0.6.3` (2026-12-09, run `48218336631`) was the first run of `amazon-ecr-login` v2.2.0 and
`configure-aws-credentials` v6.3.1, and the first amd64 build on this digest. Every step passed: ECR's scan of
`sha256:dfb4dfd6…` reported no finding, and the function runs that digest. `audit.yml` does not run for a PR that
changes only a Dockerfile, so #39 had no checks.

### SEC-033 — The ingest build inherits exported credentials

**Severity:** High if the shell holds production credentials · **Status:** Fixed in code 2026-12-09 · **Where:** `Makefile:74`

**Finding.** Both publishing targets run Cargo with only `DATABASE_URL` removed. A dependency's build script
or procedural macro can read an exported AWS session, origin secret or age key with the privileges of the
developer doing the build. The DSQL migration makes AWS credentials relevant to the same boundary as SEC-001.

**Verification.** The new `make security/lint` target ran both recipes against a stand-in for Cargo. It observed
the synthetic variables `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_SESSION_TOKEN`,
`ORIGIN_SECRET`, `ORIGIN_SECRET_PREVIOUS` and `SOPS_AGE_KEY`. The existing `DATABASE_URL` removal worked.
This establishes inheritance. It provides no evidence that a dependency collected credentials.

**Change and verification.** The ingest compiler now starts under `env -i` with only executable, home, toolchain, target and temporary
directory paths. The locked build succeeds and the synthetic credential checks pass for both recipes. This
addresses environment inheritance. Local build dependencies still run with the developer’s filesystem access.

**Review, 2026-12-23.** The lint compared the build's environment with seven known names, so a recipe that
unset exactly those seven passed while everything else leaked. It now fails on any name outside the recipe's
own allowlist, and a synthetic unlisted credential proves it.

### SEC-034 — Pruning can run without an affirmative choice or a complete inventory

**Severity:** Medium · **Status:** Fixed in code 2026-12-09 · **Where:** `Makefile:79,99`, `apps/backend/src/bin/ingest.rs:135`,
`apps/backend/src/persistence/blog_postgres.rs:174`

**Finding.** Make treats any nonempty `PRUNE` as true. A caller setting `PRUNE=0` can delete stored posts
absent from the checkout. Separately, ingest drops errors yielded by `read_dir` with `entry.ok()`. If a scan
returns some paths and an error, the nonempty list passes the empty-directory guard and becomes the keep list
for the delete.

**Verification.** A stub ingest received `--prune` for both `0` and `false` on both Make targets. The partial
inventory case was traced from directory enumeration to `delete_not_in` in source.

**Change and verification.** Both Make targets now forward `--prune` only for an exact `PRUNE=1`. The CLI completes and sorts its
directory inventory before opening the database. An entry error aborts the operation, and an empty inventory
still skips deletion. The publishing lint covers both recipes. The Rust regression feeds a valid entry
followed by an I/O error through the ingest operation with pruning enabled.

### SEC-035 — Local ingest can select the production database

**Severity:** Medium · **Status:** Fixed in code 2026-12-09 · **Where:** `Makefile:79`, `apps/backend/src/configuration.rs:81`,
`apps/backend/src/bin/ingest.rs:128`

**Finding.** `blog/ingest` starts the binary with the SOPS file's `DATABASE_URL` and the shell's DSQL settings.
The Rust configuration checks `DSQL_ENDPOINT` first. With an exported production endpoint, role, schema and
valid write-capable IAM credentials, a nominal dev ingest can run migrations and upserts against production.
SEC-034 can extend the effect to deletions.

**Verification.** Real SOPS 3.13.3, a disposable age key and a synthetic dotenv file confirmed that
`exec-env` sets the URL from the file and forwards an existing `DSQL_ENDPOINT`. The publishing lint confirms
both selectors reach the dev binary. The database selection and write path were verified in source.

**Change and verification.** Local ingest now runs under `sops exec-env --pristine`, so the file supplies its database URL and
shell DSQL settings cannot override it. The recipe also clears DSQL selectors supplied by the file before
starting ingest. The synthetic publishing lint covers a conflicting file endpoint and stale shell selectors with pruning
both enabled and disabled and checks the production endpoint, schema, owner and absence of `DATABASE_URL`.

**Review, 2026-12-23.** `--pristine` does not hold for a file with no variables: SOPS then leaves the parent
environment in place. SEC-025 plans to empty `secrets/prod.enc.env`, and the shell profile exports a
`DATABASE_URL`, so `ENV=prod` would have migrated and written to that database. The recipe now removes the
inherited URL before SOPS starts, and ingest stops because no database is configured. The lint covers it.

### SEC-036 — Request telemetry retains URL query values

**Severity:** Medium · **Status:** Fixed 2026-12-09, live since `v1.0.0` · **Where:** `apps/backend/src/telemetry.rs:69,84`, `apps/backend/src/http.rs:123`

**Finding and verification.** The INFO request event logs the whole percent-decoded `Referer`. Same-origin
referrers can include a previous page's query, so private search terms or tokens in a URL can reach CloudWatch.
At DEBUG, the default span in the locked `tower-http` 0.7.1 also writes the current `request.uri()`. An
in-process check of the real router found the referrer's synthetic query marker at INFO and DEBUG, and the
current request's marker only at DEBUG.

**Change and verification.** The access event now retains only the HTTP(S) referrer origin. Invalid or unsupported referrers
produce a dash. HTTP trace spans record the request method and path. The router test checks captured
INFO and DEBUG output for synthetic private URL components and checks the retained attribution origin.

### SEC-037 — Origin refusals log unverified viewer identity

**Severity:** Low · **Status:** Fixed 2026-12-09, live since `v1.0.0` · **Where:** `apps/backend/src/http.rs:113,124`, `apps/backend/src/telemetry.rs:64`

**Finding and verification.** The access logger extracts the viewer IP and geography before the origin gate
runs. A direct request that reaches the function and receives a 403 can therefore supply the identity recorded
in that event. An in-process request without the origin credential produced a 403 and an INFO record carrying
the supplied test IP and country. The impact is the integrity of request attribution.

**Change and verification.** The gate marks responses after successful secret verification, including during rotation. The access
logger uses that marker to include viewer IP and geography. Captured JSON from a refusal and from local
gate-disabled traffic omits those fields. A verified request retains them, including decoded geography.

### SEC-038 — The SDK logging ceiling can be overridden by a more specific filter

**Severity:** Low · **Status:** Fixed 2026-12-09, live since `v1.0.0` · **Where:** `apps/backend/src/telemetry.rs:25,35`

**Finding and verification.** SEC-025 intends a hard WARN ceiling for credential-related SDK targets. The
subscriber adds crate-level directives to the same `EnvFilter` as `RUST_LOG`. The locked `tracing-subscriber`
0.3.23 matches the most specific target first, so an operator's module-level setting can re-enable SDK
diagnostics. With the real subscriber, an INFO marker on a synthetic SDK module was suppressed under the normal
filter and emitted with a module-specific directive. A WARN control was emitted in both cases.

**Change and verification.** The subscriber intersects the operator filter with an independent target-level WARN ceiling. The
regression captures output from the production subscriber with a more specific SDK directive. It checks
that SDK WARN survives, SDK INFO and DEBUG are suppressed, and application DEBUG follows the operator level.

**Review, 2026-12-23.** The ceiling listed five crates and missed others that the SDK uses, such as
`aws_runtime` and `aws_sdk_sso`. No credential was found in their output at the locked versions. The ceiling
now covers every target that starts with `aws_`, so a crate that the SDK adds later is capped too.

### SEC-039 — Nothing on GitHub ran the regression tests

**Severity:** Medium · **Status:** Fixed in code 2026-12-23 · **Where:** `.github/workflows/working-tree.yml`,
`.github/working-tree/`, `Makefile`

**Finding.** GitHub ran the two dependency audits and nothing else, and those only when a manifest changed. The tests
behind SEC-004, SEC-005, SEC-012 and SEC-025 never ran there. The change that replaced `chrono` (SEC-031) reached
`v0.6.3` with the dependency audits run on it and none of the tests. The review inverted the origin gate's comparison:
the code compiled and `refuses_a_missing_or_wrong_header` failed, which GitHub would not have reported.

**Change.** One job, `working-tree`, runs on every pull request and every push to `main`, with no path filter. It calls
`make check` (lockfile, format, Clippy, the locked workspace tests with `ingest`, the wasm type check) and `make
security` (the publishing lint of SEC-033 and `cargo audit`). It has `contents: read`, no secrets and no persisted
checkout credentials, because it runs code from the pull request. A guard checks the branch name, except on a fork, the
title and each commit subject. The publishing workflow can call the same job for a tag. It replaces the
`security-checks.yml` of pull request #69, which ran the publishing lint and the tests.

**Verification.** `python3 .github/working-tree/guard.py check` passes locally with 73 tests, and actionlint accepts the
workflow. A telemetry test that failed locally stopped the whole command with a nonzero exit.

**Follow-ups.** The Playwright suite needs a database and stays local. No check builds the Docker image, so a pull
request that changes only the Dockerfile needs a local `docker build`.

### SEC-042 — Client text reached the database and the logs with no limit

**Severity:** Medium · **Status:** Fixed 2026-12-23, live since `v1.0.0` · **Where:** `apps/backend/src/http.rs`,
`apps/backend/src/telemetry.rs`, `crates/bc-blog/src/domain/model.rs`

**Finding.** Nothing limited a request body or a post slug. A slug that the database rejects was written whole to the
ERROR log, and JSON writes a control character as six bytes, so one request could write an event several times its own
size. The access log also recorded the user agent, the referrer and the path at any length, even on a request that the
origin gate refused. CloudWatch bills by volume. Measured on the release build of `8eff66e` with a local Postgres.

**Change.** Every route reads at most 16 KiB of body. The limit wraps the whole router, because `leptos_routes`
registers the server functions on routes of its own. One rule, `is_valid_slug`, allows 1 to 200 characters of `a-z`,
`0-9` and `-`. The reads apply it before any query and answer "not found", and the write refuses to store anything else.
The access log keeps at most 512 bytes of each value that the client controls, cut after decoding.

**Verification.** The five new tests failed on the previous code. They send an oversized body with and without a
declared length, slugs outside the rule to the page and to its `.md` variant, and 9,000-byte values in the method, path,
user agent, referrer and city. Each logged event stays under 16 KiB. The published site listed no post on 2026-12-23,
and the only file in `content/posts` fits the rule, so no public URL changes.

One new test hung in 7 of 25 runs. Leptos stops every resource in the process from loading while it lists the routes,
and the tests list them while other pages render. The server does it once, before it listens, so production was not
affected. `build_app` now lists them once per process, and 100 runs passed.

**Follow-ups.** The Lambda and CloudWatch side of the cost was not measured. A server function that gets too much body
with no declared length answers 500 instead of 413. The Lambda Web Adapter declares the length of an ordinary request.

### SEC-043 — A URL that the router cannot decode panicked its request

**Severity:** Low · **Status:** Fixed 2026-12-23, live since `v1.0.0` · **Where:** `apps/backend/src/http.rs`

**Finding.** `leptos_router` 0.8.10 decodes route parameters and query values twice and unwraps the UTF-8 result. A path
that is not UTF-8 after either round, or a query value that is not after the second, panicked its request task. The
client got no response, and neither the access log nor the trace layer recorded the request. Only that request failed:
the Lambda Web Adapter reported an invocation error, and the server and the requests around it carried on.

**Change.** A middleware answers 400 to those URLs. The router's first decoding of a query replaces invalid bytes, so a
Latin-1 query such as `?q=caf%E9` never panicked and is still served. Behind it, `CatchPanicLayer` turns any other panic
in a handler into an empty 500 that carries the security headers and reaches both logs. The server's release profile
unwinds, which the layer needs. The access log now uses the `percent-encoding` crate, already in the lock, in place of
its own decoder.

**Verification.** The tests failed on the previous code. Nine URLs in single and double encoding answer 400 with the
security headers and an empty body. Valid UTF-8, a Latin-1 query, a literal percent sign and a triple encoding are
served as before. A handler that panics inside the server's own middleware answers 500 with the security headers and is
logged.

The first version also refused Latin-1 queries, which production serves. A second review found it before the release.

**Follow-ups.** `leptos_router` 0.8.13 fixes the decoding but does not resolve with the pinned `wasm-bindgen`. When it
does, remove the 400 middleware, which also refuses a harmless `?q=50%25ab`. Keep `CatchPanicLayer`.

### SEC-044 — Refused asset requests left no log event

**Severity:** Low · **Status:** Fixed 2026-12-23, live since `v1.0.0` · **Where:** `apps/backend/src/telemetry.rs`

**Finding.** SEC-025 mounts the origin gate inside the access log "so a refusal is logged". The access log skipped
`/pkg/` and `/favicon.ico` before it knew the status, so a direct call to the Function URL on those paths got its 403
and left no event. The function's own log level also drops Lambda's per-invocation lines.

**Change.** The access log decides after the response. A request for an asset is logged when its status is 403, which only
the origin gate answers, or a server error. Served assets and the missing favicon stay out of the log.

**Verification.** The test failed on the previous code with an empty list. Through the real router it sends refused
requests to both paths, a served file and the missing favicon. The server error comes from a handler that panics inside
the same middleware, because no asset route fails on demand. Only the refusals and the error are logged.

### SEC-045 — A mistake in one post left production partly published

**Severity:** Low · **Status:** Fixed in code 2026-12-23 · **Where:** `apps/backend/src/bin/ingest.rs`

**Finding.** `ingest` migrated the database and then parsed and stored one file at a time. A mistake in a later file
stopped the run with the earlier ones already public. A change such as turning a post back into a draft could stay
unapplied behind it. Two files with the same slug overwrote each other, status included, and the run reported success.

**Change.** Every post is parsed, its slug checked against the rule of SEC-042, and a repeated slug refused, before the
database configuration is read. The error names the file, or both files. An empty content directory still applies the
migrations, which bootstraps a new database, and still never prunes.

**Verification.** On the previous code a malformed date and a repeated slug both reported the missing database
configuration, so the check came too late. Now each reports its file. Reading the posts is a function of its own that
never sees the database configuration. The first version of these tests ran all of `ingest`, and would have written two
test posts to any database that the shell named.

**Follow-ups.** The writes are not one transaction. A database error halfway still leaves part of the posts stored, and
running the command again repairs it.

### SEC-040 — The release build ran a `wasm-opt` that nothing verified

**Severity:** Medium · **Status:** Fixed 2026-12-23, live since `v1.0.0` · **Where:** `Dockerfile`

**Finding.** SEC-006 and SEC-014 extend the chain of custody to the cargo-leptos binary. cargo-leptos 0.2.46 then looks
for `wasm-opt` on the PATH and, when there is none, downloads it from a Binaryen release, checks no hash and runs it as
root. That happens before the server is compiled in the same step, as the `v0.6.3` log shows, so a replaced download
could change the binary that is published. GitHub reports that release as mutable and records no digest for its files.

**Change.** The builder installs `wasm-opt` from the same version of Binaryen, checked against a sha256 for each
architecture, before the application is copied in. cargo-leptos uses it because it is on the PATH. The last line of the
build fails if cargo-leptos downloaded a tool of its own. The version does not change, so neither does the bundle.

**Verification.** The tool stage builds for amd64 and arm64 and reports version 123. One changed digit in the hash stops
the build at `sha256sum`. The hashes match the files published beside each archive. The full image build is recorded in
SEC-046.

**Follow-ups.** `make leptos/build` and `cargo leptos build --release` on a workstation still download it once and keep
it in the user's cache. Install Binaryen first to avoid that. Dependabot cannot bump these hashes: move them with
cargo-leptos.

*2026-12-24:* the build no longer runs `wasm-opt` or cargo-leptos (SEC-057), so the pin and its hashes are gone.

### SEC-046 — Releases were built without `--locked`, by a floating compiler

**Severity:** Low · **Status:** Fixed 2026-12-23, live since `v1.0.0` · **Where:** `Dockerfile`, `Makefile`

**Finding.** The image build never passed `--locked`, although SEC-022 and SEC-024 said it did. cargo-leptos starts with an
unlocked `cargo metadata`, so a `Cargo.lock` that lags behind a manifest is rewritten with versions that no audit saw.
A `--locked` flag handed to cargo-leptos comes after that and accepts the new lock. The log of `v0.6.3` shows no such
change. The compiler floated too: `rust-toolchain.toml` names the `1.100` channel, and rustup downloaded its current
patch release during the build, whatever the pinned base image carries.

**Change.** `cargo metadata --locked` runs before cargo-leptos in the same step and stops the build when the lock does not
match. `make check` runs the same command, so a pull request fails first. `RUSTUP_TOOLCHAIN` selects the toolchain that
the base image already has, so the digest that Dependabot bumps decides the compiler. The two old statements are
corrected where they stand.

**Verification.** The production image builds on arm64. Its log shows no toolchain download, no change to the lock and no
`wasm-opt` download, so it covers SEC-040 as well. With one requirement raised and the lock left alone, the build stops
at the new line, "cannot update the lock file". The amd64 build of `v1.0.0` shows the same: both tools matched their
hashes, and nothing else was downloaded unchecked.

**Follow-ups.** A new Rust patch release now arrives with the base image's digest and no longer by itself. The dev image
still follows the channel.

### SEC-050 — Nothing watched the Lambda Web Adapter or the dev database image

**Severity:** Low · **Status:** Fixed in code 2026-12-23 · **Where:** `Dockerfile`, `docker-compose.dev.yml`,
`.github/dependabot.yml`

**Finding.** The adapter parses every request to the public Function URL before the origin gate sees it. Dependabot's Docker
parser reads `FROM` lines, and the adapter came in through `COPY --from`. ECR's scan reads the apk database and
`cargo audit` reads this repository's lock, so neither covers it. The dev database was the only image with no digest.

**Change.** The adapter is a build stage of its own, declared before the runtime so that the runtime stays the default
target. The dev database is pinned by the digest of its index, and Dependabot gains the `docker-compose` ecosystem.

**Verdict on adapter 1.1.0, the newest release.** `cargo audit` on its own lockfile reports 11 vulnerabilities. Those that
are in the shipped binary have no path that a visitor can reach:
- `serde_json` 1.0.149 (RUSTSEC-2026-0649, 0650, 0659): present. Lambda builds the event, and the adapter reads it into
  typed structures, so a visitor controls strings and not nesting.
- `url` 2.5.8 (RUSTSEC-2026-0592): present. Nothing in the adapter or its Lambda crates calls `origin()`.
- `tokio` 1.49.0 (RUSTSEC-2026-0386, unsound): present. No use of the affected constructors was found. Not every crate
  was searched.
- `rustls`, `rustls-webpki`, `h2`, `crossbeam-epoch`, `event-listener`: only in development or optional dependencies.

**Verification.** The image builds with the new stage, and its last stage is still the runtime.

**Follow-ups.** Dependabot reports new versions, not advisories. Review the verdict with the first adapter release after
1.1.0, which should carry the `serde_json` fix that upstream merged on 2026-12-11.

### SEC-041 — The release was built by a BuildKit image that nothing pinned

**Severity:** Medium · **Status:** Fixed 2026-12-23, live since `v1.0.0` · **Where:** `.github/workflows/publish-image.yml`

**Finding.** `setup-buildx-action` ran with no inputs and so pulled `moby/buildkit:buildx-stable-1`, a tag that moves. The
container is privileged, starts after the job assumes the AWS role, and compiles the image that is deployed. The tag
moved on 2026-12-10, the day after `v0.6.3`. The actions and base images were already pinned by digest (SEC-003,
SEC-006).

**Change.** The builder is BuildKit v0.35.2 by version and digest. That release is 13 days old and fixes nine advisories in
v0.35.1, which built `v0.6.3`.

**Verification.** A local builder created with the same option starts and reports v0.35.2. The release of `v1.0.0` pulled
the same digest.

**Follow-ups.** Dependabot does not read this pin. Check BuildKit in the Monday pass, beside `uv@` in `audit.yml`.

### SEC-049 — The AWS account id was printed in public release logs

**Severity:** Low · **Status:** Fixed 2026-12-23, live since `v1.0.0` · **Where:** `.github/workflows/publish-image.yml`

**Finding.** The registry host comes from a step output so that the id of the current account is never written in this
repository. The run printed it anyway: ten lines of the `v0.6.3` log and the build record, an artifact that any
signed-in user can download. The id is an identifier and not a credential (SEC-002 says the same of the role's ARN).

**Change.** `configure-aws-credentials` masks the id, and the build record is no longer uploaded.

**Verification.** The log of `v1.0.0` (run 51336823922) shows the registry host with the mask and has no 12-digit number.
The run left no artifact, and the deploy worked.

**Follow-ups.** The twelve build records from `v0.5.3` to `v0.6.3` and the old logs stay readable until they expire
after 90 days or the owner deletes them.

### SEC-047 — A release tag got AWS credentials before anything checked it

**Severity:** Low · **Status:** Fixed 2026-12-23, live since `v1.0.0` · **Where:** `.github/workflows/publish-image.yml`,
`scripts/verify_release_tag.sh`

**Finding.** SEC-008 made signed tags half of the release gate, but no step read the signature, the tag object or the
place of the commit on `main`. Nothing ran the tests or `cargo audit` on the tagged commit, and ECR's scan reads four
Alpine packages and none of the Rust crates. `v0.6.1` was built while the audit on `main` was red (SEC-027). `id-token:
write` was set for the whole workflow, so any job added later could have asked for the production token.

**Change.** Two jobs without AWS access run first. `verify-tag` requires an active tag ruleset, an annotated tag that
points at this commit and was signed under this name, a signature that GitHub verifies, and a commit on `main`. `checks`
calls the `working-tree` job of SEC-039, `cargo audit` included. Only `build-push` has `id-token: write`, and only after
both. No checkout keeps its credentials.

**Verification.** `make check/release` runs the script on six cases with a stand-in for GitHub. Against the real tags it
accepts `v0.5.0`, `v0.6.2` and `v0.6.3`, and refuses the unsigned `v0.4.3` and a commit that is not on `main`. In the
release of `v1.0.0`, `build-push` started only after both jobs had passed.

**Follow-ups.** A tag brings its own workflow file, so this stops mistakes and not an attacker who can create tags. The
rulesets of SEC-008 and SEC-054 decide who can. A crate that is yanked with no replacement now blocks a release. To
release anyway, add `[yanked] enabled = false` to `.cargo/audit.toml` with an entry here, and remove it afterwards.

### SEC-048 — A release that did not serve was reported as a success

**Severity:** Low · **Status:** Fixed 2026-12-23, live since `v1.0.0` · **Where:** `.github/workflows/publish-image.yml`,
`scripts/deploy_lambda.sh`

**Finding.** The deploy compared configuration values and moved `latest`. The server exits at startup when its
configuration, its secret or the database connection is missing, and no step or alarm would have noticed.

**Change.** After the update, the script waits two minutes, or five when the site hangs, for the home page to show the
tag and commit of this release (SEC-017). CloudFront keeps an origin error for ten seconds, so the attempts are spread
out. If the stamp does not appear, the function goes back to the image it ran before, the run fails and `latest` stays.
The script reads only the image URI, because the function's full configuration contains `ORIGIN_SECRET`. A second step
puts the image back when the run is cancelled while the script works.

**Verification.** `make check/release` runs eight cases with stand-ins for AWS and the site, among them a cached error,
the page of another release, a site that never answers and a restore that fails. Without the restore, three of them
fail. With the same stand-ins, stopping the script while it polled left the new image, and the second step put the old
one back. On `v1.0.0` the script saw the stamp on the site before `latest` moved. No real release has needed the restore.

**Follow-ups.** If the runner itself is lost during the check, nobody restores the image: do it by hand before the next
release, which would otherwise take the broken image as its previous one. The previous image has to work with the new
schema, because `make blog/publish` runs before the tag. After a rollback the version number is spent, since ECR's
version tags are immutable. Release the fix as the next one.

### SEC-051 — Rotating the secret files kept the old data key

**Severity:** Low · **Status:** Fixed in code 2026-12-23 · **Where:** `Makefile`

**Finding.** `make secrets-rotate` ran `sops updatekeys`, which wraps the existing data key for the new recipients. SOPS
keeps that key on every edit too. A removed recipient that saved the data key could therefore read every later version
of the file. SEC-002 names this target as the way to rotate. The recipient changed once, in `c4dc474`, which generated
new data keys by hand and had no entry here.

**Change.** For each file the target runs `sops rotate`, which makes a new data key, and then `updatekeys --yes`, which
wraps it for the recipients in `.sops.yaml` only. It stops at the first failure. In this order the old identity alone
can replace itself. `make security/lint` checks the order, the flag and the stop.

**Verification.** With disposable keys and synthetic files, the old key and the old wrapped data key opened a file
written after `updatekeys`, and failed on one written after the new target. The new recipient reads both files. A broken
first file stops the run and leaves the second untouched. The real files were not opened or changed. The first version
ran the two commands in the other order and asked first: declining still rewrote the file for the removed recipient, and
a machine that held only the old key stopped halfway.

**Follow-ups.** Rotation protects later versions only, because the history of this repository is public: after a
compromise, change the values too. `secrets/prod.enc.env` still holds the `DATABASE_URL` of the host destroyed on
2026-11-27, and SEC-025 planned to remove it.

### SEC-052 — Nothing stopped a plaintext secret from being committed

**Severity:** Low · **Status:** Fixed 2026-12-23 · **Where:** `.gitignore`, `.dockerignore`, `scripts/security_lint.py`,
GitHub → Settings → Advanced Security

**Finding.** `.gitignore` covered two names for a decrypted file. A `.env`, a decrypted copy under another name or an
age key would have been committed to a public repository without a warning. `.dockerignore` matched dotenv files only at
the root of the context, so `apps/backend/.env` reached a build layer. Secret scanning and push protection were off. The
review searched the full history and found no leaked secret.

**Change.** Everything under `secrets/` is ignored except `*.enc.env`, and so are dotenv, key and PEM files anywhere,
`prod.env` and `.envrc` included. The same names stay out of the image build. `make security/lint` checks thirteen such
names and that every value and comment in the tracked secret files is encrypted. Secret scanning and push protection are
on.

**Verification.** With the old rules the lint names twelve of the thirteen files. With a plaintext value in a tracked
secret file it names the variable and not the value, also when the file's name has a space or an accent. The settings
read back as enabled, with no open alert shortly after. GitHub does not show whether its first scan of the history had
finished.

**Follow-ups.** GitHub recognises tokens of known providers. It does not recognise a database URL or this repository's
post-quantum age keys, so the ignore rules are the control for those.

### SEC-053 — The README contradicted the security controls

**Severity:** Low · **Status:** Fixed 2026-12-23 · **Where:** `README.md`, `CLAUDE.md`, `docker-compose.yml`

**Finding.** The README described the deployment that was retired in November. It said that CI holds the age private key
(SEC-002 deleted it), that the server migrates at startup (SEC-025 made `ingest` the only migrator) and that publishing
opens an SSH tunnel. Someone following it could tag a release before its migration had run. It installed cargo-leptos
with no version, and the current one downloads tools that SEC-014 keeps out of the build. It also said that the CI role
can push images "and nothing else", while the role can update the function's code, which is a deploy.

**Change.** The README describes the current deployment, the order of a migration and its release, the pull request flow
and what the CI role can do, reading `ORIGIN_SECRET` included. `CLAUDE.md` no longer says that the CI role can write to
the database. `docker-compose.yml` names the dev database, without which the image stopped at startup. Both files pin
cargo-leptos to the Dockerfile's version and name the tools that it would otherwise download without a check.

**Verification.** A search for the retired terms finds none in the README. cargo-leptos 0.2.46 installs from source on
macOS with Rust 1.100.1. The image starts from the compose file and reaches a local Postgres.

### SEC-054 — `main` was unprotected and an administrator could move a release tag

**Severity:** Low · **Status:** Fixed 2026-12-23 · **Where:** GitHub → Settings → Rules, `.github/`

**Finding.** `main` had no rule: direct pushes, force pushes and merges with failed checks all worked, and one pull request
was merged on 2026-12-07 while the audit was red. `protect-release-tags` (SEC-008) lets an administrator bypass all of
it, so a published tag could be moved or deleted. Its pattern `v*` stops at a slash, so nested tags were outside it.

**Change.** Applied on 2026-12-23:
- `Protect main` (30294471), with no bypass: a pull request with resolved threads, no deletion, no force push. Once
  `working-tree` had passed on `main`, it became a required check on an up-to-date branch, accepted from GitHub Actions
  only.
- `Lock release tags` (30294466), with no bypass: nobody moves or deletes a `v*` tag.
- `protect-release-tags` (21245040) also covers nested tags. Its id, its three rules and `refs/tags/v*` stay, because the
  release tooling in personal-infra checks them.
- Templates, `CODEOWNERS` and a guard for branch names, titles and commits (SEC-039).

**Verification.** The three rulesets were read back from the API after each change. No tag was moved to test them.

**Follow-ups.** An administrator's token can still edit the rulesets. With one maintainer no review is required. Don't
require `cargo-audit` or `uv-audit`: their path filters skip most pull requests, which would then wait forever.

### SEC-055 — A GitHub Pages site from 2025 was still published

**Severity:** Low · **Status:** Fixed 2026-12-23 · **Where:** GitHub → Settings → Pages

**Finding.** `v0.0.4` published the site to GitHub Pages on 2025-10-22, and that was its last deployment. GitHub still
listed the site and the `github-pages` environment as active. No workflow updated them, and what `v0.0.4` published had none
of the current headers or fixes. It had no custom domain and no path to AWS.

**Record.** Read from the API on 2026-12-23, before anything was deleted:
- Last deployment: id 3190983980, tag `v0.0.4`, commit `205c9fc8a2ebf835086bab8047086c61b239804c`, 2025-10-22 21:31 UTC,
  successful, by the owner. Its workflow run (18730426690) is no longer on GitHub.
- The environment held 27 deployments, from 2024-10-18 to that one, all by the owner. It had no secrets and no variables,
  only two deployment policies (branch `main`, tags `v*.*.*`).
- The API reported the site as built, but `https://kenesparta.github.io/kenesparta.dev/` already answered 404 on every
  path tried.

**Change.** On 2026-12-23 the owner asked for it (issue #68). The site was unpublished and the environment deleted, in that
order.

**Verification.** The API answers 404 for the site and lists no environment, and the repository reports `has_pages: false`.
`https://kenesparta.dev/`, which CloudFront serves, still answers 200.

**Follow-ups.** None. Right after the deletion the API still returned the 27 deployment records, with the last one marked
inactive. They hold nothing private.

### SEC-056 — The week's action pins, crates, Playwright and dev database

**Severity:** Low · **Status:** Fixed in code 2026-12-23, first used by the next release · **Where:** `.github/workflows/`,
`Cargo.lock`, `apps/backend/end2end/`, `docker-compose.dev.yml`

**Finding.** Four Dependabot PRs were open. Two of the actions run in the release job, next to the AWS session, and one PR
moves the dev database to a new major version.

**Change.**

| Pin | From | To | Published | PR |
|---|---|---|---|---|
| `taiki-e/install-action` | v2.90.11 | v2.91.2 `796b71f4` | 2026-12-15 | #50 |
| `aws-actions/configure-aws-credentials` | v6.3.1 | v6.3.3 `78968351` | 2026-12-15 | #50 |
| `aws-actions/amazon-ecr-login` | v2.2.0 | v2.2.1 `4e2d8e39` | 2026-12-11 | #50 |
| `tokio` | 1.54.1 | 1.54.2 | 2026-12-11 | #78 |
| `tracing-subscriber` | 0.3.23 | 0.3.24 | 2026-12-14 | #78 |
| `aws-config` | 1.13.2 | 1.13.3 | 2026-11-17 | #78 |
| `playwright` | 1.65.3 | 1.66.0 | 2026-12-10 | #79 |
| `postgres` (dev database) | 18-alpine | 19-alpine `6b82e2d3` | 2026-12-17 | #80 |

`aws-config` brings eight more AWS crates and `indexmap` 2.15.0. The changes are byte for byte those of the four PRs.

**Verification.**

- Actions: every SHA is the commit its upstream tag names. `install-action` still installs `cargo-audit` 0.23.0 and
  `uv` 0.12.19, with the same checksums. In the two AWS actions the OIDC, assume-role, export, masking and `registry`
  code is unchanged. Their `dist/` was compared with the source and the locked npm packages, not rebuilt.
- Crates: the 12 archives match the crates.io index and their upstream source. None is yanked, has a build script or has an
  advisory. `aws-smithy-types`, `-runtime-api`, `-schema` and `-http-client` were one day old. The week-old rule does not
  cover crates (SEC-019), so they were compared with the release commit in smithy-rs. Not every new line was read.
- Logs: `tracing-subscriber` 0.3.24 can add the sources of an error to a span field. No span here records an error, and
  the captured-log tests of SEC-036 to SEC-038 pass.
- Playwright: the lock matches PyPI, and the attestation of the macOS wheel names Microsoft's release workflow.
- PostgreSQL 19.0 is the final release of 2026-11-19, from Docker's official image. The migration and `ingest` ran on it
  twice with the same result. It refuses a volume made by 18 and leaves its data unchanged, and 18 refuses one made by 19.
- `make check` and `make security` pass. The production image, built for arm64 with these versions, passed all 21 end-to-end
  tests against PostgreSQL 19 with a published post.

**Follow-ups.**
- No pull request runs the two AWS actions, and no test signs in to AWS. On the next release, check the role step, both ECR
  logins and that the account id is still masked. `make blog/publish` is the first use of the SSO login with these crates.
- `dsql.rs` asks for `BehaviorVersion::latest()`, so a lock change alone can change SDK defaults. Here it only adds a
  5-minute read timeout to the SSO and STS clients. Review credential refresh when `aws-runtime` or
  `aws-credential-types` moves.
- `tracing-serde` 0.2.1 extends error sources to log events. Check for errors logged as values when it is proposed.
- #34, #38 and #49 moved Playwright from 1.64.1 to 1.65.3 with no entry here.

### SEC-057 — The pages needed scripts that the site did not

**Severity:** Low · **Status:** Fixed in code 2026-12-24, first used by the next release · **Where:**
`apps/backend/src/markup.rs` (new), `security.rs`, `http.rs`, `app.rs`, `app/api.rs`, both Dockerfiles, `Makefile`, the
e2e suite

**Finding.** Every page loaded a WebAssembly bundle that took it over, though nothing on the site is interactive. For that
bundle the policy of SEC-004 allowed a nonce, the site's own scripts and `'wasm-unsafe-eval'`, `/api` answered public
server functions, and the release build ran cargo-leptos, `wasm-opt` and a second compile target. The pages also named
the framework in comments, ids and paths.

**Change.**
- The server sends finished HTML and no script. The `hydrate` build, `/api` and the client crates are gone. `/api/*` is an
  ordinary 404.
- The policy of a page has no script source, and `default-src 'none'` refuses every script: `default-src 'none';
  style-src 'self'; img-src 'self' https://cdn.kenesparta.dev; font-src https://cdn.kenesparta.dev; base-uri 'none';
  form-action 'none'; frame-ancestors 'none'`. It is a constant, so there is no nonce. It goes on every HTML response,
  and the other headers and the fallback policy of SEC-004 do not change. JSON-LD blocks are data, which the policy does
  not concern.
- `markup::plain_html` removes the framework's two placeholders and what follows the last `</html>`. The text and the
  comments of a post stay.
- The text of `<title>` is escaped. `leptos_meta` writes it as it is, so a post title with `</title>` in it ended the
  element. Only the author writes titles.
- The build is `cargo build --locked`, in the pinned image and with no other tool. This retires the cargo-leptos pin of
  SEC-006 and SEC-014 and the `wasm-opt` pin of SEC-040. SEC-046 needs no separate lockfile check now. No version in
  `Cargo.lock` moved.
- The stylesheet moved from `/pkg/` to `/assets/`, still with a content hash and a year of cache. The access log treats
  `/assets/` as SEC-044 treated `/pkg/`.

**Verification.**
- `make check` (89 Rust tests) and `make security` pass. The router tests fail a page that holds a marker, a comment or a
  script that is not JSON-LD, and they check the exact policy, the length and `HEAD`. One post holds `<!>`, `</html>`,
  `</title>` and a comment in its fields, and all of it survives.
- An early version of this change lost the title, the canonical link and the share tags of some posts, because the awaited
  part of the page ran outside the context of its request. A test now sends 200 requests at once on several threads. It
  failed on that version. The image then answered 600 requests, 24 at a time, with the same page.
- The production image, built for arm64, passed the 37 end-to-end tests in Chromium, Firefox and WebKit, with a published
  post and a draft. They load each page under the enforced policy, see no script or fetch, and see an injected inline
  script refused.
- Compared with the live site, or with the previous commit for the blog: the same HTML except for the markers, the scripts
  and the escaped title, and the same pixels at two widths in the three browsers except for the release stamp.

**Follow-ups.**
- personal-infra names `/pkg/*` as the path the edge may cache for this site. Until it says `/assets/*`, the stylesheet
  comes from the function each time. The browser still keeps it for a year.
- The `wasm-bindgen` pin that held `leptos_router` back (SEC-043) is gone. Trying 0.8.13 is a separate change.
- A Markdown table with column alignment gets inline styles, which `style-src 'self'` refuses, as it did before. The
  columns show unaligned.

## Open findings

**Pending on 2026-12-23:** none.

SEC-026 closed with `v0.6.2`, and SEC-024 with SEC-028. Every finding of the 2026-08-23 audit
(SEC-001 … SEC-012) plus SEC-013 … SEC-016 and SEC-018 … SEC-032 is Fixed above, and SEC-017 is
Accepted.

Two things are *tracked but not findings against this repository*, both recorded in full on their
entries: `typst-resume`'s OIDC trust lists only the plain subject spelling and will break opaquely
if GitHub switches it to the immutable form (SEC-013 follow-up, fixed in personal-infra, not
here); and `paste`/`proc-macro-error2` remain `unmaintained` warnings arriving through leptos
(SEC-007). New findings get the next id and start here until fixed or accepted.

### Remediation plan for the 2026-12-08 review

1. **Publishing safeguards implemented on 2026-12-09.** SEC-033 through SEC-035 have regression coverage in
   `make security/lint` and the partial-inventory Rust test.
2. **Telemetry protections implemented on 2026-12-09.** SEC-036 through SEC-038 are covered by captured
   JSON from the real router and subscriber at INFO and DEBUG.
3. **CI regression checks implemented on 2026-12-23.** SEC-039 runs them on every pull request.

**Lint verification.** The publishing lint passed on a temporary copy with the three recipe fixes. Negative
fixtures detected exposed build credentials, incorrect prune flags in either direction, a stale DSQL selector,
a wrong publishing cluster and removal of the Cargo lock flag. All publishing tools and credentials in these
recipe checks were stand-ins.

**Review baseline.** Application and release code at `2018609`. Clippy passed with warnings denied. All 71 Rust
tests including doctests passed with `cargo test --locked --workspace --features backend/ingest`.
The tests include the origin gate, CSP nonce, draft visibility and opaque client errors.
`cargo audit --deny yanked --deny unsound` passed with the existing
maintenance warnings for `paste` and `proc-macro-error2`. The frozen uv audit found no known vulnerabilities
in 11 packages. Production data, logs and IAM were outside this repository review.

## Supply-chain verification record — 2026-08-23

Conclusion: **no evidence of a supply-chain compromise.** Recorded here so the
checks can be repeated, and so the next audit knows what was already covered.

- **Cargo.lock** — 373 third-party crates, all `registry+https://github.com/rust-lang/crates.io-index`, no git/path/http sources. **373/373 checksums match the live crates.io sparse index** (`index.crates.io/<prefix>/<name>`, `cksum` field). 343/343 locally cached `.crate` archives (`~/.cargo/registry/cache`) hash to the lockfile checksum (cargo never re-hashes an already cached archive, so this is the only check that catches a tampered local cache). Across all seven commits that ever touched `Cargo.lock` (2025-10-20 → 2026-08-01), no `(name, version)` ever changed checksum, and no commit changed the lockfile without a matching `Cargo.toml` change. `sqlx-sqlite`/`ring` appear in the lockfile only through optional features and are in neither the `ssr` nor the `ingest` build graph.
- **Build scripts** — all 54 `build.rs` in the locked graph were read: `rustc --version` probes, `aws-lc-rs` reading its own feature variables, `ring`'s Windows-only nasm call, `wasm-bindgen-shared` running `git rev-parse`. Nothing opens sockets or reads credentials.
- **cargo audit** — 0 vulnerabilities; 4 warnings (see SEC-007).
- **pnpm** (`apps/backend/end2end`) — 7 packages, 7/7 `sha512` integrity values match `registry.npmjs.org`; none on the 2025 npm compromise lists (`chalk`/`debug`/Shai-Hulud, `nx`, `eslint-config-prettier`).
- **Git history** — 93 commits, a single author, every commit signed and reported `verified: true, reason: valid` by GitHub (31 show `E` locally only because the older key and GitHub's web-flow key are not in the local keyring). Local `main` == `origin/main` (the Codeberg mirror was 3 commits behind).
- **GitHub** — public repo, 1 collaborator (owner), 0 webhooks, 0 deploy keys, default workflow token permission `read`; all 35 workflow runs in history were triggered by the owner.
- **GHCR** — `:latest` digest equals `:v0.4.3` (`sha256:f09e74fb21855f38c3b49dfd72e4ff29ccab0f49aaf402b782538b3fa5091aaa`), image created 6 minutes after that tag's workflow run, `USER nonroot`, buildx provenance attestation attached, labels/env/cmd as expected. Three SHA-named tags (`0f8fa66…`, `b904879…`, `3a16452…`) are leftovers of the July pipeline iterations and map to real commits. *(2026-10-28: images now publish to private ECR — personal-infra spec AD-15 — and GHCR receives no new pushes, so a repeat of this check runs against the ECR repository `kenespartadev`.)*
- **Application code** — all SQL parameterised; the trailing-slash open-redirect fix confirmed live (`//evil.com/` → `Location: /evil.com`); JSON-LD `<` escaping correct; drafts gated by slug and by the `.md` endpoint; `unsafe_code = "forbid"` on every crate; `content/posts` contains no raw HTML/script.
