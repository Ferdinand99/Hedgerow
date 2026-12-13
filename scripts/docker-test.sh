#!/usr/bin/env bash
# Runs a command in the Rust test image on the build server, never locally, never in Docker
# Desktop and never on a production host. Only the crates without a window are tested this way
# (cargo ... --workspace --exclude hedgerow); the window, packaging and everything specific to
# Windows or macOS run on the GitHub Actions runners.
#
# The tracked files of the repository are streamed in as a tar archive made by `git archive`
# (a bind mount would point at the server, not at this machine), so untracked and ignored local
# files, such as a stray .env, never leave this machine. By default that is the committed state
# (HEAD); HEDGEROW_SEND=index sends the staged state instead, to test a change after `git add`
# and before the commit. target/ and the cargo registry live in named volumes that are reused,
# so a second run does not compile everything again; /tmp is tmpfs.
#
#   DOCKER_CONTEXT=<context> DEV_RUN=hedgerow-t1-test scripts/docker-test.sh cargo test --workspace --exclude hedgerow
#
# Environment:
#   DOCKER_CONTEXT  the Docker context of the build server (required; set in your shell, it is
#                   not stored in the repository)
#   DEV_RUN         run id for the label dev.run (lowercase letters, digits and dashes, at most
#                   63 characters); the container is named hedgerow-$DEV_RUN-<pid>
#   DEV_TITLE       optional title for the label dev.title
#   HEDGEROW_SEND   `head` (default) sends the committed state, `index` the staged state
#   HEDGEROW_EXPORT space separated repository paths that are copied back after a successful
#                   run (for generated files such as THIRD-PARTY-NOTICES)
set -euo pipefail
export MSYS_NO_PATHCONV=1 MSYS2_ARG_CONV_EXCL='*'
cd "$(dirname "$0")/.."

if [ -z "${DOCKER_CONTEXT:-}" ]; then
  echo "docker-test.sh: set DOCKER_CONTEXT to the build server's Docker context" >&2
  exit 2
fi
if [ "$#" -eq 0 ]; then
  echo "usage: scripts/docker-test.sh <command...>" >&2
  exit 2
fi
dev_run="${DEV_RUN:-hedgerow-test}"
if ! (LC_ALL=C; [[ $dev_run =~ ^[a-z0-9][a-z0-9-]{0,62}$ ]]); then
  echo "docker-test.sh: DEV_RUN must be lowercase letters, digits and dashes (at most 63)" >&2
  exit 2
fi

case "${HEDGEROW_SEND:-head}" in
  head)
    tree="HEAD"
    if ! git diff --quiet HEAD --; then
      echo "docker-test.sh: note: uncommitted changes are not sent (HEDGEROW_SEND=index sends the staged state)" >&2
    fi
    ;;
  index) tree="$(git write-tree)" ;;
  *)
    echo "docker-test.sh: HEDGEROW_SEND must be head or index" >&2
    exit 2
    ;;
esac

export_paths="${HEDGEROW_EXPORT:-}"
if [ -n "$export_paths" ]; then
  if ! printf '%s' "$export_paths" | grep -Eq '^[A-Za-z0-9_./ -]+$' \
     || printf '%s' "$export_paths" | grep -Eq '(^| )/|\.\.'; then
    echo "docker-test.sh: HEDGEROW_EXPORT must be relative repository paths" >&2
    exit 2
  fi
fi

image="hedgerow-test:local"
hash="$(tr -d '\r' < ci/test.Dockerfile | sha256sum | cut -c1-12)"
if ! docker image inspect "$image" --format '{{index .Config.Labels "hedgerow.dockerfile"}}' 2>/dev/null | grep -q "$hash"; then
  echo "docker-test.sh: building $image (the first time takes a while)" >&2
  docker build --label owner=hedgerow --label "hedgerow.dockerfile=$hash" -t "$image" -f ci/test.Dockerfile ci >&2
fi

title_args=()
if [ -n "${DEV_TITLE:-}" ]; then title_args=(--label "dev.title=$DEV_TITLE"); fi

# Inside the container: unpack the repository, run the command (output on stderr, because stdout
# carries the exported files), and export the wanted paths after a successful run.
inner='set -e
tar -x -C /src
set +e
"$@" >&2
rc=$?
if [ "$rc" -eq 0 ] && [ -n "$HEDGEROW_EXPORT" ]; then
  # shellcheck disable=SC2086
  tar -c -C /src $HEDGEROW_EXPORT
fi
exit "$rc"'

git archive --format=tar "$tree" \
  | docker run --rm -i \
      --label owner=hedgerow --label "dev.run=$dev_run" ${title_args[@]+"${title_args[@]}"} \
      --name "hedgerow-$dev_run-$$" \
      --cpus 4 --memory 8g \
      --tmpfs /tmp:exec,size=2g \
      -v hedgerow-cargo-target:/cache/target \
      -v hedgerow-cargo-registry:/usr/local/cargo/registry \
      -e CARGO_BUILD_JOBS=4 \
      -e CARGO_TARGET_DIR=/cache/target \
      -e HEDGEROW_EXPORT="$export_paths" \
      -w /src \
      "$image" bash -c "$inner" bash "$@" \
  | { if [ -n "$export_paths" ]; then tar -x -C .; else cat >/dev/null; fi; }
