#!/bin/sh
# Builds the demo for the iOS simulator, installs it, drives it with the UI
# test in uitests/, and leaves the screenshots and the app's log in $OUT.
#
# Needs a Mac with Xcode, the aarch64-apple-ios-sim Rust target and XcodeGen.
set -eu

root=$(cd "$(dirname "$0")/../../.." && pwd)
out=${OUT:-$root/target/ios-demo}
device=${DEVICE:-iPhone 16}
target=aarch64-apple-ios-sim
bundle=rs.iced.ios-demo

mkdir -p "$out/shots"
cd "$root"

cargo build --release --target "$target" -p ios_demo

app="$out/ios_demo.app"
rm -rf "$app"
mkdir -p "$app"
cp "target/$target/release/ios_demo" "$app/"
cp examples/ios_demo/ios/Info.plist "$app/"
codesign --force --sign - "$app"

udid=$(xcrun simctl list devices available -j | DEVICE="$device" python3 -c '
import json, os, sys
devices = [d for runtime, ds in json.load(sys.stdin)["devices"].items() if "iOS" in runtime for d in ds]
named = [d for d in devices if d["name"] == os.environ["DEVICE"]]
phones = [d for d in devices if d["name"].startswith("iPhone")]
print((named or phones)[-1]["udid"])
')
echo "Simulator: $udid"

# The software keyboard only comes up with no hardware keyboard attached.
defaults write com.apple.iphonesimulator ConnectHardwareKeyboard -bool false
defaults write com.apple.iphonesimulator DevicePreferences -dict-add "$udid" \
    '<dict><key>ConnectHardwareKeyboard</key><false/></dict>'

xcrun simctl boot "$udid" 2>/dev/null || true
xcrun simctl bootstatus "$udid" -b
xcrun simctl install "$udid" "$app"

cd examples/ios_demo/ios/uitests
xcodegen generate --quiet
status=0
TEST_RUNNER_SHOT_DIR="$out/shots" xcodebuild test \
    -project DemoUITests.xcodeproj \
    -scheme UITests \
    -destination "id=$udid" \
    -resultBundlePath "$out/result.xcresult" \
    > "$out/xcodebuild.log" 2>&1 || status=$?
grep -E 'Test Case|error:|XCTAssert|Executed' "$out/xcodebuild.log" | tail -20

xcrun simctl io "$udid" screenshot "$out/shots/99-end.png" || true
data=$(xcrun simctl get_app_container "$udid" "$bundle" data)
cp "$data/tmp/ios_demo.log" "$out/" || true
cat "$out/ios_demo.log" || true

exit "$status"
