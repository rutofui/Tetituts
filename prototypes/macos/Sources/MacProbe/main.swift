import AppKit
import ApplicationServices
import CoreGraphics
import Foundation

func status() -> Bool {
    print("Accessibility trusted: \(AXIsProcessTrusted())")
    print("Input monitoring preflight: \(CGPreflightListenEventAccess())")
    print("Post event preflight: \(CGPreflightPostEventAccess())")
    var count: UInt32 = 0
    guard CGGetActiveDisplayList(0, nil, &count) == .success else {
        fputs("Could not enumerate active displays\n", stderr)
        return false
    }
    var displays = [CGDirectDisplayID](repeating: 0, count: Int(count))
    let result = CGGetActiveDisplayList(count, &displays, &count)
    guard result == .success else {
        fputs("Could not enumerate active displays: \(result.rawValue)\n", stderr)
        return false
    }
    for id in displays.prefix(Int(count)) {
        let bounds = CGDisplayBounds(id)
        print("Display \(id): bounds=(\(bounds.minX), \(bounds.minY), \(bounds.width), \(bounds.height)), rotation=\(CGDisplayRotation(id)) degrees")
    }
    return true
}

// Only count mouse clicks; never inspect or output input data.
func capture() -> Int32 {
    guard CGPreflightListenEventAccess() else {
        fputs("Input monitoring preflight denied; no tap created.\n", stderr)
        return 1
    }
    var clicks = 0
    let callback: CGEventTapCallBack = { _, type, event, context in
        if type == .leftMouseDown, let context = context {
            context.assumingMemoryBound(to: Int.self).pointee += 1
        }
        return Unmanaged.passUnretained(event)
    }
    return withUnsafeMutablePointer(to: &clicks) { pointer in
        let mask = CGEventMask(1) << CGEventType.leftMouseDown.rawValue
        guard let tap = CGEvent.tapCreate(tap: .cgSessionEventTap, place: .tailAppendEventTap,
                                          options: .listenOnly, eventsOfInterest: mask,
                                          callback: callback, userInfo: pointer),
              let source = CFMachPortCreateRunLoopSource(kCFAllocatorDefault, tap, 0) else {
            fputs("Could not create event tap.\n", stderr)
            return 1
        }
        CFRunLoopAddSource(CFRunLoopGetCurrent(), source, .defaultMode)
        CGEvent.tapEnable(tap: tap, enable: true)
        print("Listening for left-click count for 5 seconds; input is not suppressed.")
        CFRunLoopRunInMode(.defaultMode, 5, false)
        let enabled = CGEvent.tapIsEnabled(tap: tap)
        CGEvent.tapEnable(tap: tap, enable: false)
        CFRunLoopRemoveSource(CFRunLoopGetCurrent(), source, .defaultMode)
        CFMachPortInvalidate(tap)
        print("Left clicks observed: \(pointer.pointee); tap remained enabled: \(enabled)")
        if !enabled { return 1 }
        if pointer.pointee == 0 {
            fputs("No clicks observed; capture delivery is not established.\n", stderr)
            return 3
        }
        return 0
    }
}

let testMarker: Int64 = 0x5445544954555453

final class ProbeWindow: NSWindow {
    var testing = false
    var received: Set<String> = []

    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { true }

    override func sendEvent(_ event: NSEvent) {
        if testing && isKeyWindow && NSApp.isActive &&
            event.cgEvent?.getIntegerValueField(.eventSourceUserData) == testMarker {
            if event.type == .leftMouseDown && event.buttonNumber == 0 { received.insert("mouseDown") }
            if event.type == .leftMouseUp && event.buttonNumber == 0 { received.insert("mouseUp") }
            // ANSI A is a fixed test key; do not read or print event text.
            if event.type == .keyDown && event.keyCode == 0 { received.insert("keyDown") }
            if event.type == .keyUp && event.keyCode == 0 { received.insert("keyUp") }
        }
        super.sendEvent(event)
    }
}

