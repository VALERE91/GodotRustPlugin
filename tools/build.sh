#!/usr/bin/env bash
# Builds one plugin's cdylib (debug + release) into addons/<plugin>/bin/ with Godot's naming.
#   tools/build.sh <plugin> <macos|linux|windows>
#   TARGETS=template_debug tools/build.sh ...   only the debug build (CI test runs of the other addons)
# macos: universal (aarch64 + x86_64) .framework with Info.plist, ad-hoc signed.
set -euo pipefail

plugin=$1
platform=$2
root=$(cd "$(dirname "$0")/.." && pwd)
bin="$root/addons/$plugin/bin"
macos_min="11.0"
mkdir -p "$bin"
cd "$root"

# Godot target -> cargo profile (dev = debug assertions on, for the editor and debug exports).
for target in ${TARGETS:-template_debug template_release}; do
	# Class docs (F1, inspector tooltips) only in debug builds: they bloat release binaries.
	if [[ $target == template_debug ]]; then
		profile=dev dir=debug features=(--features docs)
	else
		profile=release dir=release features=()
	fi

	case $platform in
	macos)
		export MACOSX_DEPLOYMENT_TARGET=$macos_min
		for triple in aarch64-apple-darwin x86_64-apple-darwin; do
			cargo build -p "$plugin" --profile $profile ${features[@]+"${features[@]}"} --target $triple
		done
		name="lib$plugin.macos.$target"
		fw="$bin/$name.framework"
		rm -rf "$fw"
		mkdir -p "$fw/Resources"
		lipo -create "target/aarch64-apple-darwin/$dir/lib$plugin.dylib" "target/x86_64-apple-darwin/$dir/lib$plugin.dylib" -output "$fw/$name"
		install_name_tool -id "@rpath/$name.framework/$name" "$fw/$name"
		# Godot's macOS export regenerates the plist unless it has every key below (incl. CFBundleSupportedPlatforms).
		cat > "$fw/Resources/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>$name</string>
<key>CFBundleIdentifier</key><string>io.gamedev4fun.${plugin//_/-}.${target//_/-}</string>
<key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
<key>CFBundleName</key><string>$name</string>
<key>CFBundlePackageType</key><string>FMWK</string>
<key>CFBundleSupportedPlatforms</key><array><string>MacOSX</string></array>
<key>CFBundleShortVersionString</key><string>1.0.0</string>
<key>CFBundleVersion</key><string>1.0.0</string>
<key>LSMinimumSystemVersion</key><string>$macos_min</string>
</dict></plist>
EOF
		codesign --force --sign - "$fw"
		;;
	linux)
		cargo build -p "$plugin" --profile $profile ${features[@]+"${features[@]}"} --target x86_64-unknown-linux-gnu
		out="$bin/lib$plugin.linux.$target.x86_64.so"
		cp "target/x86_64-unknown-linux-gnu/$dir/lib$plugin.so" "$out"
		# DWARF is embedded on Linux (185 MB for the dev build); symbols stay, so backtraces keep names.
		strip --strip-debug "$out"
		;;
	windows)
		cargo build -p "$plugin" --profile $profile ${features[@]+"${features[@]}"} --target x86_64-pc-windows-msvc
		cp "target/x86_64-pc-windows-msvc/$dir/$plugin.dll" "$bin/lib$plugin.windows.$target.x86_64.dll"
		;;
	*)
		echo "unknown platform: $platform" >&2
		exit 1
		;;
	esac
done
ls -1 "$bin"
