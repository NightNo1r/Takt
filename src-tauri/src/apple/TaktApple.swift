import AppKit
import EventKit
import Foundation
import UserNotifications

private typealias Fields = [String: Any]
private let listName = "Takt"
private let notificationPrefix = "dev.takt.desktop.task."
private let taskCategory = "dev.takt.desktop.task-actions"
private let taskActions = [("done", "Mark done", "Выполнено"), ("30m", "In 30 minutes", "Через 30 минут"), ("2h", "In 2 hours", "Через 2 часа"), ("tomorrow", "Tomorrow at 09:00", "Завтра в 09:00")]
private let taskURLPrefix = "takt://task/"
private let signalURLPrefix = "takt://signal/"

private struct AppleError: LocalizedError {
    let message: String
    init(_ message: String) { self.message = message }
    var errorDescription: String? { message }
}

// Rust calls from a serial worker. Framework callbacks run on their own queues.
private func wait<T>(_ operation: (@escaping (Result<T, Error>) -> Void) -> Void) throws -> T {
    let ready = DispatchSemaphore(value: 0)
    var result: Result<T, Error>?
    operation { value in
        result = value
        ready.signal()
    }
    guard ready.wait(timeout: .now() + 120) == .success, let result else {
        throw AppleError("Timed out waiting for macOS")
    }
    return try result.get()
}

private func bundled() -> Bool {
    // UNUserNotificationCenter raises an Objective-C exception in unbundled CLI/dev builds.
    Bundle.main.bundleURL.pathExtension == "app" && Bundle.main.bundleIdentifier == "dev.takt.desktop"
}

private func fullAccess(_ store: EKEventStore, for entity: EKEntityType) throws -> Fields {
    guard bundled() else { throw AppleError("Open Takt.app to grant access") }
    if EKEventStore.authorizationStatus(for: entity) == .fullAccess { return ["granted": true] }
    let granted: Bool = try wait { reply in
        let completion: EKEventStoreRequestAccessCompletionHandler = { ok, error in
            if let error { reply(.failure(error)) } else { reply(.success(ok)) }
        }
        if entity == .event { store.requestFullAccessToEvents(completion: completion) }
        else { store.requestFullAccessToReminders(completion: completion) }
    }
    guard granted else { return ["granted": false] }
    // A successful callback can precede the status change. Only enable sync after full access is visible.
    let deadline = ContinuousClock.now.advanced(by: .seconds(2))
    while EKEventStore.authorizationStatus(for: entity) != .fullAccess && ContinuousClock.now < deadline {
        Thread.sleep(forTimeInterval: 0.05)
    }
    let status = EKEventStore.authorizationStatus(for: entity)
    if status == .notDetermined {
        throw AppleError("macOS accepted the permission, but EventKit has not refreshed it. Quit and reopen Takt, then connect again.")
    }
    return ["granted": status == .fullAccess]
}

private func value(_ fields: Fields, _ key: String) throws -> String {
    guard let text = fields[key] as? String, !text.isEmpty else { throw AppleError("Missing \(key)") }
    return text
}

private class AppleEvents: NSObject, UNUserNotificationCenterDelegate {
    static let shared = AppleEvents()
    var storeChanged: (@convention(c) () -> Void)?
    var navigate: (@convention(c) (UnsafePointer<CChar>) -> Void)?
    private var observers: [EKEntityType: NSObjectProtocol] = [:]

    // Calendar and Reminders are independently enabled even when both use iCloud.
    func watch(_ store: EKEventStore, for entity: EKEntityType) {
        guard observers[entity] == nil else { return }
        observers[entity] = NotificationCenter.default.addObserver(forName: .EKEventStoreChanged, object: store, queue: nil) { _ in
            self.storeChanged?()
        }
    }

    func stop(_ entity: EKEntityType) {
        if let observer = observers.removeValue(forKey: entity) { NotificationCenter.default.removeObserver(observer) }
    }

    private func send(_ payload: Fields) {
        guard let data = try? JSONSerialization.data(withJSONObject: payload) else { return }
        String(decoding: data, as: UTF8.self).withCString { navigate?($0) }
    }

    func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification,
                                withCompletionHandler done: @escaping (UNNotificationPresentationOptions) -> Void) {
        // Foreground delivery is observable even if the user dismisses before the next scan.
        if var receipt = taskReceipt(notification) {
            receipt["observed"] = true
            send(receipt)
        }
        done([.banner, .list, .sound])
    }

    func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
                                withCompletionHandler done: @escaping () -> Void) {
        guard let target = responsePayload(response) else { done(); return }
        // Keep the OS response alive while Rust commits a quick action, including at cold launch.
        DispatchQueue.global(qos: .userInitiated).async {
            self.send(target)
            done()
        }
    }

    private func responsePayload(_ response: UNNotificationResponse) -> Fields? {
        let info = response.notification.request.content.userInfo
        guard let scope = info["scope"] as? String else { return nil }
        var target: Fields = ["scope": scope]
        if let task = info["taskId"] as? String {
            target["id"] = task
            target["epoch"] = info["epoch"]
            target["generation"] = info["generation"]
            target["at"] = deliveryTime(response.notification)
            if response.actionIdentifier == UNNotificationDismissActionIdentifier {
                target["observed"] = true
            } else if response.actionIdentifier != UNNotificationDefaultActionIdentifier {
                guard taskActions.contains(where: { $0.0 == response.actionIdentifier }) else { return nil }
                target["action"] = response.actionIdentifier
            }
        } else if info["view"] as? String == "today", response.actionIdentifier == UNNotificationDefaultActionIdentifier {
            target["view"] = "today"
            target["epoch"] = info["epoch"]
        } else { return nil }
        return target
    }
}

