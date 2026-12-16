# shellcheck shell=bash
# A keychain from `security create-keychain` locks itself after 300 s, and a
# codesign that meets a locked keychain on a runner waits forever for a
# password. Called with no option, set-keychain-settings removes both the
# timeout and the lock on sleep.
ios_signing_keychain_create() { # ios_signing_keychain_create <keychain>
	security create-keychain -p "" "$1" &&
		security set-keychain-settings "$1"
}
