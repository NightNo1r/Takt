import AppKit
import Carbon.HIToolbox

private typealias CommandEdge = @convention(c) (Int32, Double, UInt32) -> Void
private var reportEdge: CommandEdge?
private var modifierTap: CFMachPort?
private var tapSource: CFRunLoopSource?
private var localMonitor: Any?
private var activationObserver: NSObjectProtocol?
private var lastAccess = false

// A flags-only tap sees both Command keys across apps without observing typed characters.
private func reportCommand(_ event: CGEvent) {
    let code = event.getIntegerValueField(.keyboardEventKeycode)
    let command = code == kVK_Command || code == kVK_RightCommand
    let flags = event.flags.intersection([.maskCommand, .maskShift, .maskControl, .maskAlternate, .maskSecondaryFn])
    let edge: Int32 = command && flags == .maskCommand ? 1 : (command && flags.isEmpty ? 0 : -1)
    // Aggregate counts disqualify Command+C and Command-click without reading the key or mouse location.
    let activity = [CGEventType.keyDown, .leftMouseDown, .rightMouseDown, .otherMouseDown].reduce(UInt32(0)) {
        $0 &+ CGEventSource.counterForEventType(.combinedSessionState, eventType: $1)
    }
    reportEdge?(edge, Double(event.timestamp) / 1_000_000_000, activity)
}

@_cdecl("takt_command_monitor")
func setCommandMonitor(_ report: (@convention(c) (Int32, Double, UInt32) -> Void)?) -> Bool {
    // App startup and changes from Settings can enter on different threads.
    func configure() -> Bool {
        if let observer = activationObserver { NSWorkspace.shared.notificationCenter.removeObserver(observer) }
        activationObserver = nil
        if let source = tapSource { CFRunLoopRemoveSource(CFRunLoopGetMain(), source, .commonModes) }
        if let tap = modifierTap { CFMachPortInvalidate(tap) }
        if let local = localMonitor { NSEvent.removeMonitor(local) }
        tapSource = nil
        modifierTap = nil
        localMonitor = nil
        reportEdge = report
        guard let report else { return true }
        report(-1, 0, 0)

        // Reinstall after a permission change even when Settings returns focus to another app.
        lastAccess = CGPreflightListenEventAccess()
        activationObserver = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didActivateApplicationNotification, object: nil, queue: .main
        ) { _ in
            if lastAccess != CGPreflightListenEventAccess(), let callback = reportEdge {
                _ = setCommandMonitor(callback)
            }
        }
        let mask = CGEventMask(1) << CGEventType.flagsChanged.rawValue
        // Observe only modifier transitions, ahead of other session event taps.
        let tap = lastAccess ? CGEvent.tapCreate(tap: .cgSessionEventTap, place: .headInsertEventTap,
            options: .listenOnly, eventsOfInterest: mask, callback: { _, kind, event, _ in
                if kind == .flagsChanged {
                    reportCommand(event)
                } else if let tap = modifierTap {
                    reportEdge?(-1, 0, 0)
                    CGEvent.tapEnable(tap: tap, enable: true)
                }
                return Unmanaged.passUnretained(event)
            }, userInfo: nil) : nil
        if let tap, let source = CFMachPortCreateRunLoopSource(nil, tap, 0) {
            modifierTap = tap
            tapSource = source
            CFRunLoopAddSource(CFRunLoopGetMain(), source, .commonModes)
            CGEvent.tapEnable(tap: tap, enable: true)
            return true
        }

        // If the session rejects a global monitor, the gesture still works in Takt.
        localMonitor = NSEvent.addLocalMonitorForEvents(matching: .flagsChanged) { event in
            if let cg = event.cgEvent { reportCommand(cg) }
            return event
        }
        return false
    }
    return Thread.isMainThread ? configure() : DispatchQueue.main.sync(execute: configure)
}

// macOS handles consent. Request it only from the user's button in Settings.
@_cdecl("takt_request_command_access")
func requestCommandAccess() {
    DispatchQueue.main.async {
        if !CGPreflightListenEventAccess() {
            _ = CGRequestListenEventAccess()
            if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent") {
                NSWorkspace.shared.open(url)
            }
        }
    }
}

@_cdecl("takt_command_status")
func commandStatus() -> Int32 {
    func status() -> Int32 {
        if lastAccess != CGPreflightListenEventAccess(), let callback = reportEdge { _ = setCommandMonitor(callback) }
        guard CGPreflightListenEventAccess() else { return 0 }
        return modifierTap.map { CGEvent.tapIsEnabled(tap: $0) } == true ? 2 : 1
    }
    return Thread.isMainThread ? status() : DispatchQueue.main.sync(execute: status)
}

// Quick Add temporarily takes keyboard focus from the app that invoked it.
private var captureOrigin: NSRunningApplication?

@_cdecl("takt_focus_capture")
func focusCapture(_ pointer: UnsafeMutableRawPointer) {
    // Join the current full-screen Space before activating the Quick Add window.
    let window = Unmanaged<NSWindow>.fromOpaque(pointer).takeUnretainedValue()
    let front = NSWorkspace.shared.frontmostApplication
    captureOrigin = front?.processIdentifier == NSRunningApplication.current.processIdentifier ? nil : front
    var behavior = window.collectionBehavior
    behavior.subtract([.moveToActiveSpace, .fullScreenPrimary, .fullScreenNone, .primary, .auxiliary])
    behavior.formUnion([.canJoinAllSpaces, .fullScreenAuxiliary, .canJoinAllApplications])
    window.collectionBehavior = behavior
    NSApp.activate(ignoringOtherApps: true)
    window.makeKeyAndOrderFront(nil)
}

@_cdecl("takt_dismiss_capture")
func dismissCapture(_ pointer: UnsafeMutableRawPointer) {
    let window = Unmanaged<NSWindow>.fromOpaque(pointer).takeUnretainedValue()
    defer { captureOrigin = nil }
    // A click into another window has already chosen a destination for keyboard focus.
    if window.isKeyWindow, NSApp.isActive, let origin = captureOrigin, !origin.isTerminated {
        NSApp.yieldActivation(to: origin)
        _ = origin.activate(from: .current, options: [])
    }
    window.orderOut(nil)
}
