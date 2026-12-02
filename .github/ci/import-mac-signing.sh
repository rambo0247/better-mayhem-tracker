#!/bin/sh
# Puts the release signing certificate in a keychain of its own and names it to
# package.ts in BMT_MAC_SIGNING_IDENTITY. macOS ties each user's Screen Recording,
# Microphone and Input Monitoring grants to this certificate: a release signed with
# any other loses them all on update.
#
# Env: MAC_SIGNING_P12 (the .p12, base64), MAC_SIGNING_P12_PASSWORD, RUNNER_TEMP,
# GITHUB_ENV
set -eu

: "${MAC_SIGNING_P12:?the MAC_SIGNING_P12 secret is not set}"
: "${MAC_SIGNING_P12_PASSWORD:?the MAC_SIGNING_P12_PASSWORD secret is not set}"

keychain="$RUNNER_TEMP/signing.keychain-db"
p12="$RUNNER_TEMP/signing.p12"
password=$(openssl rand -hex 16)

printf '%s' "$MAC_SIGNING_P12" | base64 --decode > "$p12"
security create-keychain -p "$password" "$keychain"
# No timeout, so the keychain stays unlocked through the build
security set-keychain-settings "$keychain"
security unlock-keychain -p "$password" "$keychain"
security import "$p12" -k "$keychain" -P "$MAC_SIGNING_P12_PASSWORD" -T /usr/bin/codesign
rm "$p12"
# Lets codesign use the key without a prompt
security set-key-partition-list -S apple-tool:,apple: -s -k "$password" "$keychain" > /dev/null
# codesign finds identities only in keychains on the search list
security list-keychains -d user -s "$keychain" $(security list-keychains -d user | tr -d '"')

identity=$(security find-identity -p codesigning "$keychain" | sed -n 's/^ *1) \([0-9A-F]\{40\}\) .*/\1/p')
test -n "$identity" || { echo "No code signing identity in MAC_SIGNING_P12"; exit 1; }
echo "BMT_MAC_SIGNING_IDENTITY=$identity" >> "$GITHUB_ENV"
echo "Signing with $identity"
