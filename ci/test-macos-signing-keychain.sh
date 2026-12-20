#!/usr/bin/env bash
# ci/macos-signing-keychain.sh against the real `security` and `codesign`,
# with two throwaway self-signed identities standing in for the Developer ID
# ones: the keychain must hold both, let codesign use them without a prompt,
# keep no .p12 on disk, and leave the search list as it found it once deleted.
#
#   bash ci/test-macos-signing-keychain.sh    (macOS)
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SCRIPT="$HERE/macos-signing-keychain.sh"

failures=0
checks=0
check() { # check <description> <expected> <actual>
	checks=$((checks + 1))
	if [ "$2" = "$3" ]; then
		printf '  ok   %s\n' "$1"
	else
		printf '  FAIL %s (expected %s, got %s)\n' "$1" "$2" "$3"
		failures=$((failures + 1))
	fi
}

TMP="$(mktemp -d)"
cleanup() {
	if [ -f "$TMP/env" ]; then
		kc="$(sed -n 's/^WARREN_SIGN_KEYCHAIN=//p' "$TMP/env" | tail -1)"
		[ -n "$kc" ] && security delete-keychain "$kc" 2> /dev/null
	fi
	rm -rf "$TMP"
}
trap cleanup EXIT

identity() { # identity <name> <extended key usage>: base64 of a .p12
	cat > "$TMP/$1.cnf" << EOF
[req]
distinguished_name=dn
x509_extensions=ext
prompt=no
[dn]
CN=Warren Test $1
[ext]
basicConstraints=critical,CA:false
keyUsage=critical,digitalSignature
extendedKeyUsage=critical,$2
EOF
	openssl req -x509 -newkey rsa:2048 -nodes -keyout "$TMP/$1.key" -out "$TMP/$1.crt" \
		-days 2 -config "$TMP/$1.cnf" 2> /dev/null
	openssl pkcs12 -export -legacy -inkey "$TMP/$1.key" -in "$TMP/$1.crt" \
		-out "$TMP/$1.p12" -passout "pass:$1-password" 2> /dev/null ||
		openssl pkcs12 -export -inkey "$TMP/$1.key" -in "$TMP/$1.crt" \
			-out "$TMP/$1.p12" -passout "pass:$1-password"
	base64 < "$TMP/$1.p12" | tr -d '\n'
}
APP_B64="$(identity application codeSigning)"
INSTALLER_B64="$(identity installer 1.2.840.113635.100.4.13)"
APP_SHA1="$(openssl x509 -in "$TMP/application.crt" -noout -fingerprint -sha1 | cut -d= -f2 | tr -d :)"
SEARCH_BEFORE="$(security list-keychains -d user)"

run() { # run <create|delete> [extra env...]
	env RUNNER_TEMP="$TMP" GITHUB_ENV="$TMP/env" \
		WARREN_CSC_LINK_MACOS_B64="$APP_B64" WARREN_CSC_KEY_PASSWORD_MACOS=application-password \
		WARREN_CSC_INSTALLER_LINK_MACOS_B64="$INSTALLER_B64" \
		WARREN_CSC_INSTALLER_KEY_PASSWORD_MACOS=installer-password \
		"${@:2}" bash "$SCRIPT" "$1" > "$TMP/out" 2>&1
	echo $?
}

echo "a missing secret"
: > "$TMP/env"
check "it fails" 1 "$(run create WARREN_CSC_INSTALLER_LINK_MACOS_B64=)"
check "it hands no keychain on" 0 "$(grep -c WARREN_SIGN_KEYCHAIN "$TMP/env")"
check "it names the missing secret" yes \
	"$(grep -q 'WARREN_CSC_INSTALLER_LINK_MACOS_B64' "$TMP/out" && echo yes || echo no)"

echo "create"
check "it succeeds" 0 "$(run create)"
KC="$(sed -n 's/^WARREN_SIGN_KEYCHAIN=//p' "$TMP/env")"
check "it hands the keychain to the next steps" yes "$([ -n "$KC" ] && [ -e "$KC" ] && echo yes || echo no)"
check "the keychain holds both identities" 2 \
	"$(security find-identity "$KC" | sed -n 's/^ *\([0-9]*\) identities found$/\1/p' | head -1)"
check "no certificate file is left on disk" 0 "$(find "$TMP" -path "$TMP/*.p12" -prune -o -name '*.p12' -print | wc -l | tr -d ' ')"
check "the keychain is on the search list" yes \
	"$(security list-keychains -d user | grep -qF "$KC" && echo yes || echo no)"
check "the keychain never locks on a timeout" yes \
	"$(security show-keychain-info "$KC" 2>&1 | grep -q 'no-timeout' && echo yes || echo no)"
printf 'int main(void){return 0;}\n' > "$TMP/probe.c"
cc -o "$TMP/probe" "$TMP/probe.c"
check "codesign signs from it without a prompt" 0 \
	"$(codesign --force --options runtime --sign "$APP_SHA1" --keychain "$KC" "$TMP/probe" > /dev/null 2>&1; echo $?)"
check "the secrets never reach the log" 0 \
	"$(grep -c -e application-password -e installer-password -e "${APP_B64:0:40}" "$TMP/out")"

echo "delete"
check "it succeeds" 0 "$(env WARREN_SIGN_KEYCHAIN="$KC" bash "$SCRIPT" delete > /dev/null 2>&1; echo $?)"
check "the keychain is gone" no "$([ -e "$KC" ] && echo yes || echo no)"
check "the search list is as it was" "$SEARCH_BEFORE" "$(security list-keychains -d user)"
check "with no keychain it does nothing" 0 \
	"$(env WARREN_SIGN_KEYCHAIN= bash "$SCRIPT" delete > /dev/null 2>&1; echo $?)"

echo "$checks checks, $failures failed"
[ "$failures" -eq 0 ]
