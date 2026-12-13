# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project overview

This is the main [Drop](https://droposs.org) monorepo — a self-hosted, DRM-free game distribution platform (think a homelab-friendly Steam/GameVault alternative). It's a pnpm workspace containing the server, the desktop client, a CLI, and several shared libraries. **Builds must run inside a Dockerfile, not on the host** — see the root `Dockerfile` and the per-package notes below; only lightweight verification (typecheck/lint/`cargo check`) is fine to run directly on the host.

## Pulling in commits from upstream

This checkout is a fork: `upstream` is `Drop-OSS/drop`, `origin` is the local server, and `develop` carries a long tail of fork-only commits on top of it.

**"Pull in the commits from upstream" always means: cherry-pick upstream's new commits on top of `develop`, as themselves.** Do not merge, and do not rebase our commits onto upstream — rewriting or re-authoring our existing history is not wanted, and neither is a big merge commit.

```bash
git fetch upstream
git branch -f backup/develop-pre-upstream-sync develop   # cheap escape hatch
git cherry-pick <last-synced-upstream-commit>..upstream/develop
```

Resolve conflicts in favour of the fork's changes:

- Files we deliberately deleted (e.g. the AppImage and server-image build workflows) stay deleted — take the delete on a modify/delete conflict.
- Where we changed something upstream also touched, keep our behaviour and take only upstream's actual fix.
- Only pull in fixes we don't already have. Before picking, check each upstream commit (including any clean-applying part of it) against our fork-only history, e.g. `git log -i --grep=<topic> backup/develop-pre-upstream-sync --not upstream/develop` and a look at the files it adds. If we already fixed the same thing our own way (e.g. our `20260725000000_repair_age_rating_schema` migration vs upstream's `20260726041152_…` one), drop upstream's version of it — `git cherry-pick -n`, remove the duplicate, `git commit -C <upstream sha>` — and keep the rest of the commit. A clean cherry-pick doesn't prove there's no duplicate: new files never conflict.
- Afterwards, `git diff <backup branch> develop` should show upstream's diff and nothing of ours reverted.

`UPSTREAM-SYNC.md` records which upstream commit we synced to last, which ones we
deliberately left out and why, and which ones were picked but adjusted. Read it
before picking — `git cherry` marks all three the same way — and update it after.

The lockfile usually moves during a sync, so `node_modules` is stale until `pnpm install` is run.

## Workspace layout

Declared in `pnpm-workspace.yaml`: `server/`, `libraries/base/`, `sites/*`, `desktop/`.

