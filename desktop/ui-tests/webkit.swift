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
                  focus: {mode:"local"}, transfers: [], peers: [], roster: [], pairing: {} };
                ipc.useFake(toFake({state, events}));
                window.showWorkspace = () => {
                  const peers = structuredClone(events.app_state.peers);
                  const first = peers[0], second = peers[1];
                  first.their_perms.control = true;
                  // Keep an older peer so the clipboard compatibility hint and
                  // permission review compete for space with the file action.
                  first.caps = first.caps.filter(cap => cap !== "clip_mesh");
                  second.online = true;
                  second.pending_pair = false;
                  const layout = structuredClone(state.layout);
                  const pc = layout.doc.devices[1];
                  const display = pc.monitors.pop();
                  layout.doc.devices.push({ device: second.id, x: pc.x + display.x, y: 0,
                    monitors: [{ ...display, x: 0 }] });
                  layout.detected = layout.doc.devices.map(({ device, monitors }) => ({ device, monitors }));
                  second.last_error = null;
                  layout.doc.unplaced = [];
                  layout.doc.unplaced_monitors = [];
                  window.showLocal = () => ipc.emit(ipc.EVENTS.state, { ...state, peers, layout });
                  ipc.emit(ipc.EVENTS.state, { ...state, peers, layout, focus: {mode:"remote", peer:first.id} });
                };
                await import("./app.js");
                """.utf8)
            } else {
                // fixture.js exists only in memory. Resolving a nonexistent
                // file under a symlinked checkout can retain a different root.
                let file = ui.appendingPathComponent(url.path).standardizedFileURL.resolvingSymlinksInPath()
                guard file.path.hasPrefix(ui.resolvingSymlinksInPath().path + "/") else { throw URLError(.badURL) }
                if url.path == "/index.html" {
                    data = Data(try String(contentsOf: file, encoding: .utf8)
                        .replacingOccurrences(of: "src=\"app.js\"", with: "src=\"fixture.js\"").utf8)
                } else { data = try Data(contentsOf: file) }
            }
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
        while try evaluate(view, "document.querySelector('[data-panel-picker]') && document.querySelector('[data-local]:not([hidden])') && document.querySelector('[data-action=add-first]')?.getClientRects().length && document.querySelector('[data-panel=devices] [data-action=add-device]') && document.querySelector('[data-panel=connect] [data-action=pairing-open]') ? 'ready' : ''") != "ready" {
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
          if (buttons.length !== 4 || picker.options.length !== 4) problems.push("expected four menus");
          const menu = { devices: "home", layout: "home", connect: "home", onboarding: "settings" };
          for (const name of ["home", "devices", "layout", "transfer", "broadcast", "connect", "onboarding", "settings"]) {
            const parent = menu[name] || name;
            if (compact) { picker.value = parent; picker.dispatchEvent(new Event("change")); }
            else buttons.find(b => b.dataset.nav === parent).click();
            if (menu[name]) {
              const sub = document.querySelector('[data-view="' + name + '"]');
              if (!sub?.getClientRects().length) problems.push("inaccessible view " + name);
              sub?.click();
            }
            if (picker.value !== parent) problems.push("incorrect active menu " + name);
            const panel = document.querySelector('[data-panel="' + name + '"]');
            if (panel.hidden || !panel.children.length) problems.push(name + " not mounted");
            if (main.scrollHeight > main.clientHeight && !["auto","scroll"].includes(getComputedStyle(main).overflowY))
              problems.push(name + " content cannot scroll");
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
          if (!problems.length) {
            document.querySelector('[data-nav=home]').click();
            window.showWorkspace();
            const receiver = document.querySelector('[data-select][data-receiving=true]');
            const other = document.querySelector('[data-select][data-local-device=false][data-receiving=false]');
            other?.click();
            if (!receiver || !other || receiver.dataset.receiving !== "true" || other.getAttribute("aria-pressed") !== "true")
              problems.push("selection changed the receiver");
            if (!document.querySelector("[data-session-return]").getClientRects().length) problems.push("missing recovery");
            if (main.scrollWidth > main.clientWidth + 2) problems.push("home content overflows");
            const header = document.querySelector("[data-toolbar]");
            if (header.scrollHeight > header.clientHeight + 2 || header.scrollWidth > header.clientWidth + 2)
              problems.push("recovery or navigation outside toolbar");
            other?.click();
            // Everyday actions must stay visible at normal zoom, including
            // on both sides of the workspace layout breakpoints.
            if (\(zoom) === 1) {
              const viewport = main.getBoundingClientRect();
              for (const selector of ["[data-home-clipboard]", "[data-action=review-clipboard]",
                                      "[data-action=toggle-clipboard]", "[data-action=choose-files]"]) {
                const rect = main.querySelector(selector)?.getBoundingClientRect();
                if (!rect?.height || !rect.width || rect.top < viewport.top - 1 || rect.bottom > viewport.bottom + 1 ||
                    rect.left < viewport.left - 1 || rect.right > viewport.right + 1)
                  problems.push(selector + " is outside the visible workspace");
              }
            }
            const recovery = document.querySelector("[data-session-return]");
            recovery.focus();
            window.showLocal();
            if (document.activeElement !== document.querySelector("[data-panel=home]"))
              problems.push("lost keyboard focus when recovery disappeared");
            window.showWorkspace();
            document.activeElement.blur();
          }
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
// The header grows above 660px and the navigation moves to the side above
// 780px. The controls below the map are compact up to 760px. Check the
// first taller layouts as well as the minimum window.
let sizes = [
    (520, 560, [1, 2]), (520, 664, [1]), (520, 761, [1]), (780, 661, [1]), (780, 761, [1]), (781, 560, [1]),
    (781, 761, [1]), (850, 741, [1]), (900, 780, [1]), (900, 800, [1]), (1140, 800, [1, 2]),
]
for (width, height, zooms) in sizes {
    for zoom in zooms {
        for dark in [false, true] {
            do { try check(width: width, height: height, zoom: zoom, dark: dark) }
            catch { failures += 1; print("FAIL \(width)x\(height) zoom=\(zoom) dark=\(dark) \(error.localizedDescription)") }
        }
    }
}
exit(failures == 0 ? 0 : 1)