@_cdecl("takt_apple_observe")
public func observe(_ change: @escaping @convention(c) () -> Void,
                    _ click: @escaping @convention(c) (UnsafePointer<CChar>) -> Void) {
    AppleEvents.shared.storeChanged = change
    AppleEvents.shared.navigate = click
    if bundled() {
        let center = UNUserNotificationCenter.current()
        center.delegate = AppleEvents.shared
        // Category IDs preserve the language of each profile, even when Takt is closed.
        let categories = ["en", "ru"].map { language in
            let actions = taskActions.map { UNNotificationAction(identifier: $0.0, title: language == "ru" ? $0.2 : $0.1, options: []) }
            return UNNotificationCategory(identifier: language == "ru" ? taskCategory + ".ru" : taskCategory,
                actions: actions, intentIdentifiers: [], options: [.customDismissAction])
        }
        center.setNotificationCategories(Set(categories))
    }
}

// CalDAV covers iCloud and other providers. A user-selected source ID scopes each container.
private func accountSources(_ store: EKEventStore, for entity: EKEntityType) -> [EKSource] {
    var seen = Set<String>()
    return store.calendars(for: entity).filter(\.allowsContentModifications)
        .compactMap(\.source).filter { seen.insert($0.sourceIdentifier).inserted }
        .sorted { $0.title.localizedStandardCompare($1.title) == .orderedAscending }
}

private func ensureContainer(_ store: EKEventStore, for entity: EKEntityType, _ fields: Fields) throws -> Fields {
    let key = entity == .event ? "calendarId" : "listId"
    let sourceID = fields["sourceId"] as? String
    func linked(_ cal: EKCalendar, _ source: EKSource) -> Fields {
        [key: cal.calendarIdentifier, "sourceId": source.sourceIdentifier, "sourceTitle": source.title]
    }

    // Only the stored ID identifies the existing container after a calendar is renamed.
    if let id = fields[key] as? String, let cal = store.calendar(withIdentifier: id), let source = cal.source,
       cal.allowsContentModifications, cal.allowedEntityTypes.contains(entity == .event ? .event : .reminder),
       entity == .event || cal.title == listName, sourceID == nil || sourceID == source.sourceIdentifier {
        return linked(cal, source)
    }
    guard fields["attach"] as? Bool == true else {
        throw AppleError("The linked Takt calendar or reminders list is unavailable. Reconnect in Settings.")
    }
    guard let sourceID, let source = accountSources(store, for: entity).first(where: { $0.sourceIdentifier == sourceID }) else {
        throw AppleError("Choose an available account in Settings.")
    }
    let matches = source.calendars(for: entity).filter { $0.title == listName && $0.allowsContentModifications }
    guard matches.count <= 1 else { throw AppleError("Multiple writable calendars or lists are named Takt in this account.") }
    if let existing = matches.first { return linked(existing, source) }
    let target = EKCalendar(for: entity, eventStore: store)
    target.source = source
    target.title = listName
    try store.saveCalendar(target, commit: true)
    return linked(target, source)
}

private final class Reminders {
    static let shared = Reminders()
    private lazy var store = EKEventStore()

    private func list(_ id: String) throws -> EKCalendar {
        guard let list = store.calendar(withIdentifier: id), list.title == listName,
              list.allowedEntityTypes.contains(.reminder), list.allowsContentModifications else {
            throw AppleError("The linked Takt reminders list is unavailable")
        }
        return list
    }

    private func due(_ text: String?) throws -> DateComponents? {
        guard let text else { return nil }
        // Rust normalizes dates into local yyyy-MM-ddTHH:mm, including the 09:00 all-day default.
        let parts = text.split(whereSeparator: { "-T:".contains($0) }).compactMap { Int($0) }
        guard parts.count == 5 else { throw AppleError("Invalid reminder date") }
        return DateComponents(calendar: Calendar(identifier: .gregorian),
                              year: parts[0], month: parts[1], day: parts[2], hour: parts[3], minute: parts[4])
    }

    private func dateText(_ components: DateComponents?) -> String? {
        guard let c = components, let y = c.year, let m = c.month, let d = c.day else { return nil }
        let date = String(format: "%04d-%02d-%02d", y, m, d)
        guard let hour = c.hour else { return date }
        // Timed reminders may carry a zone from another device.
        if let zone = c.timeZone {
            var calendar = Calendar(identifier: .gregorian)
            calendar.timeZone = zone
            if let instant = calendar.date(from: c) {
                let local = Calendar(identifier: .gregorian).dateComponents(in: .current, from: instant)
                return String(format: "%04d-%02d-%02dT%02d:%02d", local.year!, local.month!, local.day!, local.hour!, local.minute!)
            }
        }
        return date + String(format: "T%02d:%02d", hour, c.minute ?? 0)
    }

