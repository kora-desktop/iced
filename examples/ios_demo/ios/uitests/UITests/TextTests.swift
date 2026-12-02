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
            // With shift on, the letter keys are labeled in capitals. typeText would send
            // a hardware key instead, and the keyboard stops following the word.
            if let key = key([label, label.uppercased()]) {
                tapMiddle(key)
            } else {
                print("no key \(label) on the keyboard; typing it as a hardware key")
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

    /// Taps an item of the system's edit menu; false when the menu does not offer it.
    @discardableResult
    func menu(_ label: String) -> Bool {
        for element in [app.menuItems[label], app.buttons[label], app.staticTexts[label]] {
            if element.waitForExistence(timeout: 2) && element.isHittable {
                element.tap()
                return true
            }
        }
        print("no \(label) in the edit menu")
        return false
    }

    /// Taps at `at` until the edit menu shows, at most twice.
    func showMenu(at: CGPoint) {
        for _ in 0..<2 {
            if app.menuItems.count > 0 || app.buttons["Paste"].exists || app.buttons["Copy"].exists {
                return
            }
            point(at.x, at.y).tap()
            sleep(1)
        }
    }

    /// Whether iOS asked to allow a paste; declines it so the test sees no paste.
    func allowPasteShown() -> Bool {
        let deny = springboard.buttons["Don’t Allow Paste"]
        let allow = springboard.buttons["Allow Paste"]
        if allow.waitForExistence(timeout: 2) {
            if deny.exists { deny.tap() } else { allow.tap() }
            return true
        }
        return false
    }

    /// Holds a finger still at `at` for `seconds`, and screenshots after `shotAfter` while it
    /// is still down, as the loupe shows.
    func holdWithShot(at: CGPoint, seconds: TimeInterval, shotAfter: TimeInterval, name: String) {
        let done = expectation(description: "hold")
        let origin = app.frame.origin
        let spot = CGPoint(x: origin.x + at.x, y: origin.y + at.y)
        MultiTouchPlay([FingerPath(from: spot, to: spot)], seconds) { error in
            if let error { print("hold failed: \(error)") }
            done.fulfill()
        }
        Thread.sleep(forTimeInterval: shotAfter)
        shot(name)
        wait(for: [done], timeout: seconds + 10)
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

        // 1b: autocorrection replaces the misspelled word when space is typed. The bar
        // highlights its correction first.
        type("helo")
        sleep(2)
        shot("22-correction-offered")
        type(" ")
        sleep(1)
        shot("22-autocorrected")

        // 1b: the suggestion bar's middle word replaces the word being typed. The bar sits
        // between the keys and the top of the keyboard's frame (516 in portrait).
        type("teh")
        sleep(2)
        dumpKeyboard("23")
        shot("23-suggestions")
        point(196, 541).tap()
        sleep(1)
        shot("23-suggestion-picked")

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

        // 1c: UIKit selects in the composer (UITextInteraction): a long press moves the caret
        // with the loupe under the finger, a double tap selects a word, the end handle extends
        // the selection, and the system's edit menu selects all, copies, pastes over a word and cuts one. With the
        // keyboard up the composer's line runs from y 477 to 498, its text from x 18.
        point(196, 790).tap()
        sleep(2)
        type("wonderful afternoon tea")
        sleep(1)
        holdWithShot(at: CGPoint(x: 40, y: 487), seconds: 1.6, shotAfter: 1.0, name: "34-loupe")
        // The loupe moves the caret; a double tap selects the word under it.
        point(40, 487).doubleTap()
        sleep(1)
        shot("34-word-selected")
        save("34-tree.txt", Data(app.debugDescription.utf8))

        // Select All from the word's menu: UIKit moves its own highlight and handles to the
        // whole text, from x 18 to about 186. They stay on the word (x 86) if UIKit is not
        // told, as on a device.
        var selectedAll = menu("Select All")
        if !selectedAll {
            point(40, 487).tap()
            sleep(1)
            selectedAll = menu("Select All")
        }
        sleep(1)
        shot("34-select-all-from-word")
        let leading = app.otherElements["com.apple.text.grabber.leading"]
        let trailing = app.otherElements["com.apple.text.grabber.trailing"]
        let handlesFound = leading.waitForExistence(timeout: 2) && trailing.waitForExistence(timeout: 2)
        let handles = handlesFound ? "leading \(leading.frame.minX) trailing \(trailing.frame.minX)" : "no handles"
        let coversAll = selectedAll && handlesFound && leading.frame.minX < 30 && trailing.frame.minX > 150
        save("select-all-handles.txt", Data("\(coversAll ? "PASS" : "FAIL") select all: \(handles)\n".utf8))
        save("34-select-all-tree.txt", Data(app.debugDescription.utf8))
        XCTAssertTrue(coversAll, "the highlight does not cover all the text after Select All: \(handles)")
        // A tap past the text drops the selection; the double tap selects the word again.
        point(300, 487).tap()
        sleep(1)
        point(40, 487).doubleTap()
        sleep(1)
        point(88, 505).press(forDuration: 0.3, thenDragTo: point(190, 504))
        sleep(1)
        shot("35-handle-dragged")
        if !menu("Select All") {
            point(60, 487).tap()
            sleep(1)
            _ = menu("Select All")
        }
        sleep(1)
        shot("36-select-all")
        showMenu(at: CGPoint(x: 100, y: 487))
        _ = menu("Copy")
        sleep(1)
        // A tap past the text drops the selection, so the double tap selects afresh.
        point(300, 487).tap()
        sleep(1)
        point(40, 487).doubleTap()
        sleep(1)
        _ = menu("Paste")
        let promptedForCopy = allowPasteShown()
        sleep(1)
        shot("37-pasted-over-word")
        point(40, 487).doubleTap()
        sleep(1)
        _ = menu("Cut")
        sleep(1)
        shot("38-cut-word")

        // 1d: text another app (this test runner) copied pastes from the system menu, with
        // no "Allow Paste" prompt. A tap after the text puts the caret there, a tap on the
        // caret shows the menu.
        UIPasteboard.general.string = " from_the_runner"
        point(370, 487).tap()
        sleep(1)
        showMenu(at: CGPoint(x: 370, y: 487))
        shot("39-caret-menu")
        let pasted = menu("Paste")
        let prompted = allowPasteShown()
        sleep(1)
        shot("40-pasted-from-runner")
        let verdict = pasted && !prompted && !promptedForCopy ? "PASS" : "FAIL"
        save("menu-paste.txt", Data("\(verdict) menu paste: shown \(pasted), prompted \(prompted || promptedForCopy)\n".utf8))
        XCTAssertTrue(pasted, "no Paste in the system menu")
        XCTAssertFalse(prompted || promptedForCopy, "iOS asked to allow the paste")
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
