import AppKit
import Carbon.HIToolbox

private typealias CommandEdge = @convention(c) (Int32, Double, UInt32) -> Void
private var reportEdge: CommandEdge?
private var modifierTap: CFMachPort?
private var tapSource: CFRunLoopSource?
private var localMonitor: Any?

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
        if let source = tapSource { CFRunLoopRemoveSource(CFRunLoopGetMain(), source, .commonModes) }
        if let tap = modifierTap { CFMachPortInvalidate(tap) }
        if let local = localMonitor { NSEvent.removeMonitor(local) }
        tapSource = nil
        modifierTap = nil
        localMonitor = nil
        reportEdge = report
        guard let report else { return true }
        report(-1, 0, 0)

        let mask = CGEventMask(1) << CGEventType.flagsChanged.rawValue
        let tap = CGEvent.tapCreate(tap: .cgSessionEventTap, place: .tailAppendEventTap,
            options: .listenOnly, eventsOfInterest: mask, callback: { _, kind, event, _ in
                if kind == .flagsChanged {
                    reportCommand(event)
                } else if let tap = modifierTap {
                    reportEdge?(-1, 0, 0)
                    CGEvent.tapEnable(tap: tap, enable: true)
                }
                return Unmanaged.passUnretained(event)
            }, userInfo: nil)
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