    private func recurrence(_ rule: EKRecurrenceRule?) -> String? {
        guard let rule else { return nil }
        let unit: String
        switch rule.frequency {
        case .daily: unit = "day"
        case .weekly: unit = "week"
        case .monthly: unit = "month"
        case .yearly: unit = "year"
        @unknown default: return nil
        }
        if rule.interval != 1 { return "every \(rule.interval) \(unit)s" }
        if rule.frequency == .weekly, let days = rule.daysOfTheWeek {
            let weekdays = Set(days.map { $0.dayOfTheWeek.rawValue })
            if weekdays == Set(2...6) { return "every weekday" }
            let names = ["sunday", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday"]
            if days.count == 1, let day = weekdays.first, (1...7).contains(day) { return "every " + names[day - 1] }
        }
        return ["day": "daily", "week": "weekly", "month": "monthly", "year": "yearly"][unit]
    }

    // Keep geofences, sound and mail alarms under EventKit's ownership.
    private func alarmFields(_ alarm: EKAlarm) -> Fields? {
        guard alarm.structuredLocation == nil, alarm.proximity == .none, alarm.type == .display else { return nil }
        if let date = alarm.absoluteDate { return ["epoch": Int64(date.timeIntervalSince1970)] }
        let minutes = -alarm.relativeOffset / 60
        guard minutes >= 0, minutes <= Double(UInt32.max), minutes.rounded() == minutes else { return nil }
        return ["minutes": Int64(minutes)]
    }

    private func applyAlarms(_ rows: [Fields], to reminder: EKReminder) throws {
        let desired = try rows.map { row -> EKAlarm in
            if let epoch = row["epoch"] as? Int64 { return EKAlarm(absoluteDate: Date(timeIntervalSince1970: Double(epoch))) }
            if let minutes = row["minutes"] as? UInt32 { return EKAlarm(relativeOffset: -Double(minutes) * 60) }
            throw AppleError("Invalid reminder alarm")
        }
        let external = (reminder.alarms ?? []).filter { alarmFields($0) == nil }
        reminder.alarms = external + desired
    }

    private func fetch(_ calendar: EKCalendar) throws -> [Fields] {
        let reminders: [EKReminder] = try wait { reply in
            store.fetchReminders(matching: store.predicateForReminders(in: [calendar])) { rows in
                guard let rows else { reply(.failure(AppleError("Failed to fetch reminders"))); return }
                reply(.success(rows))
            }
        }
        // Verify authorization again before Rust interprets missing rows as deletions.
        guard EKEventStore.authorizationStatus(for: .reminder) == .fullAccess else {
            throw AppleError("Reminders access was revoked")
        }
        _ = try list(calendar.calendarIdentifier)
        return reminders.map { reminder in
            var fields: Fields = ["reminderId": reminder.calendarItemIdentifier, "title": reminder.title ?? "",
                                  "priority": reminder.priority, "isCompleted": reminder.isCompleted]
            fields["externalId"] = reminder.calendarItemExternalIdentifier
            fields["modified"] = reminder.lastModifiedDate?.timeIntervalSince1970
            fields["notes"] = reminder.notes
            fields["dueDate"] = dateText(reminder.dueDateComponents)
            fields["alarms"] = (reminder.alarms ?? []).compactMap(alarmFields)
            fields["recurrence"] = recurrence(reminder.recurrenceRules?.first)
            if let url = reminder.url?.absoluteString {
                if url.hasPrefix(taskURLPrefix) {
                    fields["taskId"] = String(url.dropFirst(taskURLPrefix.count))
                } else if url.hasPrefix(signalURLPrefix) {
                    let parts = url.dropFirst(signalURLPrefix.count).split(separator: "/")
                    guard parts.count == 2, let at = Int64(parts[1]) else { return fields }
                    fields["taskId"] = String(parts[0])
                    fields["signalAt"] = at
                }
            }
            return fields
        }
    }

    func run(_ op: String, _ fields: Fields) throws -> Any {
        if op == "access" { return ["authorized": bundled() && EKEventStore.authorizationStatus(for: .reminder) == .fullAccess] }
        if op == "unwatch" { AppleEvents.shared.stop(.reminder); return [:] as Fields }
        if op == "request" { return try fullAccess(store, for: .reminder) }
        guard bundled(), EKEventStore.authorizationStatus(for: .reminder) == .fullAccess else {
            throw AppleError("Takt needs full access to Reminders")
        }
        if op == "reminder-sources" {
            return accountSources(store, for: .reminder).map { ["id": $0.sourceIdentifier, "title": $0.title] }
        }
        if op == "ensure" { return try ensureContainer(store, for: .reminder, fields) }
        let calendar = try list(value(fields, "listId"))
        AppleEvents.shared.watch(store, for: .reminder)
        if op == "fetch" { return try fetch(calendar) }

        let signalAt = fields["signalAt"] as? Int64
        let signalURL = try signalAt.map { at in
            signalURLPrefix + (try value(fields, "taskId")) + "/" + String(at)
        }
        let reminder: EKReminder
        if op == "create" {
            reminder = EKReminder(eventStore: store)
            reminder.calendar = calendar
            // Recover an interrupted create before retrying or importing.
            let marker = try signalURL ?? (taskURLPrefix + value(fields, "taskId"))
            reminder.url = URL(string: marker)
        } else {
            let id = try value(fields, "reminderId")
            guard let item = store.calendarItem(withIdentifier: id) as? EKReminder,
                  item.calendar.calendarIdentifier == calendar.calendarIdentifier else {
                throw AppleError("Reminder no longer belongs to the linked Takt list")
            }
            // Retry from a fresh snapshot if iCloud changed the item while Rust was reconciling.
            if let expected = fields["modified"] as? Double, let actual = item.lastModifiedDate,
               abs(expected - actual.timeIntervalSince1970) > 0.000_001 {
                throw AppleError("Reminder changed during sync")
            }
            if let signalURL, item.url?.absoluteString != signalURL {
                throw AppleError("Scheduled reminder changed during sync")
            }
            reminder = item
        }
        switch op {
        case "create", "update":
            if fields["alarmOnly"] as? Bool != true {
                reminder.title = fields["title"] as? String ?? ""
                reminder.notes = fields["notes"] as? String
                if let signalAt {
                    let instant = Date(timeIntervalSince1970: Double(signalAt))
                    reminder.dueDateComponents = Calendar(identifier: .gregorian).dateComponents(
                        [.timeZone, .year, .month, .day, .hour, .minute, .second], from: instant)
                } else {
                    reminder.dueDateComponents = try due(fields["dueDate"] as? String)
                }
                reminder.priority = fields["priority"] as? Int ?? 0
            }
            if let alarms = fields["alarms"] as? [Fields] { try applyAlarms(alarms, to: reminder) }
            try store.save(reminder, commit: true)
        case "rename-signal":
            guard signalURL != nil else { throw AppleError("Missing signal identity") }
            reminder.title = try value(fields, "title")
            try store.save(reminder, commit: true)
        case "complete":
            reminder.isCompleted = true
            try store.save(reminder, commit: true)
        case "delete":
            try store.remove(reminder, commit: true)
            return [:] as Fields
        default: throw AppleError("Unknown Reminders operation")
        }
        return ["reminderId": reminder.calendarItemIdentifier, "externalId": reminder.calendarItemExternalIdentifier ?? ""]
    }
}

private final class CalendarEvents {
    static let shared = CalendarEvents()
    private lazy var store = EKEventStore()
    private static let maximumSpan: TimeInterval = 366 * 24 * 60 * 60

