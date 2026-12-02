#!/bin/sh
# Drives the example on a booted emulator and saves screenshots and logs to $1:
# launch, tap, drag, two fingers, the soft keyboard, rotation with a display cutout,
# background and foreground, the GLES backend and the software renderer.
# Positions are in iced's logical pixels, measured from the window's top-left corner.
set -u
out=${1:-shots}
mkdir -p "$out"
cd "$(dirname "$0")/.."
apk=gradle/app/build/outputs/apk/debug/app-debug.apk
app=rs.iced.android
n=0
failed=0

# Every adb call gets a deadline, so a stuck step shows in the log instead of hanging the job.
adb_bin=$(command -v adb)
adb() { timeout 120 "$adb_bin" "$@"; }
note() { echo "== $*"; echo "== $*" >> "$out/steps.txt"; }
shot() {
    n=$((n + 1))
    file=$(printf '%s/%02d-%s.png' "$out" "$n" "$1")
    adb exec-out screencap -p > "$file"
    echo "   $file"
}
check() {
    if eval "$2"; then note "PASS $1"; else note "FAIL $1"; failed=1; fi
}
running() { [ -n "$(adb shell pidof $app | tr -d '\r')" ]; }
launch() { adb shell am start -W -n $app/.MainActivity > /dev/null; sleep "${1:-4}"; adb shell am broadcast -a android.intent.action.CLOSE_SYSTEM_DIALOGS > /dev/null; }

# The app logs its window size and safe area in logical pixels; the scale is the density.
scale() { adb shell wm density | tr -d '\r' | awk '{d=$NF} END {print d / 160}'; }
inset() {
    adb logcat -d -s iced:I | grep 'safe area:' | tail -1 |
        sed 's/.*safe area: //' | awk -v k="$1" '{for (i = 1; i < NF; i++) if ($i == k) printf "%d", $(i + 1)}'
}
px() { awk -v v="$1" -v s="$(scale)" 'BEGIN {printf "%d", v * s}'; }
# tap X Y: logical pixels inside the safe area.
tap() { adb shell input tap "$(px "$(($(inset left) + $1))")" "$(px "$(($(inset top) + $2))")"; }
swipe() {
    adb shell input swipe "$(px "$(($(inset left) + $1))")" "$(px "$(($(inset top) + $2))")" \
        "$(px "$(($(inset left) + $3))")" "$(px "$(($(inset top) + $4))")" "$5"
}
keyboard_shown() { adb shell dumpsys input_method | grep -q 'mInputShown=true'; }
# The emulator runs the app slowly: wait until it logs a line, up to 20 s.
logged() { adb logcat -d -s iced:I | grep -c -F "$1"; }
wait_logged() {
    for _ in $(seq 40); do [ "$(logged "$1")" -ge "${2:-1}" ] && return 0; sleep 0.5; done
    return 1
}

# Layout of the screen (lib.rs): 12 px padding, then the header panel, the tap panel and
# the input panel, 12 px apart; the touch pad fills the rest.
button_x=60
button_y=136
input_x=200
input_y=219
pad_y=360

# A cold emulator often shows "Pixel Launcher isn't responding" over everything.
adb shell settings put global hide_error_dialogs 1
adb shell am broadcast -a android.intent.action.CLOSE_SYSTEM_DIALOGS > /dev/null
# sendevent writes to /dev/input, which needs root; restarting adbd now keeps it away from the app.
adb root > /dev/null; sleep 3; adb wait-for-device
# Right after boot the emulator's CPU is saturated and a starting app can miss the 5 s input
# deadline; with error dialogs hidden, Android then kills it. Wait for the load to settle.
for _ in $(seq 60); do
    load=$(adb shell cat /proc/loadavg | awk '{print int($1)}')
    [ "${load:-99}" -lt 4 ] && break
    sleep 5
done
note "load average before launch: $(adb shell cat /proc/loadavg | tr -d '\r')"
adb logcat -c
adb logcat -G 16M > /dev/null 2>&1
adb install -r "$apk" > /dev/null || { note "FAIL install"; exit 1; }

note "launch"
launch 6
check "app running after launch" running
check "window size logged" "adb logcat -d -s iced:I | grep -q 'window: '"
check "safe area logged" "adb logcat -d -s iced:I | grep -q 'safe area: '"
if ! adb logcat -d -s iced:I | grep -q 'window: '; then
    # No window yet: save where every thread of the app is waiting.
    adb root > /dev/null; sleep 2
    adb shell debuggerd -b "$(adb shell pidof $app | tr -d '\r')" > "$out/stuck-threads.txt" 2>&1