func selfTest() -> Int32 {
    guard CGPreflightPostEventAccess() else {
        fputs("Post event preflight denied; no test events posted.\n", stderr)
        return 1
    }
    let app = NSApplication.shared
    app.setActivationPolicy(.regular)
    let window = ProbeWindow(contentRect: NSRect(x: 0, y: 0, width: 360, height: 160),
                             styleMask: [.titled, .closable], backing: .buffered, defer: false)
    window.title = "MacProbe self-test"
    window.center()
    let label = NSTextField(labelWithString: "MacProbe is testing a fixed click and key in this window.")
    label.frame = NSRect(x: 20, y: 60, width: 320, height: 40)
    window.contentView?.addSubview(label)
    window.makeKeyAndOrderFront(nil)
    app.activate(ignoringOtherApps: true)
    defer { window.testing = false; window.orderOut(nil); window.close() }

    // Give the window server a bounded opportunity to activate the window.
    let deadline = ProcessInfo.processInfo.systemUptime + 2
    while ProcessInfo.processInfo.systemUptime < deadline && (!app.isActive || !window.isKeyWindow) {
        RunLoop.current.run(until: Date().addingTimeInterval(0.05))
    }
    guard app.isActive, window.isKeyWindow, window.isVisible,
          let screen = window.screen, let primaryScreen = NSScreen.screens.first else {
        fputs("Test window did not become active and focused; no events posted.\n", stderr)
        return 1
    }
    let point = window.convertPoint(toScreen: NSPoint(x: 180, y: 80))
    // AppKit screen coordinates have a bottom-left origin; Quartz uses top-left.
    let quartzPoint = CGPoint(x: point.x, y: primaryScreen.frame.maxY - point.y)
    guard screen.frame.contains(point),
          let down = CGEvent(mouseEventSource: nil, mouseType: .leftMouseDown, mouseCursorPosition: quartzPoint, mouseButton: .left),
          let up = CGEvent(mouseEventSource: nil, mouseType: .leftMouseUp, mouseCursorPosition: quartzPoint, mouseButton: .left),
          let keyDown = CGEvent(keyboardEventSource: nil, virtualKey: 0, keyDown: true),
          let keyUp = CGEvent(keyboardEventSource: nil, virtualKey: 0, keyDown: false) else {
        fputs("Could not create test events.\n", stderr)
        return 1
    }
    guard app.isActive, window.isKeyWindow, window.isVisible else {
        fputs("Test window lost focus; no events posted.\n", stderr)
        return 1
    }
    window.testing = true
    // Post only to this process; never inject into another application.
    for event in [down, up, keyDown, keyUp] {
        event.setIntegerValueField(.eventSourceUserData, value: testMarker)
        event.postToPid(getpid())
    }
    let expected: Set<String> = ["mouseDown", "mouseUp", "keyDown", "keyUp"]
    let resultDeadline = ProcessInfo.processInfo.systemUptime + 2
    while ProcessInfo.processInfo.systemUptime < resultDeadline && app.isActive && window.isKeyWindow && !expected.isSubset(of: window.received) {
        RunLoop.current.run(until: Date().addingTimeInterval(0.05))
    }
    guard app.isActive, window.isKeyWindow, expected.isSubset(of: window.received) else {
        let missing = expected.subtracting(window.received).sorted().joined(separator: ", ")
        fputs("Self-test failed or lost focus; missing events: \(missing.isEmpty ? "none" : missing).\n", stderr)
        return 1
    }
    print("Self-test received mouse and key down/up in the focused test window.")
    return 0
}

let args = Array(CommandLine.arguments.dropFirst())
if args.isEmpty || args == ["status"] {
    exit(status() ? 0 : 1)
} else if args == ["capture"] {
    exit(capture())
} else if args == ["self-test"] {
    exit(selfTest())
} else {
    fputs("Usage: MacProbe [status|capture|self-test]\n", stderr)
    exit(2)
}