    private func interval(_ fields: Fields) throws -> DateInterval {
        func date(_ key: String) throws -> Date {
            let raw = try value(fields, key)
            if let date = try? Date(raw, strategy: .iso8601) { return date }
            return try Date(raw, strategy: .iso8601.time(includingFractionalSeconds: true))
        }
        let start = try date("start")
        let end = try date("end")
        guard end > start else { throw AppleError("Invalid Calendar date range") }
        return DateInterval(start: start, end: end)
    }

    private func calendar(_ id: String) throws -> EKCalendar {
        guard let cal = store.calendar(withIdentifier: id), cal.allowedEntityTypes.contains(.event),
              cal.allowsContentModifications else { throw AppleError("The linked Takt calendar is unavailable or read-only.") }
        return cal
    }

    private func events(_ cal: EKCalendar, _ range: DateInterval) throws -> [EKEvent] {
        // EventKit silently shortens long queries; the synchronizer issues bounded requests.
        guard range.duration <= Self.maximumSpan else { throw AppleError("Calendar queries cover up to 366 days") }
        let predicate = store.predicateForEvents(withStart: range.start, end: range.end, calendars: [cal])
        let events = store.events(matching: predicate)
        guard EKEventStore.authorizationStatus(for: .event) == .fullAccess else { throw AppleError("Calendar access was revoked") }
        _ = try calendar(cal.calendarIdentifier)
        return events
    }

    private func occurrenceKey(_ id: String, _ original: Date, allDay: Bool) -> String {
        let stamp = allDay ? String(original.formatted(Date.ISO8601FormatStyle(timeZone: .current)).prefix(10))
                           : original.ISO8601Format()
        return "takt-occ/" + Data(id.utf8).base64EncodedString() + "/" + stamp
    }

    // iCloud appends the nominal Apple reference-date seconds when it detaches one occurrence.
    // Accept that suffix only when the date matches and the series master corroborates it in this calendar.
    private func occurrenceIDs(_ event: EKEvent) throws -> Fields? {
        guard let slot = event.occurrenceDate, event.eventIdentifier != nil,
              let cloud = event.calendarItemExternalIdentifier, !cloud.isEmpty else { return nil }
        var master = event
        let suffix = "/RID=" + String(Int64(slot.timeIntervalSinceReferenceDate))
        if event.isDetached && cloud.hasSuffix(suffix) {
            let parentID = String(cloud.dropLast(suffix.count))
            let parents = store.calendarItems(withExternalIdentifier: parentID).compactMap { $0 as? EKEvent }
                .filter { $0.calendar?.calendarIdentifier == event.calendar?.calendarIdentifier &&
                    $0.calendarItemExternalIdentifier == parentID && $0.hasRecurrenceRules && !$0.isDetached }
            guard parents.count == 1, let parent = parents.first else {
                throw AppleError("Cannot identify the parent series of a detached Calendar event. Its task deadline was retained.")
            }
            master = parent
        }
        guard let masterLocal = master.eventIdentifier, let masterCloud = master.calendarItemExternalIdentifier else { return nil }
        let external = occurrenceKey(masterCloud, slot, allDay: master.isAllDay)
        var ids: Fields = ["id": occurrenceKey(masterLocal, slot, allDay: master.isAllDay), "externalId": external,
                           "occurrence": true, "seriesExternalId": masterCloud]
        let previous = occurrenceKey(cloud, slot, allDay: event.isAllDay)
        if previous != external { ids["legacyExternalId"] = previous }
        return ids
    }