fi
check "video decoding" "adb logcat -d -s iced:I | grep -q 'video: decoding'"
check "video layer attached" "adb logcat -d -s iced:I | grep -q 'video: layer on window'"
shot launch
adb logcat -d > "$out/logcat-launch.txt"
adb shell dumpsys SurfaceFlinger --list > "$out/surfaceflinger-layers.txt"

note "tap the button three times"
tap $button_x $button_y; tap $button_x $button_y; tap $button_x $button_y
sleep 1
shot tap

note "drag one finger across the touch pad"
swipe 60 $pad_y 320 $((pad_y + 220)) 1500
shot drag-after

note "two fingers on the touch pad"
dev=$(adb shell getevent -pl | tr -d '\r' |
    awk '/^add device/ {d = $NF} /ABS_MT_POSITION_X/ {print d; exit}')
max_x=$(adb shell getevent -pl "$dev" | tr -d '\r' | awk '/ABS_MT_POSITION_X/ {for (i = 1; i <= NF; i++) if ($i == "max") print $(i + 1)}' | tr -d ',')
max_y=$(adb shell getevent -pl "$dev" | tr -d '\r' | awk '/ABS_MT_POSITION_Y/ {for (i = 1; i <= NF; i++) if ($i == "max") print $(i + 1)}' | tr -d ',')
size=$(adb shell wm size | tr -d '\r' | awk '{print $NF}')
width=${size%x*}
height=${size#*x}
note "touch device $dev, range ${max_x}x${max_y}, screen ${width}x${height}"
ev() { printf 'sendevent %s %s %s %s;' "$dev" "$1" "$2" "$3"; }
finger() {
    # finger SLOT ID X Y: logical pixels inside the safe area.
    x=$(px "$(($(inset left) + $3))")
    y=$(px "$(($(inset top) + $4))")
    printf '%s%s%s%s' "$(ev 3 47 "$1")" "$(ev 3 57 "$2")" \
        "$(ev 3 53 $((x * max_x / width)))" "$(ev 3 54 $((y * max_y / height)))"
}
adb shell "$(finger 0 1 100 $((pad_y + 60)))$(finger 1 2 280 $((pad_y + 60)))$(ev 1 330 1)$(ev 0 0 0)"
for step in 1 2 3 4 5 6; do
    adb shell "$(finger 0 1 100 $((pad_y + 60 + step * 25)))$(finger 1 2 280 $((pad_y + 60 + step * 25)))$(ev 0 0 0)"
done
sleep 1
shot two-fingers-down
adb shell "$(ev 3 47 0)$(ev 3 57 -1)$(ev 3 47 1)$(ev 3 57 -1)$(ev 1 330 0)$(ev 0 0 0)"
sleep 1

note "focus the text input: the soft keyboard opens"
tap $input_x $input_y
# A slow emulator takes seconds to slide the keyboard in; key taps before that reach the app
# and unfocus the input. Wait until the app's safe area makes room for it.
keyboard_up() { [ "$(inset bottom)" -gt 100 ]; }
for _ in $(seq 40); do keyboard_shown && keyboard_up && break; sleep 0.5; done
sleep 1
check "soft keyboard shown" "keyboard_shown && keyboard_up"
shot keyboard-open

note "type on the keyboard's own keys: the IME composes, then commits"
# The keyboard covers the bottom inset. On the emulator's LatinIME the letter rows start
# about a fifth of the way down it, and the action key sits bottom right.
keys_top=$((height - $(px "$(inset bottom)")))
keys_h=$((height - keys_top))
note "keyboard from y=$keys_top px, $keys_h px tall"
row1=$((keys_top + keys_h * 225 / 1000))
row3=$((keys_top + keys_h * 576 / 1000))
row4=$((keys_top + keys_h * 752 / 1000))
key() { adb shell input tap $((width * (2 * $1 + 1) / 20)) "$row1"; sleep 0.5; }
key 4; key 5; key 9; key 2  # t y p e
sleep 3
shot keyboard-composing
note "the keyboard's backspace twice"
adb shell input tap $((width * 958 / 1000)) "$row3"; sleep 0.5
adb shell input tap $((width * 958 / 1000)) "$row3"; sleep 3
shot keyboard-ime-backspace
note "type with key events, delete one with a key event"
adb shell input text 'd%siced'
# Key events and the IME's text reach the app on separate queues; let the text land first.
wait_logged 'iced"' || sleep 3
adb shell input keyevent KEYCODE_DEL
wait_logged 'ice"' || sleep 3
shot keyboard-typed
note "the keyboard's action key sends"
adb shell input tap $((width * 92 / 100)) "$row4"
check "the action key sent the draft" "wait_logged 'sent: '"
shot keyboard-sent-by-action
note "Enter as a key event sends too"
adb shell input text 'again'
adb shell input keyevent KEYCODE_ENTER
check "Enter sent the draft intact" "wait_logged 'sent: \"again\"'"
shot keyboard-sent-by-enter

note "type a phrase with key events, as adb and hardware keyboards do: every character arrives"
adb shell input text 'from%sa%sphone'
adb shell input keyevent KEYCODE_ENTER
check "key events typed the phrase intact" "wait_logged 'sent: \"from a phone\"'"
shot keyboard-phrase-keys
note "type a phrase on the keyboard's own keys, word by word"
row2=$((keys_top + keys_h * 400 / 1000))
# LatinIME's letter rows: ten keys, nine keys offset by half a key, then seven between
# the shift and backspace keys.
tap_letter() {
    for row in qwertyuiop asdfghjkl zxcvbnm; do
        i=$(expr index "$row" "$1")
        [ "$i" -gt 0 ] || continue
        case $row in
            q*) adb shell input tap $((width * (2 * i - 1) / 20)) "$row1" ;;
            a*) adb shell input tap $((width * (2 * i) / 20)) "$row2" ;;
            z*) adb shell input tap $((width * (2 * i + 2) / 20)) "$row3" ;;
        esac
        sleep 0.3
        return
    done
}
tap_word() {
    word=$1
    while [ -n "$word" ]; do
        rest=${word#?}
        tap_letter "${word%"$rest"}"
        word=$rest
    done
}
# The keyboard restarts its session after the previous phrase was sent; a tap during
# the restart is lost (the emulator dropped the "h" of "hello" twice).
sleep 3
tap_word hello
adb shell input tap $((width / 2)) "$row4"; sleep 0.3
tap_word world
sleep 1
adb shell input tap $((width * 92 / 100)) "$row4"
check "the keyboard's keys typed the phrase intact" "wait_logged 'sent: \"hello world\"'"
shot keyboard-phrase-ime
adb logcat -d -s GameTextInput:V iced:V > "$out/logcat-text.txt"

note "tap outside the input: the soft keyboard closes"
tap 200 30
sleep 3
check "soft keyboard hidden" "! keyboard_shown"
shot keyboard-closed

note "display cutout, then landscape"
# The overlay changes the app's assets, which Android only handles by recreating the activity.
windows=$(logged 'window: ')
adb shell cmd overlay enable com.android.internal.display.cutout.emulation.tall
check "activity recreated with the cutout" "wait_logged 'window: ' $((windows + 1))"
sleep 2
shot cutout-portrait
adb shell settings put system accelerometer_rotation 0
adb shell settings put system user_rotation 1
sleep 4
check "app running after rotation" running
shot landscape
tap $button_x $button_y
sleep 1
shot landscape-tap
adb shell settings put system user_rotation 0
sleep 4
adb shell cmd overlay disable com.android.internal.display.cutout.emulation.tall
sleep 3
shot portrait-again

note "background, then foreground"
adb shell input keyevent KEYCODE_HOME
sleep 3
shot home
launch 4
check "app running after resume" running
layers=$(adb logcat -d -s iced:I | grep -c 'video: layer on window')
check "video layer moved to the new window ($layers)" "[ $layers -ge 2 ]"
tap $button_x $button_y
sleep 1
shot resumed-tap

note "GLES backend"
adb shell setprop debug.iced.backend gl
adb shell am force-stop $app
launch 6
check "app running on GLES" running
shot gles
adb shell setprop debug.iced.backend "''"

note "software renderer"
adb shell setprop debug.iced.backend tiny-skia
adb shell am force-stop $app
launch 6
check "app running in software" running
check "software renderer chosen" "wait_logged 'Falling back to the secondary renderer'"
shot software
adb shell setprop debug.iced.backend "''"

check "no ANR in the app" "! adb logcat -d | grep -q 'ANR in rs.iced.android'"
if adb logcat -d | grep -q 'ANR in rs.iced.android'; then
    adb shell 'cat /data/anr/anr_*' > "$out/anr-traces.txt" 2>&1
fi
adb logcat -d > "$out/logcat.txt"
adb logcat -d -s iced:V RustStdoutStderr:V AndroidRuntime:E DEBUG:V > "$out/logcat-app.txt"
note "done, failed=$failed"
exit $failed
