#!/bin/bash
# Move the sticky normal mode patches onto a Herdr release, build, and install.
#
#   scripts/normal-mode-update.sh          move to the latest stable release
#   scripts/normal-mode-update.sh 0.9.6    use a specific release, or rebuild it
#   scripts/normal-mode-update.sh master   only check against unreleased code
#
# Each release gets its own branch (normal-mode-v<version>), pushed to the
# "fork" remote. The installed binary is replaced only after the patches apply,
# the tests pass, and the build succeeds. It goes in bin/, which
# /opt/homebrew/bin/herdr links to.
set -euo pipefail

main() {
  local name src out
  src=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)
  out=$src/bin
  export PATH="/opt/homebrew/opt/rustup/bin:/opt/homebrew/opt/zig@0.16/bin:$PATH"
  export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0
  # Tests must not see a Herdr session this runs in.
  for name in $(env | sed -n 's/^\(HERDR[A-Z_]*\)=.*/\1/p'); do unset "$name"; done

  local current base target branch version=${1:-}
  version=${version#v}
  current=$(git -C "$src" branch --show-current)
  base=${current#normal-mode-}
  [ "$base" != "$current" ] || { echo "$src is not on a normal-mode-v* branch"; exit 1; }
  [ -z "$(git -C "$src" status --porcelain)" ] || { echo "Commit or discard changes in $src first"; exit 1; }

  if [ -z "$version" ]; then
    version=$(git -C "$src" ls-remote --tags --refs origin 'v*' | sed -n 's|.*refs/tags/v\([0-9][0-9.]*\)$|\1|p' | sort -V | tail -1)
    [ -n "$version" ] || { echo "Could not find the latest release"; exit 1; }
    if [ "v$version" = "$base" ]; then
      echo "Already on the latest release, $version. To rebuild it anyway, pass the version."
      return
    fi
  fi

  local work=$src-build-$version
  [ ! -e "$work" ] || { echo "$work is left from an earlier run. Finish it, or: git -C $src worktree remove --force $work"; exit 1; }
  echo "==> Fetching $version"
  if [ "$version" = master ]; then
    git -C "$src" fetch -q --depth 1 origin master
    target=$(git -C "$src" rev-parse FETCH_HEAD)
    git -C "$src" worktree add -q --detach "$work" "$current"
  else
    git -C "$src" fetch -q --depth 1 origin "refs/tags/v$version:refs/tags/v$version" --force
    target=v$version
    branch=normal-mode-v$version
    if [ "$branch" = "$current" ]; then
      git -C "$src" worktree add -q --detach "$work" "$current"
    else
      git -C "$src" worktree add -q -b "$branch" "$work" "$current"
    fi
  fi

  cd "$work"
  echo "==> Moving the patches from $base to $version"
  if ! git rebase -q --onto "$target" "$base"; then
    echo
    echo "The patches conflict with $version. Your installed build is unchanged and still works."
    echo "Resolve them in $work (or ask Claude to), then run git rebase --continue."
    exit 1
  fi
  echo "==> Running tests"
  if ! cargo nextest run --locked --status-level fail --final-status-level fail --failure-output final --success-output never; then
    echo
    echo "The patches moved to $version but do not build or pass there. Your installed build is unchanged."
    echo "Fix them in $work (or ask Claude to). To start over: git -C $src worktree remove --force $work"
    [ -z "${branch:-}" ] || [ "$branch" = "$current" ] || echo "and then: git -C $src branch -D $branch"
    exit 1
  fi
  if [ "$version" = master ]; then
    cd "$src"; git -C "$src" worktree remove --force "$work"
    echo "==> The patches work on unreleased Herdr. Nothing was installed."
    return
  fi
  echo "==> Building"
  HERDR_PATCHED_BUILD_UPDATE="run ${src/#$HOME/~}/scripts/normal-mode-update.sh instead" cargo build --release --locked
  mkdir -p "$out"
  [ ! -e "$out/herdr" ] || cp -p "$out/herdr" "$out/herdr.previous"
  cp target/release/herdr "$out/herdr.new" && mv -f "$out/herdr.new" "$out/herdr"
  # Homebrew cannot link its completions while the herdr link is ours.
  mkdir -p "$out/completions"
  "$out/herdr" completion zsh > "$out/completions/_herdr"
  "$out/herdr" completion bash > "$out/completions/herdr"
  "$out/herdr" completion fish > "$out/completions/herdr.fish"
  cd "$src"; git -C "$src" worktree remove --force "$work"
  [ "$branch" = "$current" ] || git -C "$src" switch -q "$branch"
  git -C "$src" push -q -u fork "$branch" || echo "Could not push $branch to your fork; the build is installed anyway."
  echo "==> Installed $("$out/herdr" --version) (patched). Previous build: $out/herdr.previous"
  echo "Detach and start herdr again to use it."
}

main "$@"; exit
