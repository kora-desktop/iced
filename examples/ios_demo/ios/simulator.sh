#!/bin/sh
# Builds the demo for the iOS simulator, installs it, drives it with the UI
# test in uitests/, and leaves the screenshots and the app's log in $OUT. The simulators are its
# own, made for the run and deleted after it.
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

# Makes a new simulator of the type $1, or else of the last iPhone whose name contains $2, on
# the newest iOS that runs one. Never takes one that is there: it may hold somebody's apps.
simulator() {
    xcrun simctl list -j runtimes devicetypes | DEVICE="$1" KIND="$2" python3 -c '
import json, os, subprocess, sys
listed = json.load(sys.stdin)
types = [t for t in listed["devicetypes"] if t["name"].startswith("iPhone")]
named = [t for t in types if t["name"] == os.environ["DEVICE"]]
phones = [t for t in types if os.environ["KIND"] in t["name"]]
runtimes = [r for r in listed["runtimes"] if r["isAvailable"] and r["name"].startswith("iOS")]
runtimes.sort(key=lambda r: [int(n) for n in r["version"].split(".")], reverse=True)
for kind in named + phones[::-1]:
    for runtime in runtimes:
        made = subprocess.run(
            ["xcrun", "simctl", "create", os.environ.get("SIMULATOR_NAME", "iced-demo"),
             kind["identifier"], runtime["identifier"]],
            capture_output=True, text=True)
        if made.returncode == 0:
            print(made.stdout.strip())
            print("Made an", kind["name"], "on", runtime["name"], file=sys.stderr)
            sys.exit()
sys.exit("No iOS simulator could be made: " + (made.stdout + made.stderr if runtimes and phones else "no runtime"))
'
}
udid=
discard() {
    [ -n "$udid" ] || return 0
    xcrun simctl shutdown "$udid" 2>/dev/null || true
    xcrun simctl delete "$udid" || true
    udid=
}
trap discard EXIT
trap 'exit 1' INT TERM HUP
udid=$(simulator "$device" "")
echo "Simulator: $udid"

# The software keyboard only comes up with no hardware keyboard attached.
defaults write com.apple.iphonesimulator ConnectHardwareKeyboard -bool false
defaults write com.apple.iphonesimulator DevicePreferences -dict-add "$udid" \
    '<dict><key>ConnectHardwareKeyboard</key><false/></dict>'

xcrun simctl boot "$udid" 2>/dev/null || true
xcrun simctl bootstatus "$udid" -b

# The text test needs the Japanese Romaji keyboard next to English, with autocorrection
# and predictions on. Keyboards are read at boot, so boot again.
prefs() { xcrun simctl spawn "$udid" defaults write "$@"; }
prefs -g AppleKeyboards -array 'en_US@sw=QWERTY;hw=Automatic' \
    'ja_JP-Romaji@sw=QWERTY-Japanese;hw=Automatic' 'emoji@sw=Emoji'
prefs -g AppleKeyboardsExpanded -int 1
prefs com.apple.Preferences KeyboardAutocorrection -bool true
prefs com.apple.Preferences KeyboardPrediction -bool true
xcrun simctl shutdown "$udid"
xcrun simctl boot "$udid"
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
# Why the app stopped, if it crashed: its crash reports and its last system log lines.
for report in "$HOME"/Library/Logs/DiagnosticReports/ios_demo*; do
    [ -e "$report" ] && cp "$report" "$out/crash-$(basename "$report").txt"
done
xcrun simctl spawn "$udid" log show --last 30m --style compact \
    --predicate 'process == "ios_demo"' 2>/dev/null | tail -300 > "$out/system-log.txt" || true
data=$(xcrun simctl get_app_container "$udid" "$bundle" data)
cp "$data/tmp/ios_demo.log" "$out/" || true
cat "$out/ios_demo.log" || true