- **`server/`** — the actual Drop server: a Nuxt 3 full-stack app (Nitro backend + Vue frontend) backed by Postgres via Prisma. This is where almost all backend work happens.
- **`desktop/`** — the Tauri 2 desktop client (Rust + Nuxt 3, package name `drop-app`). This is the upstream copy of the same app maintained as its own repo/fork elsewhere — the two can diverge, so don't assume `desktop/` here is always in sync with a separate `drop-app` checkout.
- **`cli/`** (crate `downpour`) — an admin CLI for tasks that need local/direct access, notably uploading game content to a depot (S3 or local). See `cli/spec.md` and `cli/README.md`.
- **`torrential/`** — a Rust sidecar webserver that serves game content files at high speed; spawned as a child process by the Nuxt server and reverse-proxied by nginx at `/api/v1/depot`. Not a pnpm workspace member (it's a standalone Cargo crate).
- **`libraries/base/`** — shared Nuxt UI layer (components/composables) extended by both `server/` and `desktop/` via `nuxt.config.ts`'s `extends`.
- **`libraries/droplet`** (crate `droplet-rs`) — shared Rust utilities used by the server (via node bindings/protobuf, not directly linked), the desktop client, `cli`, and `torrential` — manifest generation and version-backend read/write abstractions live here.
- **`libraries/droplet_types`** — types shared between the desktop client and `droplet-rs`, split out so the client doesn't need to compile all of `droplet-rs`.
- **`libraries/libarchive`**, **`libraries/native_model`** — vendored/forked third-party crates (not Drop-specific business logic).
- **`sites/docs`** (Astro) and **`sites/promo`** (Next.js) — the docs site and marketing site; largely independent of the rest of the stack.

Root `proto/`-adjacent protobuf definitions live in `torrential/proto/*.proto` and are compiled into TypeScript for the server via `buf` (`server/buf.gen.yaml`, output into `server/server/internal/proto`) and into Rust for `torrential`/`droplet-rs` directly.

## Commands

### Dev container
`.devcontainer/` is run by **rootless Podman**, as root (= your host user): start it with `.devcontainer/claude.sh` (`.devcontainer/bash.sh` for a shell; either takes `--recreate`, needed after a Dockerfile change because a running container keeps the old image), or "Reopen in Container" with the VS Code setting `"dev.containers.dockerPath": "podman"`. `initialize.sh` builds the image on the host with a plain `podman build`; the compose file only names it. Debian trixie with Node LTS + pnpm, Rust nightly, Go and the Tauri/nested-session runtime, plus a `db` Postgres service (`DATABASE_URL` set). Root `.env` (gitignored, `DROP_LIBRARY_DIR`) mounts your game library read-only at its own path; post-create links `server/.data/library`. It opens windows on the host's Wayland and reads gamepads (through systemd's uaccess ACL, which covers joysticks but not keyboards). `node_modules`/`.nuxt` are container volumes and cargo builds go to `target-container/`, so nothing is shared with host-side installs or builds.
Container builds (`docker build`/`docker run`, e.g. `desktop/vendor/build.sh`) work inside it through podman (`podman-docker`; its storage is the `drop-containers` volume) -- there is no container socket.
No host credentials are bound: ssh, git config and Claude state are volumes; the host's git `user.name`/`user.email` are copied in and its local CA certificates built into the image; besides those, only `~/.claude/skills` and `~/.claude/plugins` come in, read-only.
Setup notices (missing library, git identity/signing key) and the command list live in `.devcontainer/welcome.sh`, which `claude.sh` and every new terminal show; `post-create.sh` only performs actions, since its output never reaches you.

### Root
- Install all workspace deps: `pnpm install`

### Server (`server/`, run with `pnpm --filter=drop <script>` or `cd server && pnpm <script>`; the package name is `drop`)
- Dev: `pnpm dev` (needs Postgres — `docker compose -f server/dev-tools/compose.yml up` for a local instance)
- Build: `pnpm build` (runs `nuxt build`; `postinstall` already ran `prisma generate` + `buf generate`)
- Typecheck: `pnpm run typecheck`
- Lint: `pnpm run lint` (= `lint:eslint` + `lint:prettier`); autofix with `pnpm run lint:fix`
- Prisma schema is split across `server/prisma/models/*.prisma`; after changing it, re-run `prisma generate` (via `postinstall`) and create a migration before relying on the client types.

### Desktop (`desktop/`)
Same shape as a standalone Tauri 2 + Nuxt 3 app — see that project's own CLAUDE.md/README for exact commands (`pnpm tauri dev`, `pnpm tauri build`, `cargo clippy --manifest-path ./desktop/src-tauri/Cargo.toml`, nightly Rust toolchain pinned in `desktop/src-tauri/rust-toolchain.toml`).

### Rust crates (`cli/`, `torrential/`, `libraries/droplet*`)
- Build/check: `cargo build`/`cargo check --manifest-path <crate>/Cargo.toml`
- Format/lint/test (pattern used in CI for `libraries/droplet`, applies the same way to the others): `cargo fmt --all -- --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test --all-features --all --verbose`
- `cli` and `desktop/src-tauri` pin Rust **nightly** via `rust-toolchain.toml`; `torrential`/`libraries/droplet*` don't pin a file but CI still uses nightly — match that locally.
- `torrential` needs `libarchive-dev` (or equivalent) installed to link `libarchive` for `libarchive3-sys`.
- Dependency advisories: `cargo deny --manifest-path <crate>/Cargo.toml --config deny.toml check advisories`. `deny.toml` at the root is the shared policy (advisories only — not licenses or duplicate versions), and accepts an advisory by ID with a reason. Droplet and torrential CI run it, and the root Dockerfile fails the server image on an advisory against torrential, the same way the `audit` stage does for `pnpm audit`. The client release runs it over `desktop/src-tauri` too, with two advisories accepted by ID because no release anywhere in that tree fixes them (both reach us via `jsonwebtoken`). Fix an advisory by updating what pulls it in; only add an `ignore` when nothing to update to exists, and say so there.

