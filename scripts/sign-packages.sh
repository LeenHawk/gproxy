#!/usr/bin/env bash
# Sign the packages for phones and Alpine Linux with the keys of gproxy 4.
# Run only in the release job.
set -euo pipefail
: "${ANDROID_SIGNING_KEYSTORE_B64:?}" "${ANDROID_SIGNING_KEYSTORE_PASSWORD:?}" "${ANDROID_SIGNING_KEY_ALIAS:?}"
: "${ALPINE_SIGNING_PRIVATE_KEY_B64:?}" "${OHOS_SIGNING_MATERIAL:?}" "${OHOS_SIGNING_PASSWORD:?}"
out=target/packages
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
umask 077

tools=$(find "$ANDROID_HOME/build-tools" -mindepth 1 -maxdepth 1 | sort -V | tail -n 1)
base64 -d <<< "$ANDROID_SIGNING_KEYSTORE_B64" > "$work/key.jks"
options=(--ks "$work/key.jks" --ks-pass env:ANDROID_SIGNING_KEYSTORE_PASSWORD --ks-key-alias "$ANDROID_SIGNING_KEY_ALIAS")
if [ -n "${ANDROID_SIGNING_KEY_PASSWORD:-}" ]; then
  options+=(--key-pass env:ANDROID_SIGNING_KEY_PASSWORD)
fi
for package in "$out"/gproxy-desktop-*-android.apk; do
  "$tools/zipalign" -P 16 4 "$package" "$work/aligned.apk"
  "$tools/apksigner" sign "${options[@]}" --v4-signing-enabled false --out "$work/signed.apk" "$work/aligned.apk"
  "$tools/apksigner" verify "$work/signed.apk"
  install -m 644 "$work/signed.apk" "$package"
  rm "$work/aligned.apk" "$work/signed.apk"
done

base64 -d <<< "$ALPINE_SIGNING_PRIVATE_KEY_B64" > "$work/gproxy-alpine.rsa"
openssl pkey -in "$work/gproxy-alpine.rsa" -pubout | cmp - distribution/gproxy-alpine.rsa.pub
docker run --rm --volume "$PWD:/work" --volume "$work:/key:ro" --workdir "/work/$out" \
  docker.io/library/alpine:3.25 sh -euc '
    apk adbsign --allow-untrusted --reset-signatures --sign-key /key/gproxy-alpine.rsa gproxy-desktop-*-musl.apk
    apk verify --keys-dir /work/distribution gproxy-desktop-*-musl.apk
  '

field() { python3 -c 'import json, os, sys; print(json.loads(os.environ["OHOS_SIGNING_MATERIAL"])[sys.argv[1]])' "$1"; }
field certificate | base64 -d > "$work/release.cer"
field profile | base64 -d > "$work/release.p7b"
field keystore | base64 -d > "$work/release.p12"
signer=target/ohos-signer/hap-sign-tool.jar
for package in "$out"/gproxy-desktop-*-ohos.hap; do
  # Java reads the passwords from a file, so they are in no process list.
  printf '"%s"\n' -jar "$signer" sign-app -mode localSign -signAlg SHA256withECDSA \
    -keyAlias "$(field keyAlias)" -keyPwd "$OHOS_SIGNING_PASSWORD" \
    -keystoreFile "$work/release.p12" -keystorePwd "$OHOS_SIGNING_PASSWORD" \
    -appCertFile "$work/release.cer" -profileFile "$work/release.p7b" \
    -inFile "$package" -outFile "$work/signed.hap" > "$work/options"
  java "@$work/options"
  java -jar "$signer" verify-app -inFile "$work/signed.hap" \
    -outCertChain "$work/chain.cer" -outProfile "$work/profile.p7b"
  install -m 644 "$work/signed.hap" "$package"
  rm "$work/signed.hap"
done
