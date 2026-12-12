// swift desktop/ui-tests/webkit.swift OUTPUT_DIR
// Exercise the real index in isolated, offscreen WKWebViews. Only synthetic
// content is photographed. No screen recording, real IPC, or server is used.
import AppKit
import WebKit

let root = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
let ui = root.appendingPathComponent("desktop/ui", isDirectory: true)
let output = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
let app = NSApplication.shared
app.setActivationPolicy(.prohibited)

final class Assets: NSObject, WKURLSchemeHandler {
    let types = ["html": "text/html", "css": "text/css", "js": "text/javascript",
                 "png": "image/png", "svg": "image/svg+xml"]
    func webView(_ webView: WKWebView, start task: WKURLSchemeTask) {
        do {
            guard let url = task.request.url, let mime = types[url.pathExtension] else {
                throw URLError(.unsupportedURL)
            }
            let file = ui.appendingPathComponent(url.path).standardizedFileURL
            guard file.path.hasPrefix(ui.path + "/") else { throw URLError(.badURL) }
            let data: Data
            if url.path == "/fixture.js" {
                let fixture = root.appendingPathComponent("fixtures/ipc")
                var events = [String: Any]()
                for entry in try FileManager.default.contentsOfDirectory(at: fixture, includingPropertiesForKeys: nil)
                where entry.pathExtension == "json" {
                    events[entry.deletingPathExtension().lastPathComponent] = try JSONSerialization.jsonObject(with: Data(contentsOf: entry))
                }
                let raw = try JSONSerialization.data(withJSONObject: events)
                data = Data("""
                import * as ipc from "./lib/ipc.js";
                import { toFake } from "./lib/fixtures.js";
                const events = \(String(decoding: raw, as: UTF8.self));
                const state = { ...events.app_state, controlled_by: null, pointer_on: null,
                  focus: {mode:"local"}, transfers: [], peers: [], roster: [] };
                ipc.useFake(toFake({state, events}));
                await import("./app.js");
                """.utf8)
            } else if url.path == "/index.html" {
                data = Data(try String(contentsOf: file, encoding: .utf8)
                    .replacingOccurrences(of: "src=\"app.js\"", with: "src=\"fixture.js\"").utf8)
            } else { data = try Data(contentsOf: file) }
            task.didReceive(URLResponse(url: url, mimeType: mime, expectedContentLength: data.count, textEncodingName: nil))
            task.didReceive(data)
            task.didFinish()
        } catch { task.didFailWithError(error) }
    }
    func webView(_ webView: WKWebView, stop task: WKURLSchemeTask) {}
}

func waitUntil(_ done: () -> Bool) throws {
    let end = Date().addingTimeInterval(15)
    while !done() {
        if Date() >= end { throw URLError(.timedOut) }
        RunLoop.current.run(until: Date().addingTimeInterval(0.02))
    }
}

func evaluate(_ view: WKWebView, _ js: String) throws -> String {
    var result: Result<String, Error>?
    view.evaluateJavaScript(js) { value, error in
        if let error = error { result = .failure(error) }
        else { result = .success(value as? String ?? "") }
    }
    try waitUntil { result != nil }
    return try result!.get()
}

func capture(_ view: WKWebView, _ name: String) throws {
    var finished = false
    var failure: Error?
    view.takeSnapshot(with: nil) { image, error in
        defer { finished = true }
        guard let bytes = image?.tiffRepresentation,
              let png = NSBitmapImageRep(data: bytes)?.representation(using: .png, properties: [:])
        else { failure = error ?? URLError(.cannotDecodeContentData); return }
        do { try png.write(to: output.appendingPathComponent(name + ".png")) }
        catch { failure = error }
    }
    try waitUntil { finished }
    if let failure = failure { throw failure }
}

func check(width: Int, height: Int, zoom: Int, dark: Bool) throws {
    let label = "\(width)x\(height)-\(zoom)x-\(dark ? "dark" : "light")"
    let frame = NSRect(x: 0, y: 0, width: width, height: height)
    let window = NSWindow(contentRect: frame, styleMask: [.borderless], backing: .buffered, defer: false)
    let config = WKWebViewConfiguration()
    config.websiteDataStore = .nonPersistent()
    config.setURLSchemeHandler(Assets(), forURLScheme: "fixture")
    let view = WKWebView(frame: frame, configuration: config)
    window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
    window.contentView = view
    view.pageZoom = CGFloat(zoom)
    view.load(URLRequest(url: URL(string: "fixture://local/index.html")!))
    do {
        try waitUntil { !view.isLoading && view.url != nil }
        let end = Date().addingTimeInterval(10)
        while try evaluate(view, "document.querySelector('[data-panel-picker]') && document.querySelector('[data-action=pairing-open]') ? 'ready' : ''") != "ready" {
            if Date() > end { throw URLError(.timedOut) }
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
        }
        let errors = try evaluate(view, """
        (() => {
          const problems = [];
          const main = document.querySelector("main"), picker = document.querySelector("[data-panel-picker]");
          const compact = !!picker.getClientRects().length;
          if (Math.abs(innerWidth - \(width / zoom)) > 2 || matchMedia("(prefers-color-scheme: dark)").matches !== \(dark)) problems.push("wrong size or theme");
          if (main.clientHeight < innerHeight * .5) problems.push("navigation takes over half the window");
          const buttons = [...document.querySelectorAll("[data-nav]")];
          if (buttons.length !== 7) problems.push("missing panel");
          for (const b of buttons) {
            const name = b.dataset.nav;
            if (compact) { picker.value = name; picker.dispatchEvent(new Event("change")); }
            else b.click();
            const panel = document.querySelector('[data-panel="' + name + '"]');
            if (panel.hidden || !panel.children.length) problems.push(name + " not mounted");
            const control = [...panel.querySelectorAll("button:enabled, input:enabled, select:enabled, summary")].find(c => c.getClientRects().length);
            if (!control) { problems.push(name + " missing controls"); continue; }
            control.focus();
            control.scrollIntoView({block:"nearest"});
            const r = control.getBoundingClientRect(), m = main.getBoundingClientRect();
            if (document.activeElement !== control || r.top < m.top - 1 || r.bottom > m.bottom + 1 || r.left < m.left - 1 || r.right > m.right + 1)
              problems.push(name + " focus outside main");
            if (main.scrollWidth > main.clientWidth + 2) problems.push(name + " overflow " + (main.scrollWidth - main.clientWidth));
            if (problems.length) break;
          }
          if (!problems.length) document.querySelector('[data-nav=devices]').click();
          return problems.join(", ");
        })()
        """)
        if !errors.isEmpty { throw NSError(domain: label, code: 1, userInfo: [NSLocalizedDescriptionKey: errors]) }
    } catch {
        try? capture(view, label + "-failure")
        throw error
    }
    try capture(view, label)
    print("PASS \(label)")
}

var failures = 0
for (width, height) in [(520, 560), (1140, 800)] {
    for zoom in [1, 2] {
        for dark in [false, true] {
            do { try check(width: width, height: height, zoom: zoom, dark: dark) }
            catch { failures += 1; print("FAIL \(width)x\(height) zoom=\(zoom) dark=\(dark) \(error.localizedDescription)") }
        }
    }
}
exit(failures == 0 ? 0 : 1)
