# shellcheck shell=bash
# The Windows SDK installs one signtool per version and architecture, and the
# hosted runner puts none of them on PATH. SimplySign's smart card driver is
# x64, so the x64 one signs.

# windows_signtool_dir <Windows Kits bin directory>: prints the x64 directory of
# the newest SDK version that ships signtool.exe, fails when none does.
windows_signtool_dir() {
	local newest
	newest="$(find "$1" -mindepth 3 -maxdepth 3 -path '*/x64/signtool.exe' 2> /dev/null |
		sort -V | tail -1)"
	if [ -z "$newest" ]; then
		echo "no x64 signtool.exe under $1" >&2
		return 1
	fi
	dirname "$newest"
}