    private func matchOccurrence(_ cal: EKCalendar, _ fields: Fields, at start: Date) throws -> EKEvent? {
        let range = DateInterval(start: start.addingTimeInterval(-1), duration: 2)
        let id = fields["eventId"] as? String
        let external = fields["externalId"] as? String
        func exact(_ candidates: [EKEvent]) throws -> EKEvent? {
            let matches = try candidates.filter { event in
                guard event.calendar?.calendarIdentifier == cal.calendarIdentifier,
                      event.hasRecurrenceRules || event.isDetached, let ids = try occurrenceIDs(event) else { return false }
                if let external {
                    return ids["externalId"] as? String == external || ids["legacyExternalId"] as? String == external
                }
                return ids["id"] as? String == id
            }
            guard matches.count <= 1 else { throw AppleError("Multiple events match the same Calendar occurrence.") }
            return matches.first
        }
        if let match = try exact(events(cal, range)) { return match }
        // A moved exception may fall outside the complete snapshot and the old start-time window.
        let prefix = "takt-occ/"
        guard let external, external.hasPrefix(prefix) else { return nil }
        let body = external.dropFirst(prefix.count)
        guard let slash = body.lastIndex(of: "/"), let bytes = Data(base64Encoded: String(body[..<slash])),
              let cloud = String(data: bytes, encoding: .utf8) else { return nil }
        let stamp = String(body[body.index(after: slash)...])
        let date = ISO8601DateFormatter()
        if stamp.count == 10 { date.formatOptions = [.withFullDate]; date.timeZone = .current }
        guard let slot = date.date(from: stamp) else { return nil }
        let suffix = "/RID=" + String(Int64(slot.timeIntervalSinceReferenceDate))
        let direct = cloud.hasSuffix(suffix) ? cloud : cloud + suffix
        return try exact(store.calendarItems(withExternalIdentifier: direct).compactMap { $0 as? EKEvent })
    }

    private func row(_ event: EKEvent) throws -> Fields {
        guard let id = event.eventIdentifier, let cal = event.calendar, let start = event.startDate,
              let end = event.endDate else { throw AppleError("Incomplete event in the linked Takt calendar") }
        let local = start.formatted(Date.ISO8601FormatStyle(timeZoneSeparator: .colon, timeZone: .current))
        let title = event.title ?? ""
        let recurring = event.hasRecurrenceRules || event.isDetached
        // Some providers omit lastModifiedDate. Detect concurrent changes to the synced fields in either case.
        let version: [Any] = [event.lastModifiedDate?.timeIntervalSince1970 as Any, title,
                              start.timeIntervalSince1970, end.timeIntervalSince1970, event.isAllDay, recurring]
        var snapshot: Fields = ["id": id, "title": title, "start": start.ISO8601Format(), "end": end.ISO8601Format(),
                                "allDay": event.isAllDay, "dueDate": event.isAllDay ? String(local.prefix(10)) : local,
                                "recurring": recurring, "calendarId": cal.calendarIdentifier, "calendarTitle": cal.title,
                                "modified": try JSONSerialization.data(withJSONObject: version).base64EncodedString()]
        snapshot["externalId"] = event.calendarItemExternalIdentifier
        if recurring {
            if let ids = try occurrenceIDs(event) {
                snapshot.merge(ids) { _, resolved in resolved }
            }
        } else if let url = event.url?.absoluteString, url.hasPrefix(taskURLPrefix) { snapshot["taskUrl"] = url }
        return snapshot
    }

    private func marked(_ url: String, _ cal: EKCalendar, _ range: DateInterval) throws -> [EKEvent] {
        // A task can be years away. Probe its original start without scanning years of occurrences.
        let window = DateInterval(start: range.start, duration: min(range.duration, 24 * 60 * 60))
        return try events(cal, window).filter { $0.url?.absoluteString == url }
    }

