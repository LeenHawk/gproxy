#!/usr/bin/env bash
# Run only in the release job, after the platform packages have been merged.
set -euo pipefail
: "${GH_TOKEN:?}" "${UPDATE_SIGNING_PRIVATE_KEY_B64:?}" "${GITHUB_SHA:?}" "${GITHUB_REF:?}"
test "$GITHUB_EVENT_NAME" = push
test "$(git rev-parse HEAD)" = "$GITHUB_SHA"
out=target/packages
packages=("$out"/gpmux-*)
test -s "${packages[0]}"

publish() {
  local channel=$1 tag=$2
  python3 scripts/gpmux-package.py manifest --channel "$channel"
  if [ "$channel" = release ]; then
    gh release create "$tag" --verify-tag --latest --generate-notes \
      "${packages[@]}" "$out/SHA256SUMS" "$out/manifest.json"
    return
  fi

  if ! gh release view "$tag" >/dev/null 2>&1; then
    gh release create "$tag" --target "$GITHUB_SHA" --prerelease --latest=false \
      --title "gpmux $channel" --notes "Build $GITHUB_SHA" \
      "${packages[@]}" "$out/SHA256SUMS" "$out/manifest.json"
    return
  fi
  # Keep the old signed index until the new packages are all in place.
  gh release upload "$tag" --clobber "${packages[@]}" "$out/SHA256SUMS"
  gh release upload "$tag" --clobber "$out/manifest.json"
  gh api --method PATCH "repos/{owner}/{repo}/git/refs/tags/$tag" \
    -f sha="$GITHUB_SHA" -F force=true >/dev/null
  gh release edit "$tag" --prerelease --latest=false --notes "Build $GITHUB_SHA"
  gh release view "$tag" --json assets --jq '.assets[].name' | while IFS= read -r name; do
    if [[ "$name" == gpmux-* && ! -e "$out/$name" ]]; then
      gh release delete-asset "$tag" "$name" --yes
    fi
  done
}

case "$GITHUB_REF" in
  refs/heads/dev)
    publish dev nightly ;;
  refs/heads/main)
    # A release push updates main and its tag atomically.
    if ! git tag --points-at HEAD | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+$'; then
      publish beta staging
    fi ;;
  refs/tags/v*)
    tag=${GITHUB_REF#refs/tags/}
    [[ "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]]
    version=$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml","rb"))["workspace"]["package"]["version"])')
    test "$tag" = "v$version"
    git merge-base --is-ancestor HEAD origin/main
    publish release "$tag"
    publish beta staging ;;
  *) echo "This ref has no publication channel" >&2; exit 1 ;;
esac
