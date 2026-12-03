# syntax=docker/dockerfile:1

# Layers here are ordered so an edit only rebuilds what depends on it: every
# stage copies just the files it needs, as late as it can. The `--mount=type=cache`
# directories (pnpm store, cargo registry, torrential's target dir) persist
# between builds on the builder, outside the image, so a source change
# recompiles only the code that changed rather than every dependency.

# Pinned to bookworm so the glibc here matches the torrential build stage
# and the libarchive runtime package is named `libarchive13` (trixie renames it to libarchive13t64).
FROM node:lts-bookworm-slim AS base
ENV PNPM_HOME="/pnpm"
ENV PATH="$PNPM_HOME:$PATH"
WORKDIR /app

## Exactly the pnpm version in package.json's packageManager field, from npm:
## Node 25+ no longer ships corepack, which used to provide it. Only
## package.json: anything more and every source edit would invalidate this
## stage and all the ones built on it, runtime image included. Since pnpm 11
## the package fetches pnpm's native binary for this platform at install, so
## run it once to be sure nothing is left to download later.
COPY package.json ./
RUN PNPM_VERSION="$(node -p "require('./package.json').packageManager.split('@')[1].split('+')[0]")" \
    && npm install -g "pnpm@$PNPM_VERSION" \
    && pnpm --version

### INSTALL DEPS ONCE
## Just the lockfile and workspace manifests, so this only reruns when
## dependencies change.
FROM base AS deps
COPY pnpm-lock.yaml pnpm-workspace.yaml ./
COPY server/package.json ./server/
COPY libraries/base/package.json ./libraries/base/
## Every other workspace member's manifest too, or a frozen install refuses
## the lockfile; only the server and the layer it extends are installed.
COPY desktop/package.json ./desktop/
COPY sites/docs/package.json ./sites/docs/
COPY sites/promo/package.json ./sites/promo/
RUN --mount=type=cache,id=drop-pnpm-store,target=/pnpm/store \
    pnpm install --frozen-lockfile --ignore-scripts --store-dir /pnpm/store \
    --filter drop... --filter my-nuxt-layer...

### AUDIT DEPS
## Fails the build on high/critical advisories in what ships: the server's and
## base layer's production deps, and the runtime image's Prisma CLI (which has
## no lockfile, so one is resolved here the way its install will resolve).
## Advisories are published after a lockfile is, so this stage re-runs when
## AUDIT_DATE changes (build-docker-image.sh passes today's date); an unchanged
## lockfile alone would otherwise keep a passing result cached forever.
## Accept an advisory that doesn't apply with `auditConfig.ignoreGhsas` in
## pnpm-workspace.yaml, with a comment saying why.
FROM deps AS audit
COPY server/build/prisma-cli/package.json server/build/prisma-cli/pnpm-workspace.yaml /opt/prisma-cli/
ARG AUDIT_DATE
RUN pnpm --filter drop... --filter my-nuxt-layer... audit --prod --audit-level high \
    && pnpm install --dir /opt/prisma-cli --lockfile-only \
    && pnpm audit --dir /opt/prisma-cli --audit-level high \
    && touch /audit-passed