    private func find(_ cal: EKCalendar, _ fields: Fields) throws -> Fields {
        let marker = fields["taskUrl"] as? String
        let external = fields["externalId"] as? String
        func located(_ e: EKEvent) throws -> Fields {
            guard e.calendar?.calendarIdentifier == cal.calendarIdentifier else { return ["state": "moved"] }
            if (e.hasRecurrenceRules || e.isDetached), let id = fields["eventId"] as? String, !id.hasPrefix("takt-occ/") {
                // A former single event became a series. Bind the old task only to its original slot.
                let start = try interval(fields).start
                let range = DateInterval(start: start.addingTimeInterval(-1), duration: 2)
                let candidates = try events(cal, range).filter { occurrence in
                    occurrence.calendarItemExternalIdentifier == e.calendarItemExternalIdentifier &&
                        occurrence.occurrenceDate == start
                }
                guard candidates.count == 1, let match = candidates.first else { return ["state": "series-changed"] }
                return ["state":"found", "event":try row(match)]
            }
            return ["state": "found", "event": try row(e)]
        }
        if let id = fields["eventId"] as? String, id.hasPrefix("takt-occ/") {
            if let match = try matchOccurrence(cal, fields, at: interval(fields).start) { return try located(match) }
            return ["state": "missing"]
        }
        if let id = fields["eventId"] as? String, let event = store.event(withIdentifier: id) {
            if let external, let actual = event.calendarItemExternalIdentifier, actual != external,
               marker == nil || marker != event.url?.absoluteString { return ["state": "ambiguous"] }
            return try located(event)
        }
        if let external, !external.isEmpty {
            let candidates = store.calendarItems(withExternalIdentifier: external).compactMap { $0 as? EKEvent }
            if candidates.count == 1 { return try located(candidates[0]) }
            if candidates.count > 1 { return ["state": "ambiguous"] }
        }
        if let marker, fields["start"] is String, fields["end"] is String {
            let matches = try marked(marker, cal, interval(fields))
            if matches.count == 1 { return try located(matches[0]) }
            if matches.count > 1 { return ["state": "ambiguous"] }
        }
        guard EKEventStore.authorizationStatus(for: .event) == .fullAccess else { throw AppleError("Calendar access was revoked") }
        _ = try calendar(cal.calendarIdentifier)
        return ["state": "missing"]
    }

    private func editable(_ cal: EKCalendar, _ id: String, _ fields: Fields) throws -> EKEvent {
        if id.hasPrefix("takt-occ/") {
            let at = try Date(value(fields, "previousStart"), strategy: .iso8601)
            guard let match = try matchOccurrence(cal, fields, at: at),
                  try row(match)["modified"] as? String == value(fields, "modified") else {
                throw AppleError("Calendar occurrence changed. Refresh before editing it.")
            }
            return match
        }
        guard let event = store.event(withIdentifier: id), event.refresh(),
              event.calendar?.calendarIdentifier == cal.calendarIdentifier, !event.hasRecurrenceRules, !event.isDetached,
              try row(event)["modified"] as? String == value(fields, "modified") else {
            throw AppleError("Calendar event changed, moved or became recurring. Refresh to reconcile the change.")
        }
        return event
    }

    private func write(_ cal: EKCalendar, _ fields: Fields) throws -> Fields {
        let range = try interval(fields)
        let task = try value(fields, "taskId")
        guard let marker = URL(string: taskURLPrefix + task), try value(fields, "taskUrl") == marker.absoluteString,
              let allDay = fields["allDay"] as? Bool else { throw AppleError("Invalid task event") }
        let event: EKEvent
        if let id = fields["eventId"] as? String {
            event = try editable(cal, id, fields)
        } else {
            let matches = try marked(marker.absoluteString, cal, range)
            guard matches.count <= 1 else { throw AppleError("Multiple Calendar events link to this task.") }
            if let match = matches.first { return try row(match) }
            guard fields["recoverOnly"] as? Bool != true else { throw AppleError("The previous Calendar write is unconfirmed.") }
            event = EKEvent(eventStore: store)
            event.calendar = cal
        }
        // Keep personal event fields and URLs on imports. Takt owns only the title and dates.
        if event.url == nil && !event.hasRecurrenceRules && !event.isDetached { event.url = marker }
        event.title = try value(fields, "title")
        event.isAllDay = allDay
        event.startDate = range.start
        event.endDate = range.end
        try store.save(event, span: .thisEvent, commit: true)
        return (try? row(event)) ?? ["unconfirmed": true]
    }

