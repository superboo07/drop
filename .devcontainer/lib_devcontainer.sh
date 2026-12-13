# Bring the devcontainer up and leave $DC set to the CLI that did it.
# Sourced by claude.sh and bash.sh; not runnable on its own.
#
# Pass "$@" in. A leading --recreate or --rebuild is consumed here and the rest
# is left in DC_ARGS for the caller.
#
# `up` is idempotent: it starts the container if it is not running and **reuses
# it if it is**. initialize.sh rebuilds the image on every run, so a Dockerfile
# edit lands in the IMAGE immediately -- but a container that is already up is
# still the old one, and a new package is simply absent, with nothing saying so.
# Measured: a cross-compiler added to the Dockerfile, image rebuilt, script
# re-run, tool still "command not found". --recreate is how you get it. Nothing
# is lost by it: all state is on named volumes.
#
# VS Code is not needed for any of this -- the devcontainer CLI reads the same
# devcontainer.json, and runs it with rootless Podman like VS Code does
# (with "dev.containers.dockerPath": "podman").

DC_ARGS=()
UP_EXTRA=()
for a in "$@"; do
	case $a in
		--recreate|--rebuild) UP_EXTRA+=(--remove-existing-container) ;;
		*) DC_ARGS+=("$a") ;;
	esac
done

CACHE_DIR=${XDG_CACHE_HOME:-$HOME/.cache}/devcontainers-cli

DC=${DEVCONTAINER_CLI:-}
if [ -z "$DC" ]; then
	if command -v devcontainer >/dev/null 2>&1; then
		DC="devcontainer"
	elif command -v npx >/dev/null 2>&1; then
		DC="npx --yes @devcontainers/cli"
	elif command -v node >/dev/null 2>&1; then
		# No npm on this machine, but node alone is enough: unpack the published
		# tarball once and run it from the cache.
		if [ ! -f "$CACHE_DIR/package/devcontainer.js" ]; then
			echo "Fetching @devcontainers/cli into $CACHE_DIR ..." >&2
			mkdir -p "$CACHE_DIR"
			python3 - "$CACHE_DIR" <<-'PY'
				import io, json, sys, tarfile, urllib.request
				dest = sys.argv[1]
				meta = json.load(urllib.request.urlopen("https://registry.npmjs.org/@devcontainers/cli"))
				url = meta["versions"][meta["dist-tags"]["latest"]]["dist"]["tarball"]
				blob = urllib.request.urlopen(url).read()
				tarfile.open(fileobj=io.BytesIO(blob)).extractall(dest)
			PY
		fi
		DC="node $CACHE_DIR/package/devcontainer.js"
	else
		echo "error: no 'devcontainer', 'npx' or 'node' on PATH." >&2
		echo "       install the CLI with: npm install -g @devcontainers/cli" >&2
		exit 1
	fi
fi

# Rootless Podman (devcontainer.json says why). The flag goes after the
# subcommand: before `exec`, the CLI reads "exec" as the program to run.
ENGINE=(--docker-path podman)

# The CLI runs `podman compose`, which prefers docker-compose when it is
# installed -- and that needs Podman's API socket. podman-compose needs none,
# so use it when it is here and nothing else was chosen (initialize.sh says
# what to do otherwise).
if [ -z "${PODMAN_COMPOSE_PROVIDER:-}" ] && command -v podman-compose >/dev/null 2>&1; then
	export PODMAN_COMPOSE_PROVIDER=podman-compose
fi
export PODMAN_COMPOSE_WARNING_LOGS=false

# **Only --recreate replaces the container.** A *stopped* one (reboot, logout,
# VS Code's stopCompose) makes the CLI run `podman compose up`, and
# podman-compose tears down and recreates any container whose config hash
# changed -- and the hash covers interpolated host values, e.g. the
# ${XDG_RUNTIME_DIR}/${WAYLAND_DISPLAY} socket path, so merely starting from a
# terminal with a different (or no) WAYLAND_DISPLAY threw the container away.
# The CLI offers no way to pass --no-recreate. So start the existing
# containers ourselves -- Postgres (the rest of the compose project) first --
# and `up` then finds the dev container running and reuses it as it is.
#
# Except when one of its bind sources is gone (the compositor named its socket
# wayland-1 this login, or .env's library moved): such a container can never
# start again ("failed to fulfil mount request"), so it is left stopped here and
# initialize.sh, which `up` runs next, removes it to be created afresh.
if [ ${#UP_EXTRA[@]} -eq 0 ]; then
	dev_id=$(podman ps -aq --filter "label=devcontainer.local_folder=$PWD" \
		--filter label=com.docker.compose.service=dev | head -n1)
	if [ -n "$dev_id" ] && [ "$(podman inspect -f '{{.State.Running}}' "$dev_id")" != true ]; then
		startable=1
		while IFS= read -r src; do
			if [ -n "$src" ] && [ ! -e "$src" ]; then startable=0; break; fi
		done < <(podman inspect --format '{{range .Mounts}}{{if eq .Type "bind"}}{{.Source}}{{"\n"}}{{end}}{{end}}' "$dev_id")
		if [ "$startable" = 1 ]; then
			project=$(podman inspect -f '{{index .Config.Labels "io.podman.compose.project"}}' "$dev_id")
			if [ -n "$project" ]; then
				others=$(podman ps -aq --filter "label=io.podman.compose.project=$project" | grep -v "^${dev_id:0:12}" || true)
				[ -n "$others" ] && podman start $others >/dev/null
			fi
			podman start "$dev_id" >/dev/null
		fi
	fi
fi

$DC up "${ENGINE[@]}" ${UP_EXTRA[@]+"${UP_EXTRA[@]}"} --workspace-folder .
