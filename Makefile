.PHONY: dev/up dev/down dev/build dev/restart dev/logs dev/shell dev/clean css leptos/build \
        secrets secrets-prod secrets-view secrets-rotate blog/build blog/ingest blog/publish cdn/upload

STYLE_DIR := apps/backend/style

# Secrets: sops + age. ENV selects the file (dev|prod).
ENV ?= dev
SECRETS := secrets/$(ENV).enc.env
# sops' default age key path on macOS is ~/Library/Application Support/...;
# we keep the key at the XDG path, so point sops (and Terraform) at it.
export SOPS_AGE_KEY_FILE ?= $(HOME)/.config/sops/age/keys.txt

# Development commands
dev/up: ## Start development environment with hot-reload
	docker compose -f docker-compose.dev.yml up

dev/down: ## Stop development environment
	docker compose -f docker-compose.dev.yml down

dev/build: ## Rebuild development Docker image
	docker compose -f docker-compose.dev.yml build

dev/restart: ## Restart development environment
	docker compose -f docker-compose.dev.yml restart

dev/shell: ## Open shell in development container
	docker compose -f docker-compose.dev.yml exec leptos-dev /bin/bash

dev/clean: ## Remove development volumes and containers
	docker compose -f docker-compose.dev.yml down -v

prod/run:
	docker compose up -d

# Styles: concatenate style/parts/*.css (the source) into the single main.css
# bundle cargo-leptos serves. main.css is GENERATED — edit files in parts/.
# Run this after editing a part; cargo-leptos watches main.css, not the parts.
css: ## Rebuild the CSS bundle from style/parts/*.css
	@printf '/* GENERATED from style/parts/ by "make css" - do not edit; edit the parts. */\n\n' > $(STYLE_DIR)/main.css
	@cat $(STYLE_DIR)/parts/*.css >> $(STYLE_DIR)/main.css
	@echo "Rebuilt $(STYLE_DIR)/main.css from parts/"

leptos/build: css
	cd apps/backend && cargo leptos build --release

## secrets:       edita los secretos de dev con el editor ($$EDITOR), re-cifra al guardar
secrets:
	@sops secrets/dev.enc.env

## secrets-prod:  edita los secretos de prod
secrets-prod:
	@sops secrets/prod.enc.env

## secrets-view:  muestra los secretos descifrados en stdout (ENV=dev|prod)
secrets-view:
	@sops -d $(SECRETS)

## secrets-rotate: destinatarios de .sops.yaml y data key nuevos (tras añadir/quitar una public key age)
# `updatekeys` alone keeps the data key, so a removed recipient that saved it
# could still read later versions (SEC-051). In this order the old identity is
# enough to replace itself. `--yes`: sops reports success when it is told no.
# If a key was compromised, change the secret values too: the history of this
# repository is public.
secrets-rotate:
	@for file in secrets/dev.enc.env secrets/prod.enc.env; do \
	  sops rotate --in-place "$$file" && sops updatekeys --yes "$$file" || exit 1; \
	done

# SEC-001/033: dependencies compile before runtime credentials are supplied.
# Start with an empty environment and forward only toolchain and build paths.
INGEST_BIN := $(or $(CARGO_TARGET_DIR),target)/debug/ingest

override ingest_prune :=
ifeq ($(PRUNE),1)
override ingest_prune := --prune
endif

## blog/build:    compila el CLI de ingest sin ningún secreto en el entorno (SEC-001)
blog/build:
	env -i PATH="$$PATH" HOME="$$HOME" \
	  $${CARGO_HOME:+"CARGO_HOME=$$CARGO_HOME"} \
	  $${RUSTUP_HOME:+"RUSTUP_HOME=$$RUSTUP_HOME"} \
	  $${CARGO_TARGET_DIR:+"CARGO_TARGET_DIR=$$CARGO_TARGET_DIR"} \
	  $${TMPDIR:+"TMPDIR=$$TMPDIR"} \
	  cargo build --locked -p backend --no-default-features --features ingest --bin ingest

## blog/ingest:   renderiza content/posts/*.md y hace upsert en la BD local
##                PRUNE=1 borra además los posts de la BD sin archivo .md (espejo exacto)
# `env -u`: sops hands an empty --pristine environment to the shell as the whole
# parent environment, so a file with no variables would select whatever database
# the shell profile exports (SEC-035).
blog/ingest: blog/build
	env -u DATABASE_URL sops exec-env --pristine "$(SECRETS)" \
	  'unset DSQL_ENDPOINT DSQL_USER DSQL_SCHEMA; exec "$(INGEST_BIN)" content/posts $(ingest_prune)'

## blog/publish:  publica los posts en PRODUCCIÓN (Aurora DSQL, personal-infra §5.22)
##                Aplica las migraciones pendientes y hace upsert de content/posts.
##                Sin secretos ni túnel: el token IAM se firma con tu perfil SSO
##                y se conecta como blog_owner (mapeado a tu rol por
##                `make dsql/roles` en personal-infra). PRUNE=1 también borra.
# The endpoint and the SSO profile are read from personal-infra, the repository
# that owns them, so neither is written here: the profile name carries the
# account id (SECURITY.md SEC-025). The binary is still built first with no
# secret in its environment (blog/build, SEC-001), and runs with DATABASE_URL
# unset so a stray shell variable cannot redirect it.
PUBLISH_INFRA   ?= ../personal-infra
PUBLISH_PROFILE ?= $(shell sed -n 's/^export TF_VAR_aws_sso_profile=//p' $(PUBLISH_INFRA)/terraform/.env 2>/dev/null)

blog/publish: blog/build
	@test -n "$(PUBLISH_PROFILE)" || { echo "no SSO profile: $(PUBLISH_INFRA)/terraform/.env not found"; exit 1; }
	@endpoint="$$(terraform -chdir=$(PUBLISH_INFRA)/terraform output -json dsql_endpoints | jq -r '.blog // empty')"; \
	test -n "$$endpoint" || { echo "no DSQL endpoint for blog in $(PUBLISH_INFRA)'s outputs"; exit 1; }; \
	AWS_PROFILE='$(PUBLISH_PROFILE)' DSQL_ENDPOINT="$$endpoint" DSQL_USER=blog_owner DSQL_SCHEMA=blog \
	  env -u DATABASE_URL "$(INGEST_BIN)" content/posts $(ingest_prune)

.PHONY: check check/lock check/format check/lint check/test check/wasm check/release security security/lint
# What CI runs through .github/working-tree/ (SEC-039). The parts do not depend
# on each other, so each can run alone with its own CARGO_TARGET_DIR.
check: check/lock check/format check/release check/lint check/test check/wasm ## Run every code check

check/lock: ## Fail when Cargo.lock does not match the manifests
	cargo metadata --locked --format-version 1 > /dev/null

check/format:
	cargo fmt --all --check

check/lint:
	cargo clippy --locked --workspace --all-targets --features backend/ingest -- -D warnings

# The shell profile exports a DATABASE_URL, and no test may use it.
check/test:
	env -u DATABASE_URL -u DSQL_ENDPOINT cargo test --locked --workspace --features backend/ingest

check/wasm:
	cargo check --locked -p backend --features hydrate --target wasm32-unknown-unknown

check/release: ## Run the release scripts against stand-ins for AWS, GitHub and the site
	python3 scripts/release_test.py

security: security/lint ## Audit the locked crates and check the publish safeguards
	cargo audit --deny yanked --deny unsound

security/lint: ## Check publish safeguards with synthetic credentials and a stub ingest binary
	python3 scripts/security_lint.py
