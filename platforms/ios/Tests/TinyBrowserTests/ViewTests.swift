import TinyBrowser
import UIKit
import XCTest

final class ViewTests: XCTestCase {
    private var window: UIWindow!
    private var view: TBView!

    private func open(_ configuration: TBConfiguration = TBConfiguration()) {
        configuration.storage = nil
        window = UIWindow(frame: CGRect(x: 0, y: 0, width: 320, height: 480))
        window.rootViewController = UIViewController()
        view = TBView(frame: CGRect(x: 0, y: 0, width: 200, height: 100), configuration: configuration)
        window.rootViewController!.view.addSubview(view)
        window.isHidden = false
        window.layoutIfNeeded()
    }

    override func tearDown() {
        view?.close()
        window?.isHidden = true
    }

    private func show(_ body: String) {
        view.loadHTML(
            "<!DOCTYPE html><html lang=en><head><title>Test</title></head><body>\(body)</body></html>",
            base: "https://example.org/")
    }

    /// Lets time pass until something is true.
    private func wait(_ what: String, _ isDone: () -> Bool) {
        let end = Date(timeIntervalSinceNow: 10)
        while !isDone() && end.timeIntervalSinceNow > 0 {
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.01))
        }
        XCTAssert(isDone(), what)
    }

    func testValuesAndFunctions() throws {
        open()
        view.bind("rows") { arguments in
            XCTAssertEqual(arguments as NSArray, [1, "a", true, NSNull()])
            let numbers: [Double] = [1.5, 2, 3]
            return TBNumbers(doubles: numbers.withUnsafeBufferPointer { Data(buffer: $0) })
        }
        view.bind("fails") { _ in
            NSError(domain: "test", code: 1, userInfo: [NSLocalizedDescriptionKey: "not today"])
        }
        view.bindAsync("later") { arguments, answer in
            DispatchQueue.global().async { answer(["got": arguments[0]]) }
        }
        show("<p>a</p>")
        XCTAssertEqual(try view.evaluate("host.rows(1, 'a', true, null).reduce((a, b) => a + b)") as? Double, 6.5)
        XCTAssertEqual(try view.evaluate("host.rows(1, 'a', true, null) instanceof Float64Array") as? Bool, true)
        XCTAssertEqual(try view.evaluate("try { host.fails() } catch (e) { e.message }") as? String, "not today")
        XCTAssertThrowsError(try view.evaluate("missing()")) { error in
            XCTAssert(error.localizedDescription.contains("missing is not defined"))
        }
        let map = try view.evaluate("({ a: [1, 'ü'], b: new Uint8Array([1, 2]) })") as? [String: Any]
        XCTAssertEqual(map?["a"] as? NSArray, [1, "ü"])
        XCTAssertEqual(map?["b"] as? Data, Data([1, 2]))
        _ = try view.evaluate("var got; host.later(7).then((v) => { got = v.got }); 0")
        wait("the answer") { (try? view.evaluate("got")) as? Double == 7 }
        XCTAssertEqual(view.title, "Test")
        XCTAssertEqual(view.url, "https://example.org/")
    }

    func testPicture() throws {
        open()
        show("<style>body { margin: 0; background: rgb(0, 128, 255) }</style>")
        wait("a picture") { self.colorInTheMiddle() == [0, 128, 255] }
        _ = try view.evaluate("document.body.style.background = 'rgb(255, 0, 0)'; 0")
        wait("the next picture") { self.colorInTheMiddle() == [255, 0, 0] }
        XCTAssertEqual(try view.evaluate("innerWidth") as? Double, 200)
        view.frame.size = CGSize(width: 120, height: 300)
        window.layoutIfNeeded()
        XCTAssertEqual(try view.evaluate("innerWidth + ' ' + innerHeight") as? String, "120 300")
    }

    private func colorInTheMiddle() -> [UInt8] {
        var pixel: [UInt8] = [0, 0, 0, 0]
        let space = CGColorSpace(name: CGColorSpace.sRGB)!
        let context = CGContext(
            data: &pixel, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4, space: space,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
        context.translateBy(x: -view.bounds.midX, y: -view.bounds.midY)
        view.layer.render(in: context)
        return Array(pixel[0..<3])
    }

    func testEventsAndLoader() throws {
        final class Delegate: NSObject, TBViewDelegate {
            var events: [String] = []
            func browserView(_ view: TBView, handleEvent name: String, value: Any) -> Bool {
                events.append(name == "message" ? "message \(value)" : name)
                return name == "navigate"
            }
        }
        let configuration = TBConfiguration()
        configuration.loader = { request, reply in
            guard request.url!.host == "data.example" else { return false }
            DispatchQueue.global().async {
                reply.head(status: 200, headers: ["Content-Type": "text/plain"], url: nil)
                reply.data(Data("from ".utf8))
                reply.data(Data("Swift".utf8))
                reply.end()
            }
            return true
        }
        open(configuration)
        let delegate = Delegate()
        view.delegate = delegate
        show("<script>fetch('https://data.example/a').then((r) => r.text()).then((t) => host.postMessage(t))</script>")
        wait("the message") { delegate.events.contains("message from Swift") }
        XCTAssert(delegate.events.contains("title") && delegate.events.contains("loaded"))
        _ = try view.evaluate("var said; host.addEventListener('message', (e) => { said = e.data }); 0")
        view.postMessage(["a": 1])
        wait("the page hears") { (try? view.evaluate("said?.a")) as? Double == 1 }
    }

    func testTextInput() throws {
        open()
        show("<input id=i>")
        wait("the page is there") { (try? view.evaluate("document.readyState")) as? String == "complete" }
        window.makeKey()
        _ = view.becomeFirstResponder()
        _ = try view.evaluate("i.focus()")
        let input = view.subviews.compactMap { $0 as? (UIView & UITextInput) }.first!
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.2))
        input.insertText("ab")
        input.setMarkedText("né", selectedRange: NSRange(location: 2, length: 0))
        XCTAssertEqual(try view.evaluate("i.value") as? String, "abné")
        input.insertText("ü")
        input.deleteBackward()
        input.insertText("c")
        XCTAssertEqual(try view.evaluate("i.value") as? String, "abc")
    }
}
