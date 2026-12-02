import UIKit
import XCTest

/// Drives the demo's chat screen with the system keyboards: autocorrection and the
/// suggestion bar, the clipboard shared with another app, Japanese composition, and the
/// composer staying above the keyboard across a rotation.
///
/// The app logs every change to the composer; `simulator.sh` checks that log after the run.
/// Points are measured on an iPhone 16 in portrait (393 × 852).
final class TextTests: XCTestCase {
    let app = XCUIApplication(bundleIdentifier: "rs.iced.ios-demo")
    let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")

    func point(_ x: CGFloat, _ y: CGFloat) -> XCUICoordinate {
        app.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: x, dy: y))
    }

    func save(_ name: String, _ data: Data) {
        if let dir = ProcessInfo.processInfo.environment["SHOT_DIR"] {
            try? data.write(to: URL(fileURLWithPath: dir).appendingPathComponent(name))
        }
    }

    func shot(_ name: String) {
        let image = XCUIScreen.main.screenshot()
        let attachment = XCTAttachment(screenshot: image)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
        save("\(name).png", image.pngRepresentation)
    }

    /// Saves the keyboard's accessibility tree, to see what a step could tap.
    func dumpKeyboard(_ name: String) {
        save("\(name)-keyboard.txt", Data(app.keyboards.firstMatch.debugDescription.utf8))
    }

    func tapMiddle(_ element: XCUIElement) {
        element.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
    }

    /// The first key or button with one of these labels.
    func key(_ labels: [String]) -> XCUIElement? {
        for label in labels {
            for element in [app.keys[label], app.buttons[label]] where element.exists {
                return element
            }
        }
        return nil
    }

    func type(_ text: String) {
        for character in text {
            let label = character == " " ? "space" : String(character)
            if let key = key([label]) {
                tapMiddle(key)
            } else {
                app.typeText(String(character))
            }
            usleep(300_000)
        }
    }

    func allowPaste() {
        let allow = springboard.buttons["Allow Paste"]
        if allow.waitForExistence(timeout: 3) {
            allow.tap()
        }
    }

    // The tools row at the top of the screen, under the status bar.
    func tapCopy() { point(52, 87).tap() }
    func tapCut() { point(148, 87).tap() }
    func tapPaste() { point(244, 87).tap() }
    func tapSend() { point(340, 87).tap() }

    override func setUp() {
        continueAfterFailure = true
    }

    func testText() throws {
        XCUIDevice.shared.orientation = .portrait
        app.launchArguments = ["--chat"]
        app.launch()
        sleep(4)
        shot("20-chat")

        // 1e: focusing the composer brings the keyboard up; the composer and the thread's
        // last message move above it.
        point(196, 790).tap()
        sleep(2)
        if app.buttons["Continue"].exists {
            app.buttons["Continue"].tap()
            sleep(1)
        }
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
        shot("21-chat-keyboard")
        dumpKeyboard("21")

        // 1b: autocorrection replaces the misspelled word when space is typed.
        type("teh ")
        sleep(1)
        shot("22-autocorrected")

        // 1b: a word from the suggestion bar replaces the word being typed.
        type("helo")
        sleep(2)
        dumpKeyboard("23")
        let suggestion = app.descendants(matching: .any)
            .matching(NSPredicate(format: "label CONTAINS[c] 'hello' AND NOT (label CONTAINS[c] 'helo')"))
            .firstMatch
        if suggestion.waitForExistence(timeout: 3) {
            tapMiddle(suggestion)
        } else {
            XCTFail("no suggestion for 'helo'")
        }
        sleep(1)
        shot("23-suggestion")

        // 1d: text another app copied pastes into the composer.
        UIPasteboard.general.string = " from another app"
        tapPaste()
        allowPaste()
        sleep(1)
        shot("24-pasted-from-another-app")

        // 1d: cut empties the composer onto the clipboard, paste brings it back.
        tapCut()
        sleep(1)
        shot("25-cut")
        tapPaste()
        sleep(1)
        shot("26-pasted-back")
        tapSend()
        sleep(1)

        // 1a: the Japanese Romaji keyboard composes "nihon", converts and commits it.
        // The tools took the focus, so the keyboard is down again.
        point(196, 790).tap()
        sleep(2)
        var japanese = false
        for _ in 0..<4 {
            if key(["空白", "改行", "次候補", "確定"]) != nil {
                japanese = true
                break
            }
            guard let globe = key(["Next keyboard", "次のキーボード"]) else { break }
            tapMiddle(globe)
            sleep(1)
        }
        dumpKeyboard("27")
        XCTAssertTrue(japanese, "no Japanese keyboard")
        shot("27-japanese-keyboard")
        type("nihon")
        sleep(1)
        shot("28-marked")
        dumpKeyboard("28")
        if let convert = key(["次候補", "変換", "空白", "space"]) {
            tapMiddle(convert)
        }
        sleep(1)
        shot("29-converted")
        if let confirm = key(["確定", "改行", "Return", "return"]) {
            tapMiddle(confirm)
        }
        sleep(1)
        shot("30-committed")

        // 1e: with the keyboard up, the composer and the last message stay above it in
        // landscape and back in portrait.
        XCUIDevice.shared.orientation = .landscapeLeft
        sleep(3)
        shot("31-landscape-keyboard")
        XCUIDevice.shared.orientation = .portrait
        sleep(3)
        shot("32-portrait-keyboard")

        // Leaves the Japanese text on the clipboard for simulator.sh to read from the host.
        tapCopy()
        sleep(1)
        tapSend()
        sleep(1)
        shot("33-sent")
    }
}
