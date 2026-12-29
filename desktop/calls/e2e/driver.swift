// Headless WKWebViews, the engine the app runs on: nothing on any screen, no camera, no
// microphone. (A web view in no window at all may not start media, so each sits in a window that
// is transparent, off every screen and behind the desktop.)
// Takes one command a line on stdin, {"view": 0, "open": url} or {"view": 0, "js": "..."} (the
// body of an async function), and answers each with one line of JSON.
import AppKit
import WebKit

let app = NSApplication.shared
app.setActivationPolicy(.accessory)
// Nothing here is ever on screen or audible, which macOS would take as leave to slow it down.
let awake = ProcessInfo.processInfo.beginActivity(
    options: [.userInitiatedAllowingIdleSystemSleep, .latencyCritical], reason: "call test")

/// No test page is ever given a camera or a microphone, whatever its script asks.
final class Refuse: NSObject, WKUIDelegate {
    func webView(_ webView: WKWebView, requestMediaCapturePermissionFor origin: WKSecurityOrigin,
                 initiatedByFrame frame: WKFrameInfo, type: WKMediaCaptureType,
                 decisionHandler: @escaping @MainActor (WKPermissionDecision) -> Void) {
        decisionHandler(.deny)
    }
}
let refuse = Refuse()
var views: [Int: WKWebView] = [:]
var windows: [Int: NSWindow] = [:]

func hide(_ view: WKWebView) -> NSWindow {
    let window = NSWindow(contentRect: view.frame, styleMask: .borderless, backing: .buffered, defer: false)
    window.isReleasedWhenClosed = false
    window.alphaValue = 0
    window.ignoresMouseEvents = true
    window.level = NSWindow.Level(rawValue: Int(CGWindowLevelForKey(.desktopWindow)))
    window.contentView = view
    window.setFrameOrigin(NSPoint(x: -30000, y: -30000))
    window.orderBack(nil)
    return window
}

func reply(_ value: [String: Any]) {
    let data = try! JSONSerialization.data(withJSONObject: value, options: [.fragmentsAllowed])
    print(String(data: data, encoding: .utf8)!)
    fflush(stdout)
}

/// Sets one of WebKit's internal switches.
func feature(_ preferences: WKPreferences, _ name: String, _ on: Bool) {
    let all = (WKPreferences.self as AnyObject).perform(NSSelectorFromString("_features"))!
        .takeUnretainedValue() as! [NSObject]
    let found = all.first { $0.value(forKey: "key") as? String == name }!
    let selector = NSSelectorFromString("_setEnabled:forFeature:")
    typealias Set = @convention(c) (AnyObject, Selector, Bool, AnyObject) -> Void
    unsafeBitCast(preferences.method(for: selector), to: Set.self)(preferences, selector, on, found)
}

/// No test page makes a sound: rings and the other side's voice are muted at the web view.
func silence(_ view: WKWebView) {
    let selector = NSSelectorFromString("_setPageMuted:")
    typealias Mute = @convention(c) (AnyObject, Selector, UInt) -> Void
    unsafeBitCast(view.method(for: selector), to: Mute.self)(view, selector, 1)
}

func run(_ line: String) {
    guard let command = try? JSONSerialization.jsonObject(with: Data(line.utf8)) as? [String: Any],
          let index = command["view"] as? Int else { return reply(["error": "bad command"]) }
    if let url = command["open"] as? String {
        // Opening again in the same view is a reload: the old page is gone.
        if views[index] == nil {
            let config = WKWebViewConfiguration()
            config.websiteDataStore = .nonPersistent()
            config.mediaTypesRequiringUserActionForPlayback = []
            // A page nobody sees is otherwise slowed to a timer a second.
            config.preferences.setValue(false, forKey: "hiddenPageDOMTimerThrottlingEnabled")
            config.preferences.setValue(false, forKey: "pageVisibilityBasedProcessSuppressionEnabled")
            // Once a page may use the camera or microphone, as the app's may, WebKit opens its
            // call sockets on every network interface instead of hiding the addresses. This is
            // that switch, without touching any device.
            feature(config.preferences, "ICECandidateFilteringEnabled", false)
            feature(config.preferences, "EnumeratingAllNetworkInterfacesEnabled", true)
            let view = WKWebView(frame: NSRect(x: 0, y: 0, width: 800, height: 600), configuration: config)
            view.uiDelegate = refuse
            silence(view)
            windows[index] = hide(view)
            views[index] = view
        }
        views[index]!.load(URLRequest(url: URL(string: url)!))
        return reply(["ok": true])
    }
    guard let view = views[index], let js = command["js"] as? String else {
        return reply(["error": "no such view"])
    }
    view.callAsyncJavaScript(js, arguments: [:], in: nil, in: .page) { result in
        switch result {
        case .success(let value): reply(["ok": value])
        case .failure(let error):
            reply(["error": (error as NSError).userInfo["WKJavaScriptExceptionMessage"] as? String
                ?? error.localizedDescription])
        }
    }
}

Thread {
    while let line = readLine() {
        DispatchQueue.main.async { run(line) }
    }
    exit(0)
}.start()
app.run()
