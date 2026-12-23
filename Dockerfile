# Tag AND digest (SECURITY.md SEC-006): the digest is what is pulled — a moved
# or re-uploaded tag cannot change the build — and the tag keeps it readable.
# Dependabot (docker ecosystem) bumps both together.
#
# Alpine, not Debian (personal-infra SEC-11): the runtime below is `scratch`
# with musl and libgcc, as budget's is. The distroless Debian 12 runtime
# carried libssl3, which this rustls binary never loads, and libc6: one
# critical and eight high advisories, four of them with no Debian fix, so ECR's
# scan blocked the release (v0.6.1).
FROM rust:1.100-alpine3.24@sha256:18f976945a72e7862f00f6aa3b3c96e4abb0db4316dbb098498b0eb1b936c915 AS toolchain

FROM toolchain AS site-builder

# AWS-LC (rustls) compiles C; curl fetches the two pinned build tools below.
RUN apk add --no-cache cmake curl g++ make
RUN rustup target add wasm32-unknown-unknown
# cargo-leptos 0.2.46 bundles the wasm-bindgen CLI 0.2.104, which MUST match the
# pinned `wasm-bindgen = "=0.2.104"` in Cargo.toml. If you bump one, bump both —
# and re-pin the installer hash (SECURITY.md SEC-006). The script embeds a
# sha256 per platform tarball it downloads, so verifying the script extends the
# chain of custody to the cargo-leptos binary itself. On Alpine it installs the
# musl build.
RUN curl --proto '=https' --tlsv1.2 -fsSL -o /tmp/cargo-leptos-installer.sh \
      https://github.com/leptos-rs/cargo-leptos/releases/download/v0.2.46/cargo-leptos-installer.sh \
 && echo "d12461e2fd1be38e43dcf4b6ba43abf3f8ddf2689c06c2b0aa8bf499c0b796ee  /tmp/cargo-leptos-installer.sh" | sha256sum -c - \
 && sh /tmp/cargo-leptos-installer.sh \
 && rm /tmp/cargo-leptos-installer.sh
# cargo-leptos runs the wasm-opt it finds on the PATH. With none there it
# downloads one, checks no hash and runs it as root before the server compiles
# (SECURITY.md SEC-040). This is the version that cargo-leptos 0.2.46 asks for;
# move it and both hashes together with cargo-leptos.
RUN case "$(uname -m)" in \
      x86_64) sha256=e959f2170af4c20c552e9de3a0253704d6a9d2766e8fdb88e4d6ac4bae9388fe ;; \
      aarch64) sha256=4b6bd61ba6cd3b18c993b4657d93426c782f9b91b74be0d38018cd8be1319376 ;; \
      *) echo "no pinned wasm-opt for $(uname -m)" >&2; exit 1 ;; \
    esac \
 && archive="binaryen-version_123-$(uname -m)-linux.tar.gz" \
 && curl --proto '=https' --tlsv1.2 -fsSL -o "/tmp/$archive" \
      "https://github.com/WebAssembly/binaryen/releases/download/version_123/$archive" \
 && echo "$sha256  /tmp/$archive" | sha256sum -c - \
 && tar -xzf "/tmp/$archive" -C /usr/local --strip-components=1 binaryen-version_123/bin/wasm-opt \
 && rm "/tmp/$archive"
WORKDIR /app

# Compile with the toolchain inside the pinned image (SECURITY.md SEC-046).
# rust-toolchain.toml names the 1.100 channel, and rustup would otherwise
# download whatever patch release that is on the day of the build.
ENV RUSTUP_TOOLCHAIN=$RUST_VERSION

# Whole workspace: the Leptos app (apps/backend) depends on the Bounded
# Contexts under crates/.
COPY . .

# Release stamp for the home-page footer (src/app/constants.rs): the tag and
# commit, passed by publish-image.yml because .git/ is not in the context.
# ARGs reach the RUN below as environment variables, where option_env! reads
# them at compile time. Unset in local builds, which render "dev".
ARG APP_VERSION
ARG APP_BUILD

