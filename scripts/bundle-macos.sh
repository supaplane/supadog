#!/bin/sh
# Build the supadog desktop app bundle (macOS).
set -eu
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/Library/Caches/supadog/cargo-target}"
cargo build --release -p supadog-gpui
APP="target/Supadog.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$CARGO_TARGET_DIR/release/supadog-desktop" "$APP/Contents/MacOS/supadog-desktop"
cp crates/supadog-ui/assets/logo/supadog.icns "$APP/Contents/Resources/supadog.icns"
cat > "$APP/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleIdentifier</key>
	<string>io.supaplane.supadog.app</string>
	<key>CFBundleName</key>
	<string>supadog</string>
	<key>CFBundleExecutable</key>
	<string>supadog-desktop</string>
	<key>CFBundleIconFile</key>
	<string>supadog</string>
	<key>CFBundleShortVersionString</key>
	<string>0.1.0</string>
	<key>NSHighResolutionCapable</key>
	<true/>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>NSAppTransportSecurity</key>
	<dict>
		<key>NSAllowsLocalNetworking</key>
		<true/>
	</dict>
</dict>
</plist>
PLIST
codesign --force --sign - "$APP" 2>/dev/null || true
echo "bundled $APP"
