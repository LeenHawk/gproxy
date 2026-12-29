#!/usr/bin/env bash
# Run only in the release job, after the platform packages have been merged.
set -euo pipefail
: "${GH_TOKEN:?}" "${UPDATE_SIGNING_PRIVATE_KEY_B64:?}" "${GITHUB_SHA:?}" "${GITHUB_REF:?}"
test "$GITHUB_EVENT_NAME" = push
test "$(git rev-parse HEAD)" = "$GITHUB_SHA"
out=target/packages
packages=("$out"/gproxy-*)
test -s "${packages[0]}"

publish() {
  local channel=$1 tag=$2
  python3 scripts/gproxy-package.py manifest --channel "$channel"
  if [ "$channel" = alpha ] && [ "$tag" != alpha ]; then
    gh release create "$tag" --verify-tag --prerelease --latest=false \
      --title "GPROXY $tag" \
      --notes "Preview of version 5. Version 4 does not update to it. To move an installation, see crates/cli/migration.md." \
      "${packages[@]}" "$out/SHA256SUMS" "$out/update.json"
    return
  fi
  if [ "$channel" = release ]; then
    # gproxy 4 reads manifest.json of the latest release.
    local last
    last=$(gh release list --limit 200 --exclude-pre-releases --exclude-drafts \
      --json tagName --jq '[.[].tagName | select(startswith("v4."))][0]')
    gh release download "$last" --pattern manifest.json --dir target/v4 --clobber
    gh release create "$tag" --verify-tag --latest --generate-notes \
      "${packages[@]}" "$out/SHA256SUMS" "$out/update.json" target/v4/manifest.json
    return
  fi

  if ! gh release view "$tag" >/dev/null 2>&1; then
    gh release create "$tag" --target "$GITHUB_SHA" --prerelease --latest=false \
      --title "GPROXY $channel" --notes "Build $GITHUB_SHA" \
      "${packages[@]}" "$out/SHA256SUMS" "$out/update.json"
    return
  fi
  # Keep the old signed index until the new packages are all in place.
  gh release upload "$tag" --clobber "${packages[@]}" "$out/SHA256SUMS"
  gh release upload "$tag" --clobber "$out/update.json"
  gh api --method PATCH "repos/{owner}/{repo}/git/refs/tags/$tag" \
    -f sha="$GITHUB_SHA" -F force=true >/dev/null
  gh release edit "$tag" --prerelease --latest=false --notes "Build $GITHUB_SHA"
  # Packages of gproxy 4 have no version in their name and stay for its users.
  gh release view "$tag" --json assets --jq '.assets[].name' | while IFS= read -r name; do
    if [[ "$name" =~ ^gproxy-([a-z]+-)?[0-9]+\. && ! -e "$out/$name" ]]; then
      gh release delete-asset "$tag" "$name" --yes
    fi
  done
}

# Combine the images of both architectures under each tag given.
publish_image() {
  local image="ghcr.io/${GITHUB_REPOSITORY_OWNER,,}/gproxy" arch tag tags=() parts=()
  for arch in amd64 arm64; do
    docker load --input "$out/gproxy-container-linux-$arch.tar.gz"
    docker tag gproxy:local "$image:sha-$GITHUB_SHA-$arch"
    docker push "$image:sha-$GITHUB_SHA-$arch"
    parts+=("$image:sha-$GITHUB_SHA-$arch")
  done
  for tag in "$@"; do tags+=(--tag "$image:$tag"); done
  docker buildx imagetools create "${tags[@]}" "${parts[@]}"
}

printf '%s' "$GH_TOKEN" | docker login ghcr.io --username "$GITHUB_ACTOR" --password-stdin

case "$GITHUB_REF" in
  refs/heads/dev)
    publish dev nightly
    publish_image dev ;;
  refs/heads/main)
    # A release push updates main and its tag atomically.
    if ! git tag --points-at HEAD | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+$'; then
      publish beta staging
      publish_image beta
    fi ;;
  refs/tags/v*)
    tag=${GITHUB_REF#refs/tags/}
    [[ "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+(-alpha\.[0-9]+)?$ ]]
    version=$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml","rb"))["workspace"]["package"]["version"])')
    test "$tag" = "v$version"
    if [[ "$version" == *-alpha.* ]]; then
      # The versions before 5 read latest, staging and nightly. An alpha leaves
      # all three alone.
      git merge-base --is-ancestor HEAD origin/v5
      publish alpha "$tag"
      publish alpha alpha
      publish_image "$version" alpha
      exit
    fi
    git merge-base --is-ancestor HEAD origin/main
    publish release "$tag"
    publish beta staging
    publish_image "$version" latest beta ;;
  *) echo "This ref has no publication channel" >&2; exit 1 ;;
esac