    func run(_ op: String, _ fields: Fields) throws -> Any {
        let authorized = bundled() && EKEventStore.authorizationStatus(for: .event) == .fullAccess
        if op == "calendar-access" { return ["authorized": authorized] }
        if op == "calendar-unwatch" { AppleEvents.shared.stop(.event); return [:] as Fields }
        if op == "calendar-request" { return try fullAccess(store, for: .event) }
        guard authorized else { throw AppleError("Takt needs full access to Calendar in macOS Settings") }
        if op == "calendar-sources" {
            return accountSources(store, for: .event).map { ["id": $0.sourceIdentifier, "title": $0.title] }
        }
        if op == "calendar-ensure" {
            let result = try ensureContainer(store, for: .event, fields)
            AppleEvents.shared.watch(store, for: .event)
            return result
        }
        let cal = try calendar(value(fields, "calendarId"))
        switch op {
        case "calendar-snapshot", "calendar-events":
            return try events(cal, interval(fields)).sorted { $0.compareStartDate(with: $1) == .orderedAscending }.map(row)
        case "calendar-find":
            return try find(cal, fields)
        case "calendar-write":
            return try write(cal, fields)
        case "calendar-delete":
            let event = try editable(cal, value(fields, "eventId"), fields)
            try store.remove(event, span: .thisEvent, commit: true)
            return NSNull()
        default:
            throw AppleError("Unknown Calendar operation")
        }
    }
}

// macOS reuses a repeating request ID. Recover the most recent matching UTC slot on delivery.
private func deliveryTime(_ item: UNNotification) -> Int64? {
    let info = item.request.content.userInfo
    if let phase = info["phase"] as? Int64, let period = info["period"] as? Int64, period > 0 {
        let delivered = Int64(item.date.timeIntervalSince1970)
        return delivered - (delivered - phase) % period
    }
    return info["at"] as? Int64
}

private func taskReceipt(_ item: UNNotification) -> Fields? {
    let info = item.request.content.userInfo
    guard let scope = info["scope"], let epoch = info["epoch"], let id = info["taskId"],
          let generation = info["generation"], let at = deliveryTime(item) else { return nil }
    return ["scope": scope, "epoch": epoch, "id": id, "generation": generation, "at": at]
}

private func notificationStatus(_ center: UNUserNotificationCenter) throws -> UNAuthorizationStatus {
    try wait { reply in center.getNotificationSettings { reply(.success($0.authorizationStatus)) } }
}

private func add(_ request: UNNotificationRequest, to center: UNUserNotificationCenter) throws {
    let _: Void = try wait { reply in
        center.add(request) { error in
            if let error { reply(.failure(error)) } else { reply(.success(())) }
        }
    }
}

// A daily check-in follows local wall time. A task reminder targets one specific instant.
private func scheduledRequest(_ row: Fields, scope: String, epoch: String, sound: Bool, language: String) throws -> UNNotificationRequest? {
    let content = UNMutableNotificationContent()
    content.title = try value(row, "title")
    content.body = try value(row, "body")
    content.sound = sound ? .default : nil
    let trigger: UNCalendarNotificationTrigger
    if let daily = row["daily"] as? String {
        let clock = daily.split(separator: ":")
        guard clock.count == 2, let hour = Int(clock[0]), let minute = Int(clock[1]),
              (0..<24).contains(hour), (0..<60).contains(minute) else { throw AppleError("Invalid daily reminder time") }
        var parts = DateComponents(hour: hour, minute: minute)
        content.userInfo = ["scope": scope, "epoch": epoch, "view": "today", "daily": daily]
        if let weekday = row["weekday"] as? Int {
            // Foundation numbers Sunday first. The stored weekday follows ISO 8601 (Monday = 1).
            parts.weekday = weekday % 7 + 1
            content.userInfo["weekday"] = weekday
        }
        trigger = UNCalendarNotificationTrigger(dateMatching: parts, repeats: true)
    } else {
        guard let instant = row["at"] as? Double, instant > Date().timeIntervalSince1970 else { return nil }
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(secondsFromGMT: 0)!
        let at = Date(timeIntervalSince1970: instant)
        content.categoryIdentifier = language == "ru" ? taskCategory + ".ru" : taskCategory
        content.userInfo = ["scope": scope, "epoch": epoch, "taskId": try value(row, "id"),
                            "generation": try value(row, "generation")]
        if let period = row["period"] as? Int64 {
            let units: Set<Calendar.Component>
            switch period {
            case 60: units = [.second]
            case 3600: units = [.minute, .second]
            case 86400: units = [.hour, .minute, .second]
            case 604800: units = [.weekday, .hour, .minute, .second]
            default: throw AppleError("Invalid native reminder period")
            }
            var parts = calendar.dateComponents(units, from: at)
            parts.timeZone = calendar.timeZone
            trigger = UNCalendarNotificationTrigger(dateMatching: parts, repeats: true)
            content.userInfo["period"] = period
            content.userInfo["phase"] = Int64(instant) % period
        } else {
            let parts = calendar.dateComponents([.calendar, .timeZone, .year, .month, .day, .hour, .minute, .second], from: at)
            trigger = UNCalendarNotificationTrigger(dateMatching: parts, repeats: false)
            content.userInfo["at"] = Int64(instant)
        }
    }
    let id = notificationPrefix + scope + "." + (try value(row, "key"))
    return UNNotificationRequest(identifier: id, content: content, trigger: trigger)
}

private func notifications(_ op: String, _ fields: Fields) throws -> Any {
    if op == "notifications-settings" {
        guard let url = URL(string: "x-apple.systempreferences:com.apple.preference.notifications"),
              NSWorkspace.shared.open(url) else { throw AppleError("Could not open notification settings") }
        return [:] as Fields
    }
    guard bundled() else {
        if op == "notifications-delivered" { return [] as [Fields] }
        if op == "notifications-reconcile" { return [:] as Fields }
        if op == "notifications-diagnostics" { return ["permission": "unavailable", "pending": []] as Fields }
        return ["status": "denied"]
    }
    let center = UNUserNotificationCenter.current()
    if op == "notifications-test" || op == "notifications-request" {
        let granted: Bool = try wait { reply in
            center.requestAuthorization(options: [.alert, .sound]) { ok, error in
                if let error { reply(.failure(error)) } else { reply(.success(ok)) }
            }
        }
        guard granted else { return ["status": "denied"] }
        if op == "notifications-request" { return ["status": "granted"] }
        let content = UNMutableNotificationContent()
        let ru = fields["language"] as? String == "ru"
        content.title = ru ? "Уведомления включены" : "Reminders enabled"
        content.body = ru ? "Takt напомнит, когда наступит срок задачи." : "You'll be notified when tasks are due."
        content.sound = .default
        try add(UNNotificationRequest(identifier: "dev.takt.desktop.test", content: content, trigger: nil), to: center)
        return ["status": "granted"]
    }
    if op == "notifications-delivered" {
        let scope = try value(fields, "scope")
        let prefix = notificationPrefix + scope + "."
        let delivered: [UNNotification] = try wait { reply in center.getDeliveredNotifications { reply(.success($0)) } }
        return delivered.compactMap { item -> Fields? in
            guard item.request.identifier.hasPrefix(prefix) else { return nil }
            let info = item.request.content.userInfo
            var row = taskReceipt(item) ?? [:]
            row["nativeId"] = item.request.identifier
            row["epoch"] = info["epoch"]
            row["daily"] = info["daily"]
            row["weekday"] = info["weekday"]
            return row
        }
    }
    let status = try notificationStatus(center)
    if op == "notifications-diagnostics" {
        let scope = try value(fields, "scope")
        let epoch = try value(fields, "epoch")
        let pending: [UNNotificationRequest] = try wait { reply in
            center.getPendingNotificationRequests { reply(.success($0)) }
        }
        let rows: [Fields] = pending.compactMap { request in
            let info = request.content.userInfo
            guard info["scope"] as? String == scope, info["epoch"] as? String == epoch,
                  let trigger = request.trigger as? UNCalendarNotificationTrigger,
                  let date = trigger.nextTriggerDate() else { return nil }
            var row: Fields = ["key": String(request.identifier.dropFirst((notificationPrefix + scope + ".").count)),
                               "at": Int64(date.timeIntervalSince1970)]
            row["id"] = info["taskId"]
            row["generation"] = info["generation"]
            row["daily"] = info["daily"]
            row["weekday"] = info["weekday"]
            return row
        }
        let permission: String
        switch status {
        case .authorized, .provisional: permission = "granted"
        case .notDetermined: permission = "undetermined"
        case .denied: permission = "denied"
        @unknown default: permission = "unknown"
        }
        return ["permission": permission, "pending": rows.sorted { ($0["at"] as? Int64 ?? 0) < ($1["at"] as? Int64 ?? 0) }] as Fields
    }
    if op == "notifications-probe" {
        // The upstream IPC exposes only granted/denied. Undetermined is promptable on the next explicit test.
        return ["status": status == .denied ? "denied" : "granted"]
    }
    guard op == "notifications-reconcile", let rows = fields["rows"] as? [Fields] else { throw AppleError("Invalid notification operation") }
    let scope = try value(fields, "scope")
    let prefix = notificationPrefix + scope + "."
    let pending: [UNNotificationRequest] = try wait { reply in center.getPendingNotificationRequests { reply(.success($0)) } }
    let existing = Dictionary(uniqueKeysWithValues: pending.filter { $0.identifier.hasPrefix(prefix) }.map { ($0.identifier, $0) })
    let sound = fields["sound"] as? Bool ?? true
    let epoch = try value(fields, "epoch")
    let active = Set(fields["generations"] as? [String] ?? [])
    let boardKeys = Set(rows.filter { $0["daily"] is String }.compactMap { $0["key"] as? String })
    let delivered = fields["delivered"] as? [Fields] ?? []
    // Remove only banners from the snapshot whose observations Rust already saved.
    let stale = delivered.compactMap { row -> String? in
        guard let id = row["nativeId"] as? String, id.hasPrefix(prefix) else { return nil }
        if row["epoch"] as? String != epoch { return id }
        if let generation = row["generation"] as? String { return active.contains(generation) ? nil : id }
        if row["daily"] is String { return boardKeys.contains(String(id.dropFirst(prefix.count))) ? nil : id }
        return id
    }
    if !stale.isEmpty { center.removeDeliveredNotifications(withIdentifiers: stale) }
    let requests = try rows.compactMap { try scheduledRequest($0, scope: scope, epoch: epoch, sound: sound, language: fields["language"] as? String ?? "en") }
    let ids = Set(requests.map(\.identifier))
    let obsolete = existing.keys.filter { !ids.contains($0) }
    if !obsolete.isEmpty { center.removePendingNotificationRequests(withIdentifiers: obsolete) }
    guard status == .authorized || status == .provisional else { return [:] as Fields }
    for request in requests {
        let content = request.content
        if let old = existing[request.identifier]?.content, old.title == content.title, old.body == content.body, old.categoryIdentifier == content.categoryIdentifier,
           NSDictionary(dictionary: old.userInfo).isEqual(to: content.userInfo), (old.sound != nil) == sound { continue }
        try add(request, to: center)
    }
    return [:] as Fields
}

@_cdecl("takt_apple_call")
public func appleCall(_ command: UnsafePointer<CChar>, _ input: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>? {
    autoreleasepool {
        let response: Any
        do {
            let op = String(cString: command)
            let fields = try JSONSerialization.jsonObject(with: Data(String(cString: input).utf8)) as? Fields ?? [:]
            if op.hasPrefix("calendar-") {
                response = try CalendarEvents.shared.run(op, fields)
            } else {
                response = try op.hasPrefix("notifications-") ? notifications(op, fields) : Reminders.shared.run(op, fields)
            }
        } catch { response = ["error": error.localizedDescription] }
        guard let data = try? JSONSerialization.data(withJSONObject: response, options: [.fragmentsAllowed]) else { return nil }
        return strdup(String(decoding: data, as: UTF8.self))
    }
}

@_cdecl("takt_apple_free")
public func appleFree(_ response: UnsafeMutablePointer<CChar>) {
    free(response)
}