### AUDIT TORRENTIAL'S DEPENDENCIES
## The cargo half of the audit stage above: fails the build on a RustSec
## advisory against anything torrential links, rather than shipping it.
## Advisories are published after a Cargo.lock is, so this re-runs when
## AUDIT_DATE changes (build-docker-image.sh passes today's date) -- an
## unchanged lockfile alone would keep a passing result cached forever.
## Accept an advisory that doesn't apply with `[advisories] ignore` in
## deny.toml, with a comment saying why.
FROM rustlang/rust:nightly-bookworm-slim AS torrential-audit
## cargo-deny clones the RustSec advisory database with the git CLI, which
## the slim image doesn't carry.
RUN apt-get update && apt-get install -y --no-install-recommends git \
    && rm -rf /var/lib/apt/lists/*
RUN --mount=type=cache,id=drop-cargo-registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=drop-cargo-git,target=/usr/local/cargo/git \
    --mount=type=cache,id=drop-cargo-deny-target,target=/cargo-deny-target \
    CARGO_TARGET_DIR=/cargo-deny-target cargo install cargo-deny --locked
WORKDIR /audit
COPY deny.toml ./
COPY libraries ./libraries
COPY torrential ./torrential
ARG AUDIT_DATE
RUN --mount=type=cache,id=drop-cargo-advisory-db,target=/usr/local/cargo/advisory-dbs \
    cargo deny --manifest-path ./torrential/Cargo.toml --config ./deny.toml \
    check advisories \
    && touch /cargo-audit-passed

### BUILD TORRENTIAL
# Bookworm-pinned to match the runtime image's glibc (a trixie build would not run on bookworm).
FROM rustlang/rust:nightly-bookworm-slim AS torrential-build
## libarchive-dev + pkg-config let libarchive3-sys link libarchive dynamically (glibc).
## protobuf-compiler is kept for parity (torrential's build.rs uses a vendored protoc).
RUN apt-get update && apt-get install -y --no-install-recommends \
    pkg-config \
    libarchive-dev \
    protobuf-compiler \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /build
## torrential and the path crates it depends on (droplet, droplet_types, libarchive)
COPY libraries ./libraries
COPY torrential ./torrential
## The registry and target dir are cache mounts: without them every build
## starts with an empty registry, and freshly unpacked crate sources get new
## mtimes, so cargo sees every dependency as changed and rebuilds the whole
## tree. A cache mount isn't part of the image, so the binary is copied out in
## the same step.
RUN --mount=type=cache,id=drop-cargo-registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=drop-cargo-git,target=/usr/local/cargo/git \
    --mount=type=cache,id=drop-torrential-target,target=/build/torrential/target \
    cargo build --release --manifest-path ./torrential/Cargo.toml \
    && cp ./torrential/target/release/torrential /usr/local/bin/torrential

### BUILD APP
FROM deps AS build-system

ENV NODE_ENV=production
ENV NUXT_TELEMETRY_DISABLED=1
## No type checking during nuxt build: it's one of the slowest steps here,
## and `pnpm run typecheck` already covers it.
ENV DROP_SKIP_TYPECHECK=1

## Codegen (Prisma client, protobuf) in its own layer from just its inputs,
## so it stays cached unless the schema or protos change. The generated dirs
## are in .dockerignore so the COPY below doesn't overwrite them with the
## host's copies. `nuxt prepare` from postinstall is skipped: `nuxt build`
## does the same work again anyway.
COPY server/prisma.config.ts server/buf.gen.yaml ./server/
COPY server/prisma ./server/prisma
COPY torrential/proto ./torrential/proto
RUN cd server && pnpm exec prisma generate && pnpm exec buf generate

## rest of project files, over the installed deps (.dockerignore keeps the
## host's node_modules and .git out)
COPY . .

## The git ref comes from here, not .git (nuxt.config.ts falls back to
## "unknown" without either)
ARG BUILD_DROP_VERSION
ARG BUILD_GIT_REF

## build
RUN pnpm run --filter=drop build


# create run environment for Drop
FROM base AS run-system

ENV NODE_ENV=production
ENV NUXT_TELEMETRY_DISABLED=1

# RUN --mount=type=cache,target=/root/.yarn YARN_CACHE_FOLDER=/root/.yarn yarn add --network-timeout 1000000 --no-lockfile --ignore-scripts prisma@6.11.1
## runtime deps:
##  - libarchive13: torrential now links libarchive dynamically (glibc build)
##  - p7zip-full: provides the 7z CLI
##  - nginx: front-end proxy
##  - openssl + ca-certificates: required by Prisma's query engine on Debian
## pnpm itself comes from the base stage (installed there with npm)
## upgrade picks up Debian security fixes newer than the base image. Debian
## publishes those against an unchanged Dockerfile, so this layer is tied to
## AUDIT_DATE like the audit stages are: without it the whole step stays
## cached and the image keeps shipping the base image's packages however
## long ago it was built -- a scan of one built this way found four packages
## (openssl, libssl3, libpcre2, perl-base) still on superseded versions.
ARG AUDIT_DATE
RUN echo "security refresh for ${AUDIT_DATE:-unset}" \
    && apt-get update && apt-get upgrade -y \
    && apt-get install -y --no-install-recommends \
    libarchive13 \
    p7zip-full \
    nginx \
    openssl \
    ca-certificates \
    && rm -rf /var/lib/apt/lists/*
## The node image's npm isn't needed past the base stage, which used it to
## install pnpm, and carries its own vulnerable copies of tar, undici etc.
RUN rm -rf /usr/local/lib/node_modules/npm /usr/local/bin/npm /usr/local/bin/npx
## The Prisma CLI for migrations, from a manifest rather than a bare global
## install so its overrides can patch the dependencies prisma pins. --dir
## keeps the cwd at /app, where pnpm reads the packageManager version.
COPY server/build/prisma-cli/package.json server/build/prisma-cli/pnpm-workspace.yaml /opt/prisma-cli/
RUN pnpm install --dir /opt/prisma-cli
ENV PATH="/opt/prisma-cli/node_modules/.bin:$PATH"
# init prisma to download all required files
RUN pnpm prisma init

COPY --from=build-system /app/server/prisma.config.ts ./
COPY --from=build-system /app/server/.output ./app
COPY --from=build-system /app/server/prisma ./prisma
COPY --from=build-system /app/server/build ./startup
COPY --from=build-system /app/server/build/nginx.conf /nginx.conf
# The torrential service resolves its binary by scanning the cwd (/app) for
# `torrential` before falling back to PATH, so it must not be put there.
COPY --from=torrential-build /usr/local/bin/torrential /usr/bin/

ENV LIBRARY="/library"
ENV DATA="/data"
ENV NGINX_CONFIG="/nginx.conf"
# Nuxt's port
ENV PORT=4000

## Only to make the image depend on the audit stages; the files are empty, so
## this layer stays cached whenever both audits pass.
COPY --from=audit /audit-passed /
COPY --from=torrential-audit /cargo-audit-passed /

CMD ["sh", "/app/startup/launch.sh"]