# What reached the chat screen's composer, from the app's log.
log="$out/ios_demo.log"
check() {
    if grep -qE "$2" "$log"; then result=PASS; else result=FAIL; status=1; fi
    echo "$result $1" | tee -a "$out/checks.txt"
}
check "1e safe area counts the keyboard" '^chat safe area: top [0-9.]+ bottom [1-9][0-9]{2}'
check "1b autocorrection: helo became hello or help" '^composer "[Hh]el(lo|p) '
check "1b suggestion bar: teh became the" '^composer "[Hh]el(lo|p|o) the '
check "1c double tap selected the word" '^composer "wonderful afternoon tea" at 0:(9 from 0:0|0 from 0:9)$'
check "1c the end handle extended the selection" '^composer "wonderful afternoon tea" at 0:(1[0-9]|2[0-3]) from 0:0$'
check "1c menu: select all" '^composer "wonderful afternoon tea" at 0:(23 from 0:0|0 from 0:23)$'
check "1c menu: copy, then paste over a word" '^composer "wonderful afternoon tea afternoon tea"'
check "1c menu: cut" '^composer " afternoon tea afternoon tea"'
check "1d paste from another app" '^chat pasted " from another app"'
check "1d cut" '^chat copied "[Hh]el(lo|p|o) the +from another app"'
check "1d system menu paste of another app's text" '^composer "[^"]*from_the_runner'
check "1c UIKit's text interaction is on" 'text interaction on'
check "1d the edit menu's paste" '^.*paste Some'
if grep -q '^PASS' "$out/shots/select-all-handles.txt" 2>/dev/null; then result=PASS; else result=FAIL; status=1; fi
echo "$result 1c UIKit's highlight covers all the text after Select All: $(cat "$out/shots/select-all-handles.txt" 2>/dev/null)" | tee -a "$out/checks.txt"
if grep -q '^PASS' "$out/shots/menu-paste.txt" 2>/dev/null; then result=PASS; else result=FAIL; status=1; fi
echo "$result 1d no Allow Paste prompt from the system menu: $(cat "$out/shots/menu-paste.txt" 2>/dev/null)" | tee -a "$out/checks.txt"
check "1a Japanese composition committed" '^composer "[^"]*(日本|にほん)'
copied=$(grep '^chat copied ' "$log" | tail -1 | sed 's/^chat copied "\(.*\)"$/\1/')
host=$(xcrun simctl pbpaste "$udid" || true)
echo "clipboard on the host: $host" | tee -a "$out/checks.txt"
if [ -n "$copied" ] && [ "$host" = "$copied" ]; then
    echo "PASS 1d copy reaches other apps" | tee -a "$out/checks.txt"
else
    echo "FAIL 1d copy reaches other apps (copied '$copied')" | tee -a "$out/checks.txt"
    status=1
fi

# Redraws come from the display link at the screen's maximum rate, on a
# ProMotion phone, which goes above 60 Hz only because Info.plist sets
# CADisableMinimumFrameDurationOnPhone.
discard
udid=$(simulator "${PRO_DEVICE:-iPhone 16 Pro}" Pro)
echo "Frame rate simulator: $udid"
xcrun simctl boot "$udid" 2>/dev/null || true
xcrun simctl bootstatus "$udid" -b
xcrun simctl install "$udid" "$app"

# frame_rate SUFFIX: one measurement, in files named after SUFFIX. The app redraws for three
# seconds to warm up and counts three more; the display link pauses after. Passes when the
# link is set to the screen's maximum and both it and the redraws ran at 80% of it or more.
# A loaded runner stalls for a moment now and then (50 Hz of 60 seen in a one second count);
# a 30 Hz link, or redraws not driven by the link, stays well under that.
frame_rate() {
    data=$(xcrun simctl get_app_container "$udid" "$bundle" data)
    rm -f "$data/tmp/ios_demo.log"
    xcrun simctl launch --terminate-running-process "$udid" "$bundle" --frame-rate
    # The count comes after about six seconds; a slow runner gets up to a minute.
    for _ in $(seq 60); do
        grep -q '^frame rate: ' "$data/tmp/ios_demo.log" 2>/dev/null && break
        sleep 1
    done
    sleep 2
    cp "$data/tmp/ios_demo.log" "$out/frame-rate$1.log" || true
    xcrun simctl terminate "$udid" "$bundle" || true
    cat "$out/frame-rate$1.log" || true
    awk '
        /^display link: preferredFrameRateRange / {
            max = $NF + 0; range = ($4 + 0 == max && $6 + 0 == max && $8 + 0 == max)
        }
        /^display link: preferredFramesPerSecond / { max = $NF + 0; range = ($4 + 0 == max) }
        # The longest run of vsyncs is the one that drove the counted redraws.
        /^display link: paused after / { if ($5 + 0 > most) { most = $5 + 0; vsyncs = $5 / $8 } }
        /^frame rate: / { frames = $3 / $6 }
        END {
            printf "screen maximum %s Hz, display link %.1f Hz, redraws %.1f Hz\n", max, vsyncs, frames
            exit !(max >= 60 && range && vsyncs >= 0.8 * max && frames >= 0.8 * max)
        }' "$out/frame-rate$1.log" > "$out/frame-rate$1.txt"
}
if frame_rate ""; then
    result=PASS
else
    echo "Frame rate: $(cat "$out/frame-rate.txt"); measuring once more before failing."
    if frame_rate "-retry"; then result=PASS; else result=FAIL; status=1; fi
    cp "$out/frame-rate-retry.txt" "$out/frame-rate.txt"
fi
echo "$result 3a the display link paces redraws at the screen's maximum rate: $(cat "$out/frame-rate.txt")" | tee -a "$out/checks.txt"

exit "$status"
