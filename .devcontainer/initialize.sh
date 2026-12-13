#!/usr/bin/env bash
# **Runs on the host, before the container exists** (devcontainer.json's
# initializeCommand -- VS Code, the devcontainer CLI and claude.sh alike).
#
# 1. Compose looks for .env beside the compose file; the project keeps it at the
#    top of the tree. A link rather than a copy so there is one .env, made only
#    when there is one to link to. Both paths are gitignored by `*.env`.
#
# 2. The dev container tooling runs `podman compose`, which hands the work to an
#    external provider: docker-compose if it is installed, else podman-compose.
#    docker-compose talks to Podman through its API socket, which is not running
#    unless enabled, and then `up` fails with "failed to connect to the docker
#    API at unix:///run/user/<uid>/podman/podman.sock". Say so here, with the
#    fix, instead of letting that surface from deep in the tooling's log.
#
# 3. The image is built here, with a plain `podman build` (rootless, as you),
#    and the container config only names it. The dev container tooling never
#    builds it: its generated Dockerfile-with-features build lives outside the
#    build context (Docker's buildx bake refuses it outright), and a plain build
#    of this directory is the same on every engine. Layer caching keeps it
#    quick when nothing changed; "Rebuild Container" runs it again.
#    NODE_VERSION (lts or a version) and GO_VERSION in the host environment
#    are passed through to the Dockerfile's ARGs.
#    CLAUDE_CODE_VERSION (stable, latest -- the default -- or a version) picks
#    Claude Code. **A channel is resolved to its current version number here**,
#    and that number is the build arg: with the channel name as the arg the
#    layer's cache key never changed, so the image kept whichever release was
#    current at the first build, forever. A new release now rebuilds that layer
#    (and only the ones after it) on the next start; offline, the channel name
#    is passed and the cached layer is kept. A running container still needs
#    `claude.sh --recreate` to get it.
#
# 5. The host's global git identity -- user.name and user.email, those two
#    values only -- is written to .devcontainer/git-identity.env (gitignored by
#    `*.env`) for apply-git-identity.sh to put into the container's own git
#    config, so nobody types it in again. **Nothing else is read from the host's
#    git config** (no signing key, no credential helper, no includes), and the
#    file is a copy of two strings, not a mount.
#
# 6. The host's local CA trust anchors go into the image (see below).
set -euo pipefail

cd "$(dirname "$0")/.."

if ! command -v podman >/dev/null 2>&1; then
    echo "error: this dev container is run by rootless Podman, and podman is not on PATH." >&2
    exit 1
fi

if [ -f .env ]; then
    ln -sfn ../.env .devcontainer/.env
fi

provider=$(PODMAN_COMPOSE_WARNING_LOGS=true podman compose version 2>&1 | sed -n 's/.*external compose provider "\([^"]*\)".*/\1/p' | head -n1)
if [ -z "$provider" ]; then
    cat >&2 <<'MSG'
error: `podman compose` found no compose provider. Install podman-compose
       (or docker-compose) on the host -- the one thing besides podman this
       container needs, because it is a compose project.
MSG
    exit 1
fi
case "$(basename "$provider")" in
    docker-compose)
        if ! podman --remote info >/dev/null 2>&1; then
            cat >&2 <<MSG