### Sites
- `sites/docs`: Astro (`astro dev`/`astro build`)
- `sites/promo`: Next.js (`next dev`/`next build`)

## Architecture

### Server request handling
Nitro file-based routing under `server/server/api/v1/**` — the HTTP method is encoded in the filename (`index.get.ts`, `setup.post.ts`, etc.), each exporting `defineEventHandler`. Non-API routes (e.g. auth callbacks) live in `server/server/routes/`.

### Permissions (ACLs)
Access control is a flat, colon-namespaced string list, not a role table. `server/server/internal/acls/index.ts` defines two arrays — `userACLs` (e.g. `"object:read"`, `"collections:new"`) and `systemACLs` (admin-level, e.g. `"depot:read"`, `"setup"`) — checked per-request via `aclManager.getUserACL(h3, [...])`/`hasACL(...)` for user-level permissions and `aclManager.allowSystemACL(h3, [...])` for admin-level ones (see `admin/index.get.ts` for a minimal example). When adding a new API route or capability, add the permission string to the relevant array in that file first.

### Prisma — never call `.delete()`/`.update()` directly
There's a **custom ESLint rule** (`server/rules/no-prisma-delete.mts`, wired into `server/eslint.config.mjs`) that forbids `prisma.<model>.delete()`/`.update()`. Always use `.deleteMany()`/`.updateMany()` and check the returned count instead — `lint` will fail otherwise. This exists because the singular forms throw on "not found" in a way that's easy to mishandle; the plural forms let you check `count` explicitly.

### Object storage abstraction
`server/server/internal/objects/objectHandler.ts` defines `ObjectBackend` (currently backed by `fsBackend.ts`, a filesystem implementation) — a generic "objects are files with metadata + string-based permissions" abstraction (`id:permission` entries like `anonymous:read`) served from `/api/v1/object/:objectId`. Each logical thing (a user's avatar, a screenshot, etc.) gets a single object ID that's overwritten in place on update, rather than versioned.

### Sidecar services (nginx + torrential)
The Nuxt server doesn't just serve HTTP — on boot it spawns and supervises child processes via `server/server/internal/services` (`ServiceManager`/`Service` classes handle relaunch-on-crash + periodic healthchecks):
- **nginx** (`services/services/nginx.ts`) — reverse proxy in front of the Node process and the depot.
- **torrential** (`services/torrential/`) — the Rust content server. The Node server talks to it over a raw TCP socket using length-prefixed protobuf messages (`DropBound`/`TorrentialBound` envelope types generated from `torrential/proto/core.proto`), not HTTP — see `services/torrential/index.ts`. A service can be disabled/pointed elsewhere in dev via `EXTERNAL_SERVICE_<NAME>`-style env vars (checked in `Service.launch()`).

### Library format
Game content on disk follows `/{game name}/{version name}/...` (see `server/server/internal/library/README.md`); the game name is just for initial matching (actual identity is the DB entry), and versions/deltas are configured manually in the web UI. `server/server/internal/library/providers/` (`filesystem.ts`, `flat.ts`) implement how that tree is discovered. The `downpour` CLI (`cli/`) is the tool for populating a depot with game content in this format (`new`/`upload`/`copy`/`mark` subcommands — see `cli/spec.md`).

### Deployment shape
The root `Dockerfile` is the source of truth for how a production instance is assembled: it builds `torrential` in a separate Rust stage, builds the Nuxt server (`pnpm run --filter=drop postinstall && pnpm run --filter=drop build`), then in the runtime image installs nginx + the `torrential` binary + Prisma CLI and runs `server/build/launch.sh`, which does `prisma migrate deploy` before starting `node .../server/index.mjs`. Runtime config is env-var driven (`LIBRARY`, `DATA`, `EXTERNAL_URL`, `NGINX_CONFIG`, `INTERNAL_DEPOT_URL`, `OIDC_REQUIRE_HTTPS`, `METADATA_TIMEOUT`, `PORT`) — see `server/server/internal/config/sys-conf.ts` for the full set and defaults.
