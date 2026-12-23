# kenesparta.dev

Personal portfolio website built with Leptos (Rust full-stack web framework). It runs as an AWS Lambda function
behind CloudFront. `CLAUDE.md` has the full architecture notes, and `SECURITY.md` records every security decision.

## Tech Stack

- **Frontend/Backend**: [Leptos 0.8.0](https://leptos.dev/) - Full-stack Rust framework with SSR and hydration
- **Web Server**: [Axum 0.8.0](https://github.com/tokio-rs/axum) - Rust web framework
- **Compression**: tower-http with Brotli and Gzip support
- **Styling**: plain CSS — `style/parts/*.css` concatenated into `style/main.css` by `make css` (no Sass), minified by cargo-leptos via lightningcss
- **Testing**: Playwright (Python, pytest-playwright via uv) for end-to-end tests
- **Database**: Aurora DSQL in production, PostgreSQL locally, through SQLx. Posts are Markdown files in `content/posts/`
- **Secrets**: [sops](https://github.com/getsops/sops) + [age](https://github.com/FiloSottile/age), encrypted dotenv files under `secrets/` for local tooling
- **Infrastructure**: Terraform in the separate repository `personal-infra`
- **CI/CD**: GitHub Actions. Every pull request is checked, and a version tag builds, scans and deploys the image

## Architecture

```
Internet
   ↓
Route 53 (kenesparta.dev apex ALIAS)
   ↓
CloudFront (HTTPS, ACM certificate, adds the origin secret)
   ↓
Lambda function URL  ←  image from the private ECR repository `kenespartadev`
   ↓
Lambda Web Adapter → Leptos app (Axum)  →  Aurora DSQL (IAM tokens, read only)
```

The function URL is public. The server answers 403 to a request that did not come through CloudFront.

## Prerequisites

### Required Tools

- **Rust**: rustup reads the version, the wasm target and the components from `rust-toolchain.toml`
- **cargo-leptos 0.2.46**: `cargo install cargo-leptos --version 0.2.46 --locked`. It has to match the Dockerfile. Newer
  versions download the wasm-bindgen CLI without checking it. `make dev/up` needs no local install
- **Binaryen** (release builds on the host only): `brew install binaryen`. Without it cargo-leptos downloads `wasm-opt`
  and does not check it
- **cargo-audit** (for `make security`): `cargo install cargo-audit --locked`
- **sops + age** (secrets): `brew install sops age`

### For Infrastructure Management

Terraform and the AWS setup live in `personal-infra`. Publishing posts from here needs its checkout beside this one, an
AWS SSO session, Terraform and `jq`.

### For Testing

- **uv**: runs the Playwright suite (it installs Python 3.14 and the locked dependencies itself)
- **Playwright browser**: `cd apps/backend/end2end && uv run --locked playwright install chromium`

## Getting Started

### Local Development

The easy path (app + PostgreSQL, hot-reload):

```bash
make dev/up
```

Or on the host (needs the dev database running: `docker compose -f docker-compose.dev.yml up -d postgres`):

```bash
make css   # once in a new clone, and after editing style/parts/
sops exec-env secrets/dev.enc.env 'sh -c "cd apps/backend && cargo leptos watch"'
```

This starts the development server with hot-reload at http://localhost:3000.
The app requires `DATABASE_URL` and fails fast without it — `make dev/up` sets
it, and `sops exec-env` injects it from the encrypted dev secrets.

### Building for Production

```bash
make leptos/build   # the CSS bundle, then cargo leptos build --release
```

Output:
- Binary: `target/release/backend`
- Site assets: `target/kdevsite/`

### Running Tests

```bash
make css
cd apps/backend

# Debug mode
cargo leptos end-to-end

# Release mode
cargo leptos end-to-end --release
```

`cargo leptos end-to-end` starts the server and runs `uv run --locked pytest` in `end2end/`
(it needs `DATABASE_URL`, like the dev server). Against a server that is already running:

```bash
cd apps/backend/end2end
uv run --locked pytest                      # chromium, headless
uv run --locked pytest --headed -k blog     # watch a subset
uv run --locked pytest --browser firefox    # after `playwright install firefox`
```

## Secrets (sops + age)

Secrets live encrypted in the repo (`secrets/dev.enc.env`, `secrets/prod.enc.env`,
dotenv format) and are safe to commit. Encryption uses [sops](https://github.com/getsops/sops)
with an [age](https://github.com/FiloSottile/age) key that stays **outside** the repo.

One-time setup on a new machine:

```bash
brew install sops age
mkdir -p ~/.config/sops/age && age-keygen -o ~/.config/sops/age/keys.txt
# add the printed public key to .sops.yaml, then run `make secrets-rotate` on a machine that can decrypt the files
```

> **macOS note**: sops' default age key path on macOS is
> `~/Library/Application Support/sops/age/keys.txt`. The Makefiles export
> `SOPS_AGE_KEY_FILE=~/.config/sops/age/keys.txt`; add the same export to your
> shell profile for bare `sops` commands.

Day-to-day:

```bash
make secrets          # edit dev secrets in $EDITOR (re-encrypts on save)
make secrets-prod     # edit prod secrets
make secrets-view ENV=prod   # print decrypted secrets
make secrets-rotate   # new data keys, after changing recipients in .sops.yaml
```

Removing a recipient protects later versions only. The history of this repository is public, so also change every value
that a compromised key could read.

The encrypted dotenv files supply `DATABASE_URL` to local tooling. Production has no database password: the function
connects to Aurora DSQL with an IAM token. The age private key stays on the developer's machine, and neither CI nor AWS
ever gets it.

## Writing Blog Posts

Posts are Markdown files under `content/posts/` with TOML frontmatter between
`+++` fences:

```markdown
+++
title = "My Post"
summary = "One-line summary shown on the blog card."
date = "2026-07-21T00:00:00Z"        # RFC 3339; becomes created_at/published_at
tags = ["rust"]                      # optional, default []
status = "published"                 # optional, default "draft" (not public)
# author = "Ken Esparta"             # optional, this is the default
# slug = "my-post"                   # optional, defaults to the file stem; a-z, 0-9 and "-"
+++

Markdown body (tables, footnotes and strikethrough enabled)...
```

Publish with the ingest CLI — it renders Markdown → HTML (pulldown-cmark) and
upserts each post **by slug** (idempotent; `post_id` and `created_at` are
preserved, so URLs never break):

```bash
make blog/ingest             # into the dev database
make blog/publish            # into PRODUCTION
```

`ingest` is the only thing that applies database migrations. The server never does. A release that needs a new migration
therefore needs `make blog/publish` **before** its tag.

Both targets compile the locked ingest binary with only toolchain and build paths
in its environment. `blog/ingest` uses the SOPS file’s `DATABASE_URL` and
discards DSQL selectors from both the shell and the file.
Only an exact `PRUNE=1` enables pruning. A directory-enumeration error aborts
ingest before it connects to the database. `blog/publish` selects the Aurora DSQL cluster
from `../personal-infra` and connects as `blog_owner` using the SSO profile.

Run `make security/lint` to check which credentials reach the compiler, which
database each recipe selects, and when it enables pruning. The check uses
Python 3.9+, GNU Make and synthetic inputs in a temporary directory. An open
violation produces a nonzero exit. See the [findings and remediation plan](SECURITY.md#remediation-plan-for-the-2026-12-08-review).

## Docker

### Build Image

```bash
docker build -t kenespartadev .   # build context is the workspace root
```

### Run Container

```bash
docker run -p 127.0.0.1:3000:3000 -e DATABASE_URL=postgres://… kenespartadev
```

The server stops at startup without a database. `127.0.0.1` keeps the port off the local network.

The multi-stage Dockerfile:
1. **Builder**: Uses `rust:1.100` on Alpine, installs cargo-leptos and `wasm-opt` from pinned hashes, builds the release binary against musl
2. **Runtime**: `scratch` with musl, libgcc and the CA bundle (no shell, no OpenSSL), runs as non-root user

## Infrastructure

Everything in AWS is defined in the separate repository `personal-infra`: DNS, the certificate, CloudFront, the function
and its URL, the DSQL cluster and its backups, ECR and the role that CI assumes. This repository builds the image and
deploys it, and holds no Terraform.

## Project Structure

```
.
├── content/
│   └── posts/              # Blog posts: Markdown + TOML frontmatter (source of truth)
├── crates/
│   ├── utc-time/           # UTC date-times, in place of chrono
│   ├── shared-kernel/      # Cross-cutting types (DomainError, Datetime, PostUuid)
│   └── bc-blog/            # Blog Bounded Context (domain + application, no runtime/IO)
├── apps/
│   └── backend/           # Leptos app (SSR + hydrate) + all adapters
│       ├── src/           # main.rs, lib.rs, app/ (UI), persistence/, composition.rs, http.rs
│       ├── src/bin/       # ingest.rs (markdown → Postgres CLI, feature `ingest`)
│       ├── migrations/    # SQLx migrations (embedded in the binary)
│       ├── style/         # parts/*.css (source) → main.css (via make css)
│       ├── public/        # Static assets
│       └── end2end/       # Playwright tests (Python, pytest + uv)
├── secrets/               # sops/age-encrypted dotenv files (safe to commit)
├── .sops.yaml             # sops creation rules (age recipients)
├── Dockerfile             # Multi-stage build (builds from apps/backend)
├── scripts/               # Release and publishing safeguards, with their tests
├── .github/               # Workflows, the working-tree guard, templates, CODEOWNERS
└── Makefile               # Build shortcuts
```

## CI/CD Pipeline

**Every pull request and every push to `main`** runs `working-tree.yml`: the lockfile check, format, Clippy, the tests, the
wasm build, the publishing safeguards and `cargo audit`. Run the same locally with
`python3 .github/working-tree/guard.py check`. Branches are `type/kebab-case`, and titles and commits are
`type(scope): summary`.

**A signed `vX.Y.Z` tag on `main` is a production deploy.** `publish-image.yml`:

1. refuses a tag that is not annotated, signed and on `main`, and runs the checks above on its commit
2. builds the image and pushes it to the private ECR repository
3. stops if ECR's scan reports a critical or high finding
4. points the function at the pushed digest and waits for the home page to show the new version
5. restores the previous image if it does not, and moves `latest` only if it does

```bash
git tag -s v1.0.0 -m v1.0.0 && git push origin v1.0.0   # -s signs, or creates no tag
```

`audit.yml` audits the Rust and Python locks every week and on each change to them. Actions are pinned to commit SHAs,
and Dependabot proposes updates.

### Required Secrets

One: `AWS_ECR_PUSH_ROLE_ARN`, the ARN of the IAM role `github-actions-ecr-push-kenespartadev`. It is not a credential.
The workflow trades its GitHub OIDC token for a short session on that role, whose trust accepts only this repository's
`v*` tags. The role can push to the `kenespartadev` ECR repository **and deploy**: it can update the code of the `blog`
function, and that code runs with the function's own read access to the posts. It can also read the function's
configuration, `ORIGIN_SECRET` included, so rotate that secret after a compromised release session. One-time setup:

```bash
cd ../personal-infra && make output NAME=ecr_push_role_arns   # the kenespartadev entry
gh secret set AWS_ECR_PUSH_ROLE_ARN -R kenesparta/kenesparta.dev   # paste the ARN
```

Never re-create the old `AWS_ROLE_ARN` and `SOPS_AGE_KEY` secrets (see `SECURITY.md`, SEC-002).

## Routes

The application uses leptos_router with the following routes:

- `/` - Home page
- `/about` - About page
- `/blog` - Blog (list of published posts)
- `/blog/:slug` - Blog post detail
- `/experience` - Experience timeline
- `/projects` - Projects showcase

Navigation bar is conditionally rendered on all pages except home.

## Compression

Application-level compression via tower-http:
- **Brotli**: Primary compression (best ratio)
- **Gzip**: Fallback for older browsers
- **Automatic**: Detects client capabilities

Compression applies to:
- HTML, CSS, JavaScript
- JSON, XML responses
- Text files, SVG images

## Development Notes

### Leptos Configuration

From `Cargo.toml`:
- Output name: `kenespartadev`
- Site root: `target/kdevsite`
- Site address: `0.0.0.0:3000`
- Reload port: 3001 (hot-reload)
- Style file: `style/main.css`

### Feature Flags

- `ssr`: Server-side rendering (Axum, tokio, leptos_axum, tower-http, SQLx)
- `hydrate`: Client-side hydration (WASM, wasm-bindgen)
- `ingest`: the `ingest` bin (`ssr` + pulldown-cmark + toml); excluded from the server build via `required-features`

## License

This project is personal portfolio code. Feel free to reference the architecture and setup patterns.

## Contributing

This is a personal portfolio project, but feel free to open issues for bugs or suggestions.