# Build the CSS bundle from its parts (no Sass), then compile the app.
# - LEPTOS_HASH_FILES names the bundle after its contents
#   (pkg/kenespartadev.<hash>.{css,js,wasm}) and records the three hashes in
#   hash.txt, which the server reads to link them (app.rs shell). Every release
#   is then a new set of URLs, and caching.rs gives them a year: what lets
#   personal-infra's edge keep /pkg/* (its §5.16, G31). The path is absolute so
#   it does not depend on where cargo-leptos resolves a relative one.
# - --precompress writes a .br and a .gz beside every file under kdevsite, and
#   the file handler serves those as they are instead of compressing the wasm
#   again on every request.
#
# Rust links musl statically by default. -crt-static links it dynamically, as
# budget does, so the C library that runs is the musl package the scan sees in
# the runtime's apk database. It is set for the two musl triples only, so the
# wasm build is untouched; the readelf line fails the build if the server came
# out linked any other way. The last line fails it if cargo-leptos downloaded a
# tool of its own, which nothing would have verified (SEC-040).
ENV CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_RUSTFLAGS="-C target-feature=-crt-static" \
    CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_RUSTFLAGS="-C target-feature=-crt-static"
# The lockfile check comes first and on its own: cargo-leptos starts with an
# unlocked `cargo metadata`, which rewrites a stale Cargo.lock, so `--locked`
# passed through it would accept versions that no audit saw (SEC-046).
RUN cargo metadata --locked --format-version 1 > /dev/null \
 && cat apps/backend/style/parts/*.css > apps/backend/style/main.css \
 && cd apps/backend \
 && LEPTOS_HASH_FILES=true LEPTOS_HASH_FILE_NAME=/app/target/release/hash.txt \
    cargo leptos build --release --precompress \
 && readelf -lW /app/target/release/backend | grep -Fq '/lib/ld-musl-' \
 && ! find /root/.cache/cargo-leptos -mindepth 1 -maxdepth 1 -type d | grep .

# What the runtime needs, installed into an empty root from the signed
# repositories of the pinned image: the distribution's id, the CA bundle
# (rustls-native-certs reads /etc/ssl/certs/ca-certificates.crt) and the two
# shared libraries. apk leaves its package database
# there, which is what ECR's scan reads.
FROM toolchain AS runtime-files
RUN apk --root /runtime --initdb --no-scripts --no-cache --keys-dir /etc/apk/keys \
      --repositories-file /etc/apk/repositories add alpine-release ca-certificates-bundle musl libgcc \
 && test -s /runtime/lib/apk/db/installed \
 && test -s /runtime/etc/ssl/certs/ca-certificates.crt \
 && mkdir -m 1777 -p /runtime/tmp


# The AWS Lambda Web Adapter. A stage of its own because Dependabot reads only
# `FROM` lines (SECURITY.md SEC-050), and before the runtime because the last
# stage is the one that gets published. Pinned by the digest of the
# multi-platform index (SEC-003); Dependabot bumps the tag and digest together.
FROM public.ecr.aws/awsguru/aws-lambda-adapter:1.1.0@sha256:17cfd08eff1dfea3f6a9a1e9c65fdac80aa4919b6085e746615530f43f57d2f1 AS lambda-adapter

# No shell, no package manager, no OpenSSL: the binary, its site, musl, libgcc
# and the CA bundle.
FROM scratch AS runtime
COPY --from=runtime-files /runtime/ /

WORKDIR /app

# Binary name is the crate name (`backend`); site assets live at the workspace
# target root under kdevsite (site-root in apps/backend/Cargo.toml).
COPY --from=site-builder --chmod=0555 /app/target/release/backend /app/backend
COPY --from=site-builder /app/target/kdevsite /app/kdevsite
# hash.txt goes NEXT TO THE BINARY: leptos looks for it in the directory of the
# running executable, not in the site root. Without it, a hashed build links
# bundle names that do not exist.
COPY --from=site-builder /app/target/release/hash.txt /app/hash.txt

# The AWS Lambda Web Adapter, as a Lambda extension (personal-infra AD-18,
# spec §5.21). On Lambda it receives each invocation and replays it as an HTTP
# request to the server below on AWS_LWA_PORT, so the server is unchanged and
# still just listens. Off Lambda the extension directory is ignored, so
# `docker run` and `make dev/up` behave as before.
COPY --from=lambda-adapter /lambda-adapter /opt/extensions/lambda-adapter

# `scratch` has no /etc/passwd, so the user is a number: distroless's nonroot.
# Lambda picks its own user; off Lambda the server does not run as root.
USER 65532:65532

ENV RUST_LOG="info"
ENV LEPTOS_OUTPUT_NAME=kenespartadev
ENV LEPTOS_SITE_ADDR="0.0.0.0:3000"
ENV LEPTOS_SITE_ROOT=/app/kdevsite
ENV LEPTOS_SITE_PKG_DIR=pkg
# The build above hashed the bundle's names; this makes the server link the
# hashed names and give them a year of cache. Unset, it would look for
# pkg/kenespartadev.css and friends, which this image does not contain.
ENV LEPTOS_HASH_FILES=true

EXPOSE 3000

CMD ["/app/backend"]
