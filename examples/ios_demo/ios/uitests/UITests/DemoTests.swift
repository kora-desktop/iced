import XCTest

/// Drives the installed demo with real touches and the software keyboard,
/// and saves a screenshot after each step in `SHOT_DIR`.
///
/// iced has no accessibility tree on iOS yet, so taps go to points measured
/// on an iPhone 16 in portrait.
final class DemoTests: XCTestCase {
    let app = XCUIApplication(bundleIdentifier: "rs.iced.ios-demo")

    func point(_ x: CGFloat, _ y: CGFloat) -> XCUICoordinate {
        app.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: x, dy: y))
    }

    func shot(_ name: String) {
        let image = XCUIScreen.main.screenshot()
        let attachment = XCTAttachment(screenshot: image)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)

        if let dir = ProcessInfo.processInfo.environment["SHOT_DIR"] {
            let url = URL(fileURLWithPath: dir).appendingPathComponent("\(name).png")
            try? image.pngRepresentation.write(to: url)
        }
    }

    func type(_ text: String) {
        for character in text {
            let name = character == " " ? "space" : String(character)
            let key = app.keys[name]
            if key.waitForExistence(timeout: 2) {
                // A plain tap asks accessibility to scroll the key into view, which
                // fails for some keys; tapping its middle does not.
                key.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
            } else {
                app.typeText(String(character))
            }
        }
    }

    override func setUp() {
        // A step that fails still leaves the later steps' screenshots.
        continueAfterFailure = true
    }

    func testDemo() throws {
        XCUIDevice.shared.orientation = .portrait
        app.launch()
        sleep(4)
        shot("01-launched")

        // Focusing the field brings up the software keyboard.
        point(196, 185).tap()
        sleep(2)
        // A fresh simulator first explains slide-to-type over the keyboard.
        let onboarding = app.buttons["Continue"]
        if onboarding.exists {
            onboarding.tap()
            sleep(1)
        }
        shot("02-keyboard-shown")

        type("hello iced")
        sleep(1)
        shot("03-typed")

        let returnKey = app.buttons["Return"].exists ? app.buttons["Return"] : app.keys["return"]
        if returnKey.exists {
            returnKey.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
        } else {
            app.typeText("\n")
        }
        sleep(1)

        // Marked text, as a Japanese keyboard sends it, then its commit.
        point(292, 270).tap()
        sleep(1)
        shot("04-marked-text")
        sleep(4)
        shot("05-committed")

        // A tap outside the field takes the focus and the keyboard away.
        point(196, 100).tap()
        sleep(2)
        shot("06-keyboard-hidden")

        // One finger dragging across the touch pad.
        point(80, 420).press(forDuration: 0.2, thenDragTo: point(320, 560))
        sleep(1)
        shot("07-drag")

        // Two fingers spreading apart on the touch pad. XCUIElement gestures
        // need an accessibility element under them, so the touches are played
        // straight through the event synthesizer.
        let fingers = expectation(description: "two fingers")
        var touchError: Error?
        MultiTouchPlay(
            [
                FingerPath(from: CGPoint(x: 170, y: 480), to: CGPoint(x: 110, y: 430)),
                FingerPath(from: CGPoint(x: 230, y: 520), to: CGPoint(x: 290, y: 570)),
            ],
            2.0
        ) { error in
            touchError = error
            fingers.fulfill()
        }
        Thread.sleep(forTimeInterval: 1.2)
        shot("08-two-fingers")
        wait(for: [fingers], timeout: 15)
        XCTAssertNil(touchError)
        sleep(1)
        shot("09-two-fingers-lifted")

        point(100, 270).tap()
        sleep(1)

        // To the home screen and back: drawing stops, then picks up again.
        XCUIDevice.shared.press(.home)
        sleep(3)
        shot("10-background")
        app.activate()
        sleep(4)
        shot("11-foreground")

        // Rotation moves the safe area to the sides.
        XCUIDevice.shared.orientation = .landscapeLeft
        sleep(3)
        shot("12-landscape")
        XCUIDevice.shared.orientation = .portrait
        sleep(2)
        shot("13-portrait")
    }
}
