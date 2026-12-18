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
# areas: how many safe areas the app logged so far.
areas() { adb logcat -d -s iced:I | grep -c 'safe area:'; }
# wait_bottom_after N MIN: waits up to 20 s for a safe area logged after the first N whose
# bottom is above MIN; the emulator's app thread lags seconds behind a rotation.
wait_bottom_after() {
    for _ in $(seq 40); do
        adb logcat -d -s iced:I | grep 'safe area:' | tail -n "+$(($1 + 1))" |
            sed 's/.*bottom \([0-9]*\).*/\1/' | awk -v m="$2" '$1 > m {f = 1} END {exit !f}' && return 0
        sleep 0.5
    done
    return 1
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
note "1c in the single-line input: a long press selects a word, the menu cuts and pastes"
# The emulator delivers a hold in bursts seconds late, so it holds well past the long press.
hold() {
    adb shell input swipe "$(px "$(($(inset left) + $1))")" "$(px "$(($(inset top) + $2))")" \
        "$(px "$(($(inset left) + $1))")" "$(px "$(($(inset top) + $2))")" 4000
    sleep 2
}
adb shell input text 'wonderful%safternoon'
check "1c input: text to select" "wait_logged 'draft: \"wonderful afternoon\"'"
# The menu (Cut, Copy, Paste, Select all, about 58, 68, 70 and 96 px wide) sits 8 px
# above the input's 23 px line, 48 px tall, from x 8.
input_menu_y=$((input_y - 12 - 8 - 24))
hold 70 $input_y
shot 1c-input-word-selected
tap 37 $input_menu_y
check "1c input: long press, then Cut, took the word" "wait_logged 'draft: \" afternoon\"'"
shot 1c-input-cut
hold 70 $input_y
tap 169 $input_menu_y
check "1c input: Paste over a word" "wait_logged 'draft: \" wonderful\"'"
shot 1c-input-pasted
adb shell input keyevent KEYCODE_ENTER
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
# iced's GL path asks for compute shaders, which need OpenGL ES 3.1. The emulator's GPU may
# offer less; then iced falls back to software, which says nothing about the GL path.
gles=$(adb shell dumpsys SurfaceFlinger | sed -n 's/.*OpenGL ES \([0-9][0-9.]*\).*/\1/p' | head -1)
gles_has_compute() { awk -v v="${gles:-99}" 'BEGIN { split(v, p, "."); exit !(p[1] > 3 || (p[1] == 3 && p[2] >= 1)) }'; }
adb shell setprop debug.iced.backend gl
adb shell am force-stop $app
since=$(($(adb logcat -d -s iced:I | wc -l) + 1))
launch 6
check "app running on GLES" running
# The renderer is chosen before the window's video layer is attached.
for _ in $(seq 40); do adb logcat -d -s iced:I | tail -n "+$since" | grep -q 'video: layer on window' && break; sleep 0.5; done
gl_fell_back() { adb logcat -d -s iced:I | tail -n "+$since" | grep -q 'Falling back to the secondary renderer'; }
if gl_fell_back && ! gles_has_compute; then
    gl_draws=0
    note "SKIP app draws with GLES: the emulator offers OpenGL ES ${gles:-?} without compute shaders, so iced drew in software"
else
    gl_draws=1
    check "app draws with GLES, not in software (OpenGL ES ${gles:-?})" "! gl_fell_back"
fi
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

# Gate G1 text items on the chat screen: a long thread above a multi-line composer.
note "chat screen: long thread, composer at the bottom"
adb shell setprop debug.iced.screen chat
adb shell am force-stop $app
launch 6
check "chat screen running" running
check "chat screen logged its safe area" "wait_logged 'chat safe area: '"
shot chat
dp() { awk -v v="$1" -v s="$(scale)" 'BEGIN {printf "%d", v / s}'; }
# The tools row (Copy, Cut, Paste, Send) is under the top inset; the composer is the
# bottom row, one line tall until the keyboard pushes it up.
tool() {
    cell=$((($(dp "$width") - $(inset left) - $(inset right) - 40) / 4))
    tap $((8 + $1 * (cell + 8) + cell / 2)) 28
    sleep 1
}
composer() {
    # A keyboard switch can hide the keyboard and move the composer: tap again if so.
    for _ in 1 2 3; do
        tap $(($(dp "$width") / 2 - $(inset left))) $(($(dp "$height") - $(inset top) - $(inset bottom) - 29))
        for _ in $(seq 20); do keyboard_shown && keyboard_up && break; sleep 0.5; done
        keyboard_shown && keyboard_up && break
    done
    sleep 1
}
ime() {
    adb shell am broadcast -p rs.iced.testime -a rs.iced.testime.DO "$@" > /dev/null
    sleep 1
}
ime_logged() { adb logcat -d -s testime:I | grep -c -F "$1"; }

note "1e: the keyboard comes up under the composer and the thread's last message"
composer
check "soft keyboard up on the chat screen" "keyboard_shown && keyboard_up"
shot chat-keyboard

note "1b: the keyboard's autocorrection: teh, space"
keys_top=$((height - $(px "$(inset bottom)")))
keys_h=$((height - keys_top))
row1=$((keys_top + keys_h * 225 / 1000))
row2=$((keys_top + keys_h * 400 / 1000))
row3=$((keys_top + keys_h * 576 / 1000))
row4=$((keys_top + keys_h * 752 / 1000))
tap_word teh
# LatinIME picks its correction a moment after the last letter; a space before that keeps
# the word as typed, and the emulator runs seconds behind.
sleep 3
adb shell input tap $((width / 2)) "$row4"
check "1b autocorrection: teh became the" "wait_logged 'composer \"the '"
shot autocorrected
note "1b: the suggestion bar's middle word replaces the word being typed"
tap_word helo
sleep 2
shot suggestions
adb shell input tap $((width / 2)) $((keys_top + keys_h * 60 / 1000))
check "1b suggestion: helo became help" "wait_logged 'composer \"the help '"
shot suggestion-picked
adb logcat -d -s GameTextInput:V iced:V > "$out/logcat-chat-keyboard.txt"

note "1d: switch to the test keyboard, an app that writes and reads the clipboard"
adb install -r gradle/testime/build/outputs/apk/debug/testime-debug.apk > /dev/null ||
    note "FAIL install the test keyboard"
# The input method list picks up a new package a moment after the install.
for _ in $(seq 20); do adb shell ime list -a -s | grep -q rs.iced.testime && break; sleep 1; done
adb shell ime list -a -s > "$out/input-methods.txt"
adb shell ime enable rs.iced.testime/.TestIme > /dev/null
adb shell ime set rs.iced.testime/.TestIme > /dev/null
sleep 2
# The test keyboard takes a moment to start after it is picked.
for _ in 1 2 3; do
    ime --es op clip-set --es text "' from another app'"
    [ "$(ime_logged 'clip-set ok')" -ge 1 ] && break
    sleep 2
done
check "1d the other app wrote the clipboard" "[ \$(ime_logged 'clip-set ok') -ge 1 ]"
tool 2
check "1d paste from another app" "wait_logged 'chat pasted \" from another app\"'"
shot pasted-from-another-app
tool 1
check "1d cut" "wait_logged 'chat copied \"the help'"
copied=$(adb logcat -d -s iced:I | grep 'chat copied ' | tail -1 | sed 's/.*chat copied "\(.*\)"$/\1/')
ime --es op clip-get
check "1d the other app reads what was cut ($copied)" "adb logcat -d -s testime:I | grep -q -F 'clip-get ok: $copied'"
shot cut
tool 2
check "1d paste back" "wait_logged 'chat pasted \"$copied\"'"
tool 3
check "the composer sent" "wait_logged 'chat sent '"

note "1a: composition from the test keyboard, as Gboard's Japanese keyboard sends it"
composer
check "test keyboard up" "keyboard_shown && keyboard_up"
ime --es op compose --es text 'にほん'
shot composing-kana
ime --es op compose --es text '日本'
shot composing-kanji
ime --es op commit --es text '日本'
check "1a Japanese composition committed" "wait_logged 'composer \"日本\"'"
shot committed
note "1b: the keyboard sees the field's text, and a correction away from the cursor lands on its word"
ime --es op before
check "the keyboard reads the field's text" "[ \$(ime_logged 'before ok: 日本') -ge 1 ]"
ime --es op commit --es text "' I saw teh cat'"
ime --es op region --ei start 9 --ei end 12 --es text the
check "1b correction replaced the right word" "wait_logged 'composer \"日本 I saw the cat\"'"
shot corrected-away-from-cursor
tool 3

note "1c: a long press selects a word, a handle extends it, the menu edits it"
check "the composer sent before 1c" "wait_logged 'chat sent \"日本 I saw the cat\"'"
composer
ime --es op commit --es text "'wonderful afternoon tea'"
check "1c text to select" "wait_logged 'composer \"wonderful afternoon tea\" at 0:23'"
# The composer's line, inside the safe area: 8 px of screen padding, 10 of the editor's,
# 16 px text on 21 px lines. Its menu sits 8 px above the line, 48 px tall, from x 8:
# Cut, Copy, Paste and Select all, about 58, 68, 70 and 96 px wide.
line_top=$(($(dp "$height") - $(inset top) - $(inset bottom) - 8 - 41 + 10))
menu_y=$((line_top - 32))
wait_logged_re() {
    for _ in $(seq 40); do adb logcat -d -s iced:I | grep -q -E "$1" && return 0; sleep 0.5; done
    return 1
}
hold 40 $((line_top + 10))
check "1c long press selected the word" \
    "wait_logged_re 'composer \"wonderful afternoon tea\" at 0:(9 from 0:0|0 from 0:9)\$'"
shot 1c-word-selected
# The end handle hangs below the end of "wonderful", about 76 px of text in.
swipe 104 $((line_top + 31)) 190 $((line_top + 31)) 800
sleep 2
check "1c the end handle extended the selection" \
    "wait_logged_re 'composer \"wonderful afternoon tea\" at 0:(1[0-9]|2[0-3]) from 0:0\$'"
shot 1c-handle-dragged
tap 252 $menu_y
check "1c menu: select all" \
    "wait_logged_re 'composer \"wonderful afternoon tea\" at 0:(23 from 0:0|0 from 0:23)\$'"
shot 1c-menu-select-all
composers=$(logged 'composer ')
swipe 200 300 200 600 500
sleep 2
check "1c selection survives a scroll of the thread" "[ \$(logged 'composer ') -eq $composers ] && keyboard_shown"
shot 1c-after-scroll
tap 100 $menu_y
clip_is() { adb logcat -d -s testime:I | grep 'clip-get' | tail -1 | grep -q -x ".*clip-get ok: $1"; }
# The copy reaches the clipboard once the lagging app thread takes the tap.
wait_clip() {
    for _ in $(seq 10); do ime --es op clip-get; clip_is "$1" && return 0; sleep 1; done
    return 1
}
check "1c menu: copy" "wait_clip 'wonderful afternoon tea'"
# Android 13 and later show what was copied in a card over the bottom left corner,
# where the composer is, for about 6 s; a touch on it keeps it up.
for _ in $(seq 15); do
    adb shell dumpsys window windows | grep -q ClipboardOverlay || break
    sleep 1
done
hold 40 $((line_top + 10))
tap 169 $menu_y
check "1c menu: paste over a word" "wait_logged 'composer \"wonderful afternoon tea afternoon tea\"'"
shot 1c-menu-paste
hold 40 $((line_top + 10))
tap 37 $menu_y
check "1c menu: cut" "wait_logged 'composer \" afternoon tea afternoon tea\"'"
check "1c the cut word is on the clipboard" "wait_clip wonderful"
shot 1c-menu-cut
tool 3

note "1e: rotate with the keyboard up"
adb shell ime reset > /dev/null
sleep 2
composer
check "keyboard up before rotating" "keyboard_shown && keyboard_up"
shot chat-keyboard-portrait
before=$(areas)
adb shell settings put system accelerometer_rotation 0
adb shell settings put system user_rotation 1
check "keyboard counted in landscape" "wait_bottom_after $before 100"
check "app running in landscape with the keyboard" running
sleep 1
shot chat-keyboard-landscape
before=$(areas)
adb shell settings put system user_rotation 0
check "keyboard counted back in portrait" "wait_bottom_after $before 100"
sleep 1
shot chat-keyboard-portrait-again
adb logcat -d -s testime:I iced:I > "$out/logcat-chat.txt"
adb shell setprop debug.iced.screen "''"

# Frame pacing: winit's vsync thread lets one redraw through per display vsync, right after
# it, so frames neither start late nor queue up behind a blocking swap. The frame-rate screen
# redraws for six seconds (three of warm-up, three counted) and stops; winit then logs each
# run of vsyncs that drove it.
# The CI emulator draws a full-size screen in software at about 5 frames a second, so the
# display shrinks to 360x800 for these runs, and grows back after.
num() { sed -n "s/.*$1.*/\\1/p" | tail -1; }
# pacing LABEL [VSYNC]: VSYNC 0 runs without winit's pacing, for comparison only.
pacing() {
    adb shell setprop debug.winit.vsync "${2:-''}"
    adb shell setprop debug.iced.screen frame-rate
    adb shell am force-stop $app
    adb shell run-as $app rm -f files/frames.log
    # Only this run's lines; the log stays whole for the ANR check.
    since=$(($(adb logcat -d -s iced:V | wc -l) + 1))
    launch 4
    # About six seconds on a quiet machine; a loaded runner has taken over 40 without a line.
    for _ in $(seq 90); do adb logcat -d -s iced:V | tail -n "+$since" | grep -q 'frame rate:' && break; sleep 1; done
    sleep 3
    adb logcat -d -s iced:V | tail -n "+$since" > "$out/pacing-$1.txt"
    adb shell run-as $app cat files/frames.log > "$out/frames-$1.log" 2>/dev/null
    adb shell am force-stop $app
    adb shell setprop debug.iced.screen "''"
    adb shell setprop debug.winit.vsync "''"
    log="$out/pacing-$1.txt"
    period=$(num 'display refresh period \([0-9.]*\) ms' < "$log")
    # Every run of vsyncs winit logged: vsyncs, seconds, redraws, median and longest lag.
    runs=$(sed -n 's/.*paused after \([0-9]*\) vsyncs in \([0-9.]*\) s, \([0-9]*\) redraws; redraws began a median \([0-9.]*\) ms, at most \([0-9.]*\) ms.*/\1 \2 \3 \4 \5/p' "$log")
    frames=$(sed -n 's/.*frame rate: \([0-9]*\) frames in \([0-9.]*\) s, interval median \([0-9.]*\) ms, longest \([0-9.]*\) ms.*/\1 \2 \3 \4/p' "$log" | tail -1)
    drawn=$(grep -c -v '^#' "$out/frames-$1.log")
    # Time spent presenting (frame log columns present, acquire and swap), median over the frames.
    present=$(awk '!/^#/ && NF >= 10 { n++; p[n] = $4; a[n] = $8; s[n] = $10 }
        function median(x, k, i, j, t) {
            for (i = 2; i <= k; i++) { t = x[i]; for (j = i - 1; j > 0 && x[j] > t; j--) x[j + 1] = x[j]; x[j + 1] = t }
            return k ? x[int((k + 1) / 2)] / 1000 : 0
        }
        END { printf "present median %.2f ms (acquire %.2f, swap %.2f)", median(p, n), median(a, n), median(s, n) }' "$out/frames-$1.log")
    # Passes when every presented frame was let through by a vsync, at most one a vsync. When
    # frames keep up with the display, each must also begin within half a period of its vsync;
    # the CI emulator draws about 10 a second even on the small display, so it reports those.
    summary=$(printf '%s %s %s\n%s\n' "${period:-0}" "${drawn:-0}" "${frames:-0 0 0 0}" "$runs" | awk '
        NR == 1 { period = $1; drawn = $2; counted = $3; span = $4; median = $5; next }
        NF == 5 { redraws += $3; for (i = 0; i < $3; i++) lags[++n] = $4; if ($5 > most) most = $5
            if ($1 > vsyncs) { vsyncs = $1; seconds = $2 } }
        END {
            for (i = 2; i <= n; i++) { t = lags[i]; for (j = i - 1; j > 0 && lags[j] > t; j--) lags[j + 1] = lags[j]; lags[j + 1] = t }
            lag = n ? lags[int((n + 1) / 2)] : 0
            hz = period > 0 ? 1000 / period : 0
            vhz = seconds > 0 ? (vsyncs - 1) / seconds : 0
            fhz = span > 0 ? counted / span : 0
            printf "display %.1f Hz; redraws %.1f Hz, interval median %.2f ms; %d of %d frames let through by a vsync, beginning a median %.2f ms (at most %.2f ms) after it; longest vsync run %d at %.1f Hz", hz, fhz, median, redraws, drawn, lag, most, vsyncs, vhz
            exit !(hz > 0 && drawn > 0 && redraws >= 0.9 * drawn && median >= 0.9 * period && (fhz < 0.9 * hz || lag <= period / 2))
        }')
    result=$?
    note "pacing $1: $summary; $present"
    return $result
}
adb shell wm size 360x800
adb shell wm density 120
sleep 3
# A measurement that fails is taken once more, logged, before the check fails: a loaded
# runner can leave one launch without a single frame, while a pacing regression fails both.
check "3a redraws follow the display's vsync" 'pacing default || { note "pacing default failed; measuring once more"; pacing default-retry; }'
pacing default-unpaced 0 || true
if [ $gl_draws = 1 ]; then
    adb shell setprop debug.iced.backend gl
    check "3a redraws follow the display's vsync on GLES" 'pacing gl || { note "pacing gl failed; measuring once more"; pacing gl-retry; }'
    pacing gl-unpaced 0 || true
    adb shell setprop debug.iced.backend "''"
else
    note "SKIP 3a redraws follow the display's vsync on GLES: iced cannot draw with this emulator's GLES"
fi
adb shell wm size reset
adb shell wm density reset

check "no ANR in the app" "! adb logcat -d | grep -q 'ANR in rs.iced.android'"
if adb logcat -d | grep -q 'ANR in rs.iced.android'; then
    adb shell 'cat /data/anr/anr_*' > "$out/anr-traces.txt" 2>&1
fi
adb logcat -d > "$out/logcat.txt"
adb logcat -d -s iced:V RustStdoutStderr:V AndroidRuntime:E DEBUG:V > "$out/logcat-app.txt"
note "done, failed=$failed"
exit $failed