error: \`podman compose\` uses $provider, which needs Podman's API socket,
       and it is not running. Best: make podman use podman-compose (no
       socket) for every caller -- VS Code, claude.sh and your terminal alike
       -- in ~/.config/containers/containers.conf:
           [engine]
           compose_providers = ["podman-compose"]
       One provider everywhere also matters because the two name the compose
       project differently, and VS Code and claude.sh would otherwise each
       start their own container (and their own Postgres on drop-pgdata).
       Or start the socket (and keep it across logins):
           systemctl --user enable --now podman.socket
MSG
            exit 1
        fi
        ;;
esac

# 4. An existing container keeps the bind sources it was created with
#    (lib_devcontainer.sh starts a stopped one itself, so podman-compose does
#    not recreate it on a changed config hash). Some of those are per-session: the
#    compositor may name its socket wayland-0 one login and wayland-1 the next,
#    and .env's library may move. A stopped container binding a host path that
#    is gone can never start again ("failed to fulfil mount request: open
#    /run/user/1000/wayland-0: no such file or directory"), so remove it and let
#    compose create it afresh. Nothing is lost: all state is on named volumes.
#    A running container is never touched.
for id in $(podman ps -aq --filter "label=devcontainer.local_folder=$PWD" \
                         --filter label=com.docker.compose.service=dev); do
    [ "$(podman inspect --format '{{.State.Running}}' "$id")" = false ] || continue
    while IFS= read -r src; do
        if [ -n "$src" ] && [ ! -e "$src" ]; then
            echo "Removing stopped dev container $id: its bind source $src is gone (recreated from the volumes)." >&2
            podman rm "$id" >/dev/null
            break
        fi
    done < <(podman inspect --format '{{range .Mounts}}{{if eq .Type "bind"}}{{.Source}}{{"\n"}}{{end}}{{end}}' "$id")
done

# Host identity -> workspace file. Rewritten on every start so it follows the
# host; removed when the host has none, so a stale one never lingers.
identity=.devcontainer/git-identity.env
rm -f "$identity"
if command -v git >/dev/null 2>&1; then
    for key in user.name user.email; do
        value=$(git config --global --get "$key" 2>/dev/null || true)
        if [ -n "$value" ]; then
            git config -f "$identity" "$key" "$value"
        fi
    done
fi

build_args=()
for arg in NODE_VERSION GO_VERSION; do
    if [ -n "${!arg:-}" ]; then
        build_args+=(--build-arg "$arg=${!arg}")
    fi
done

claude_version=${CLAUDE_CODE_VERSION:-latest}
case $claude_version in
    stable|latest)
        resolved=$(curl -fsSL --max-time 10 "https://downloads.claude.ai/claude-code-releases/$claude_version" 2>/dev/null || true)
        if [[ $resolved =~ ^[0-9]+\.[0-9]+\.[0-9]+[0-9A-Za-z.+-]*$ ]]; then
            claude_version=$resolved
        else
            echo "warning: could not look up Claude Code's '$claude_version' release; keeping the image's cached one." >&2
        fi
        ;;
esac
build_args+=(--build-arg "CLAUDE_CODE_VERSION=$claude_version")

# **The host's own CA trust anchors -- public certificates, not credentials** --
# go into the image, so a server signed by a private CA (the self-hosted Forgejo
# origin, a LAN registry) is trusted in here as it is on the host. Without them
# git fails with "server verification failed: certificate signer not trusted".
# Only the directories where an admin adds a CA are read (Debian/Ubuntu, Arch,
# Fedora), never the distro's own bundle, and only PEM certificates; each is
# copied as <name>.crt, the one extension update-ca-certificates takes. A named
# build context, so nothing is written into the workspace; empty when the host
# has no local CA, which changes nothing in the image.
host_ca=$(mktemp -d)
trap 'rm -rf "$host_ca"' EXIT
for dir in /usr/local/share/ca-certificates /etc/ca-certificates/trust-source/anchors /etc/pki/ca-trust/source/anchors; do
    [ -d "$dir" ] || continue
    while IFS= read -r -d '' cert; do
        grep -q -- '-----BEGIN CERTIFICATE-----' "$cert" 2>/dev/null || continue
        name=$(basename -- "$cert")
        name=$(printf '%s' "${name%.*}" | tr -c 'A-Za-z0-9._-' '_')
        cp -- "$cert" "$host_ca/$name.crt"
    done < <(find -L "$dir" -type f -print0 2>/dev/null)
done
build_args+=(--build-context "hostca=$host_ca")

podman build "${build_args[@]}" -t localhost/drop-devcontainer:latest .devcontainer
