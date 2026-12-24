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

# AWS-LC (rustls) compiles C.
RUN apk add --no-cache cmake g++ make
WORKDIR /app

# Compile with the toolchain inside the pinned image (SECURITY.md SEC-046).
# rust-toolchain.toml names the 1.100 channel, and rustup would otherwise
# download whatever patch release that is on the day of the build.
ENV RUSTUP_TOOLCHAIN=$RUST_VERSION

# Whole workspace: the server (apps/backend) depends on the Bounded Contexts
# under crates/.
COPY . .

# Release stamp for the home-page footer (src/app/constants.rs): the tag and
# commit, passed by publish-image.yml because .git/ is not in the context.
# ARGs reach the build below as environment variables, where option_env! reads
# them at compile time. Unset in local builds, which render "dev".
ARG APP_VERSION
ARG APP_BUILD

# Rust links musl statically by default. -crt-static links it dynamically, as
# budget does, so the C library that runs is the musl package the scan sees in
# the runtime's apk database. The readelf line fails the build if the server
# came out linked any other way. --locked refuses a stale Cargo.lock before
# anything compiles, so no version ships that no audit saw (SEC-046).
ENV CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_RUSTFLAGS="-C target-feature=-crt-static" \
    CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_RUSTFLAGS="-C target-feature=-crt-static"
RUN cargo build --locked --release -p backend --bin backend \
 && readelf -lW target/release/backend | grep -Fq '/lib/ld-musl-'

# What the server reads from disk: public/ and the stylesheet, made from its
# parts in the order of their names. The stylesheet carries a hash of its
# contents (assets/kenespartadev.<hash>.css), and hash.txt tells the server
# which one to link (app.rs shell). Every change is then a new URL, and
# caching.rs gives it a year: what lets personal-infra's edge keep it (its
# §5.16, G31).
RUN mkdir -p site/assets \
 && cp -R apps/backend/public/. site/ \
 && cat apps/backend/style/parts/*.css > site/assets/kenespartadev.css \
 && hash="$(sha256sum site/assets/kenespartadev.css | cut -c 1-16)" \
 && mv site/assets/kenespartadev.css "site/assets/kenespartadev.$hash.css" \
 && echo "css: $hash" > hash.txt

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

# No shell, no package manager, no OpenSSL: the binary, its static files, musl,
# libgcc and the CA bundle.
FROM scratch AS runtime
COPY --from=runtime-files /runtime/ /

WORKDIR /app

COPY --from=site-builder --chmod=0555 /app/target/release/backend /app/backend
COPY --from=site-builder /app/site /app/kdevsite
# hash.txt goes NEXT TO THE BINARY: leptos looks for it in the directory of the
# running executable, not in the site root. Without it, the pages link a
# stylesheet that does not exist.
COPY --from=site-builder /app/hash.txt /app/hash.txt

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
ENV LEPTOS_SITE_PKG_DIR=assets
# The build above hashed the stylesheet's name; this makes the server link the
# hashed name and give it a year of cache. Unset, it would link
# assets/kenespartadev.css, which this image does not contain.
ENV LEPTOS_HASH_FILES=true

EXPOSE 3000

CMD ["/app/backend"]
