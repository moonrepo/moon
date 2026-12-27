#!/usr/bin/env bash

{
# The rest of this script is one group in braces. bash reads a group up to its
# closing brace before it runs any of it. Piped in from curl, a download that
# stops early is then a syntax error and nothing runs. Read line by line, bash
# would run the part that arrived and could exit 0 with moon not installed.

# Copyright 2026 Titon Tech, LLC

# Thanks to Deno for the original script:
# https://github.com/denoland/deno_install/blob/master/install.sh

set -eo pipefail

bin="moon"
arch=$(uname -sm)
version="${1:-latest}"

# If >= v2, use the cargo-dist installer instead!
if [[ $version != 0.* && $version != 1.* ]]; then
	if [[ "$version" == "latest" ]]; then
		script_url="https://github.com/moonrepo/moon/releases/latest/download/moon_cli-installer.sh"
	else
		script_url="https://github.com/moonrepo/moon/releases/download/v${version}/moon_cli-installer.sh"
	fi

	curl --proto '=https' --tlsv1.2 -LsSf "$script_url" | sh
	exit $?
fi

if [[ "$OS" == "Windows_NT" ]]; then
	target="moon-x86_64-pc-windows-msvc.exe"
	bin="moon.exe"
else
	case "$arch" in
	"Darwin x86_64") target="moon-x86_64-apple-darwin" ;;
	"Darwin arm64") target="moon-aarch64-apple-darwin" ;;
	"Linux aarch64") target="moon-aarch64-unknown-linux" ;;
	"Linux x86_64") target="moon-x86_64-unknown-linux" ;;
	*)
		echo "Unsupported system or architecture \"$arch\". Unable to install moon!"
		exit 1
	 ;;
	esac
fi

if [[ "$arch" == "Linux"* ]]; then
	deps=$(ldd --version 2>&1 || true)

	if [[ $deps == *"musl"* ]]; then
		target="$target-musl"
	else
		target="$target-gnu"
	fi
fi

wsl=$(uname -a)
if [[ "$wsl" == *"Microsoft"* || "$wsl" == *"microsoft"* ]]; then
  is_wsl=true
else
  is_wsl=false
fi

if [[ "$version" == "latest" ]]; then
	download_url="https://github.com/moonrepo/moon/releases/latest/download/${target}"
else
	download_url="https://github.com/moonrepo/moon/releases/download/v${version}/${target}"
fi

if [[ -n "$MOON_HOME" ]]; then
	home_dir="$MOON_HOME"
elif [[ -n "$XDG_DATA_HOME" ]]; then
	home_dir="$XDG_DATA_HOME/moon"
else
	home_dir="$HOME/.moon"
fi

if [ -z "$MOON_INSTALL_DIR" ]; then
	install_dir="$home_dir/bin"
else
	install_dir="$MOON_INSTALL_DIR"
fi

bin_path="$install_dir/$bin"

if [ ! -d "$install_dir" ]; then
	mkdir -p "$install_dir"
fi

curl --fail --location --progress-bar --output "$bin_path" "$download_url"
chmod +x "$bin_path"

echo "Successfully installed moon to $bin_path"
echo "Manually update PATH in your shell to get started!"
echo
echo "  export PATH=\"$install_dir:\$PATH\""
echo
echo "Need help? Join our Discord https://discord.gg/qCh9MEynv2"

if [[ "$MOON_DEBUG" == "true" ]]; then
	echo
	echo "arch=$arch"
	echo "target=$target"
	echo "download_url=$download_url"
	echo "bin_path=$bin_path"
	echo "is_wsl=$is_wsl"
	echo "deps=$deps"
fi
}
