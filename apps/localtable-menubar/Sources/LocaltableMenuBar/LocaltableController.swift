import AppKit
import Foundation
import ServiceManagement
import SwiftUI

private let defaultServiceLabel = "dev.localtable.daemon"
private let launchdStdoutLogPath = "/tmp/localtable.stdout.log"
private let launchdStderrLogPath = "/tmp/localtable.stderr.log"
private let trackedBaseIDsDefaultsKey = "trackedBaseIDs"

private struct StatusPayload: Decodable, Sendable {
    let daemon: DaemonPayload
    let paths: PathsPayload
    let service: ServicePayload
}

private struct DaemonPayload: Decodable, Sendable {
    let running: Bool
    let pid: Int?
    let httpUrl: String?
    let socketPath: String?
}

private struct PathsPayload: Decodable, Sendable {
    let cacheDir: String
    let configDir: String
    let logPath: String
}

private struct ServicePayload: Decodable, Sendable {
    let label: String?
    let installed: Bool
    let plistPath: String?
    let wrapperPath: String?
    let secretsPath: String?
}

private struct BaseMetadataPayload: Decodable, Sendable {
    let id: String
    let name: String
}

private struct BaseTablesPayload: Decodable, Sendable {
    let tables: [BaseTablePayload]
}

private struct BaseTablePayload: Decodable, Sendable {
    let id: String
    let name: String
}

private struct DaemonHealthPayload: Decodable, Sendable {
    let status: String?
    let version: String?
}

private struct DefaultPaths: Sendable {
    let configDir: String
    let logPath: String
    let secretsPath: String

    static func current(fileManager: FileManager) -> DefaultPaths {
        let configURL = fileManager.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Application Support/localtable", isDirectory: true)
        return DefaultPaths(
            configDir: configURL.path,
            logPath: configURL.appendingPathComponent("daemon.log").path,
            secretsPath: configURL.appendingPathComponent("secrets").path
        )
    }
}

private struct LocaltableSnapshot: Sendable {
    let binaryPath: String?
    let daemonRunning: Bool
    let daemonPid: Int?
    let httpUrl: String?
    let socketPath: String?
    let serviceInstalled: Bool
    let serviceLabel: String
    let configDir: String
    let logPath: String
    let secretsPath: String
    let apiKeyConfigured: Bool

    static func missingBinary(defaultPaths: DefaultPaths) -> LocaltableSnapshot {
        LocaltableSnapshot(
            binaryPath: nil,
            daemonRunning: false,
            daemonPid: nil,
            httpUrl: nil,
            socketPath: nil,
            serviceInstalled: false,
            serviceLabel: defaultServiceLabel,
            configDir: defaultPaths.configDir,
            logPath: defaultPaths.logPath,
            secretsPath: defaultPaths.secretsPath,
            apiKeyConfigured: FileManager.default.fileExists(atPath: defaultPaths.secretsPath)
        )
    }
}

struct LocaltableBase: Identifiable, Sendable {
    let id: String
    let name: String
    let tables: [LocaltableBaseTable]
    let errorMessage: String?

    var menuTitle: String {
        name == id ? id : "\(name) (\(id))"
    }
}

struct LocaltableBaseTable: Identifiable, Sendable {
    let id: String
    let name: String
}

private enum LocaltableHealthState: Sendable {
    case cliMissing
    case daemonUnavailable
    case daemonReachableWithoutLaunchAgent
    case daemonReachable
    case authFailed
    case baseAccessDegraded
    case healthy
}

private enum LocaltableMenuError: LocalizedError {
    case cliNotFound
    case commandFailed(command: String, details: String)
    case emptyApiKey
    case invalidBaseID
    case launchAtLoginUnavailable(details: String)
    case invalidDaemonURL
    case httpError(statusCode: Int, body: String)

    var errorDescription: String? {
        switch self {
        case .cliNotFound:
            return "Install the localtable CLI first so the menu bar app can control it."
        case let .commandFailed(command, details):
            if details.isEmpty {
                return "Command failed: \(command)"
            }
            return "Command failed: \(command)\n\(details)"
        case .emptyApiKey:
            return "AIRTABLE_API_KEY cannot be empty."
        case .invalidBaseID:
            return "Base IDs should look like appXXXXXXXXXXXXXX."
        case let .launchAtLoginUnavailable(details):
            return details
        case .invalidDaemonURL:
            return "The daemon reported an invalid HTTP URL."
        case let .httpError(statusCode, body):
            if body.isEmpty {
                return "HTTP request failed with status \(statusCode)."
            }
            return "HTTP request failed with status \(statusCode): \(body)"
        }
    }
}

@MainActor
final class LocaltableController: ObservableObject {
    @Published private(set) var lastErrorMessage: String?
    @Published private(set) var lastNoticeMessage: String?
    @Published private(set) var isBusy = false
    @Published private(set) var trackedBases: [LocaltableBase] = []
    @Published private(set) var trackedBaseIDs: [String]
    @Published private(set) var launchAtLoginEnabled = false
    @Published private(set) var launchAtLoginStatusText = "Launch at login is unavailable until the app is bundled."
    @Published private var snapshot: LocaltableSnapshot
    @Published private var healthState: LocaltableHealthState = .daemonUnavailable
    @Published private var lastUpdatedAt = Date.distantPast
    @Published private(set) var daemonVersion: String?

    private let fileManager = FileManager.default
    private let urlSession: URLSession
    private let userDefaults: UserDefaults
    private var refreshTimer: Timer?

    init(
        userDefaults: UserDefaults = .standard,
        urlSession: URLSession = .shared
    ) {
        self.userDefaults = userDefaults
        self.urlSession = urlSession
        self.trackedBaseIDs = Self.loadTrackedBaseIDs(from: userDefaults)
        self.snapshot = .missingBinary(defaultPaths: DefaultPaths.current(fileManager: FileManager.default))
        refreshLaunchAtLoginState()
        refresh()
        refreshTimer = Timer.scheduledTimer(withTimeInterval: 10, repeats: true) { [weak self] _ in
            Task { @MainActor in
                self?.refresh()
            }
        }
    }

    var menuSystemImage: String {
        switch healthState {
        case .healthy:
            return "bolt.horizontal.circle.fill"
        case .daemonReachable:
            return "bolt.horizontal.circle"
        case .daemonReachableWithoutLaunchAgent:
            return "bolt.badge.clock"
        case .authFailed:
            return "lock.trianglebadge.exclamationmark"
        case .baseAccessDegraded:
            return "exclamationmark.circle"
        case .daemonUnavailable:
            return "bolt.slash.circle"
        case .cliMissing:
            return "exclamationmark.triangle"
        }
    }

    var menuBarTitle: String {
        "localtable"
    }

    var statusColor: Color {
        switch healthState {
        case .healthy:
            return .green
        case .daemonReachable, .daemonReachableWithoutLaunchAgent, .baseAccessDegraded:
            return .yellow
        case .authFailed, .daemonUnavailable, .cliMissing:
            return .red
        }
    }

    var statusHeadline: String {
        switch healthState {
        case .healthy:
            return "Daemon healthy"
        case .daemonReachable:
            return "Daemon reachable"
        case .daemonReachableWithoutLaunchAgent:
            return "Daemon running without launchd"
        case .authFailed:
            return "Airtable auth failed"
        case .baseAccessDegraded:
            return "Base access degraded"
        case .daemonUnavailable:
            return isCliMissing ? "localtable CLI not found" : "Daemon unavailable"
        case .cliMissing:
            return "localtable CLI not found"
        }
    }

    var statusDetail: String {
        switch healthState {
        case .healthy:
            return trackedBases.isEmpty
                ? "The daemon is responding normally. Add tracked bases in Settings to browse tables here."
                : "The daemon, Airtable auth, and tracked base access are all working."
        case .daemonReachable:
            return "The daemon is responding, but no tracked bases are configured yet."
        case .daemonReachableWithoutLaunchAgent:
            return "The daemon is responding, but launchd is not installed to keep it alive."
        case .authFailed:
            return "The daemon is up, but Airtable rejected base metadata requests."
        case .baseAccessDegraded:
            return "The daemon is up, but at least one tracked base could not be loaded."
        case .daemonUnavailable:
            return isCliMissing
                ? "Install with Homebrew or copy the binary into ~/.local/bin."
                : "Restart or install the launch agent if localtable should already be running."
        case .cliMissing:
            return "Install with Homebrew or copy the binary into ~/.local/bin."
        }
    }

    var apiKeyStatus: String {
        snapshot.apiKeyConfigured
            ? "Launchd API key is stored in the local secrets file."
            : "No stored launchd API key. Daemon reads still need per-request auth."
    }

    var endpointLabel: String? {
        if let httpUrl = snapshot.httpUrl {
            return httpUrl
        }
        return snapshot.socketPath
    }

    var feedbackMessage: String? {
        lastErrorMessage ?? lastNoticeMessage
    }

    var feedbackColor: Color {
        lastErrorMessage == nil ? .secondary : .red
    }

    var lastUpdatedLabel: String {
        guard lastUpdatedAt != .distantPast else {
            return "Refreshing status..."
        }

        let formatter = RelativeDateTimeFormatter()
        formatter.unitsStyle = .short
        return "Updated \(formatter.localizedString(for: lastUpdatedAt, relativeTo: Date()))"
    }

    var installButtonTitle: String {
        snapshot.serviceInstalled ? "Restart Launch Agent" : "Install Launch Agent"
    }

    var apiKeyButtonTitle: String {
        snapshot.apiKeyConfigured ? "Replace Airtable API Key..." : "Set Airtable API Key..."
    }

    var canInstallOrRestartService: Bool {
        !isCliMissing && !isBusy
    }

    var canUninstallService: Bool {
        snapshot.serviceInstalled && !isBusy
    }

    var canCopyEndpoint: Bool {
        endpointLabel != nil && !isBusy
    }

    var canOpenEndpoint: Bool {
        snapshot.httpUrl != nil && !isBusy
    }

    var canToggleLaunchAtLogin: Bool {
        !isBusy
    }

    var isCliMissing: Bool {
        snapshot.binaryPath == nil
    }

    func refresh() {
        runAction(showBusy: false) {
            self.refreshLaunchAtLoginState()
            self.snapshot = try await self.loadSnapshot()
            self.daemonVersion = nil
            self.trackedBases = []
            self.healthState = self.evaluateHealthBeforeHTTP(snapshot: self.snapshot)

            if let httpURL = try self.httpBaseURL() {
                let healthPayload: DaemonHealthPayload = try await self.fetchJSON(from: httpURL.appending(path: "_local/health"))
                self.daemonVersion = healthPayload.version
                try await self.refreshTrackedBases(from: httpURL)
            }

            self.lastUpdatedAt = Date()
            self.lastErrorMessage = nil
        }
    }

    func installOrRestartService() {
        runAction {
            if self.snapshot.serviceInstalled {
                try await self.restartLaunchAgent()
                self.lastNoticeMessage = "Launch agent restarted."
            } else {
                _ = try await self.runLocaltable(arguments: ["install"])
                self.lastNoticeMessage = "Launch agent installed."
            }
            self.refresh()
        }
    }

    func uninstallService() {
        runAction {
            _ = try await self.runLocaltable(arguments: ["uninstall"])
            self.lastNoticeMessage = "Launch agent uninstalled."
            self.refresh()
        }
    }

    func promptForApiKey() {
        let alert = NSAlert()
        alert.messageText = "Set Airtable API Key"
        alert.informativeText = "The key is stored in the same local secrets file that launchd uses for automatic restarts."
        alert.alertStyle = .informational

        let textField = NSSecureTextField(frame: NSRect(x: 0, y: 0, width: 320, height: 24))
        textField.placeholderString = "Airtable access token"
        textField.stringValue = existingApiKey()
        alert.accessoryView = textField
        alert.addButton(withTitle: "Save")
        alert.addButton(withTitle: "Cancel")

        guard alert.runModal() == .alertFirstButtonReturn else {
            return
        }

        let apiKey = textField.stringValue
        runAction {
            try await self.writeApiKey(apiKey)
            self.lastNoticeMessage = "Stored Airtable API key for launchd."
            self.refresh()
        }
    }

    func addTrackedBaseID(_ input: String) {
        let normalized = input.trimmingCharacters(in: .whitespacesAndNewlines)
        guard normalized.range(of: #"^app[A-Za-z0-9]{6,}$"#, options: .regularExpression) != nil else {
            lastErrorMessage = LocaltableMenuError.invalidBaseID.localizedDescription
            return
        }

        guard !trackedBaseIDs.contains(normalized) else {
            lastNoticeMessage = "That base is already tracked."
            lastErrorMessage = nil
            return
        }

        trackedBaseIDs.append(normalized)
        trackedBaseIDs.sort()
        persistTrackedBaseIDs()
        lastNoticeMessage = "Added tracked base \(normalized)."
        lastErrorMessage = nil
        refresh()
    }

    func removeTrackedBaseID(_ baseID: String) {
        trackedBaseIDs.removeAll { $0 == baseID }
        persistTrackedBaseIDs()
        trackedBases.removeAll { $0.id == baseID }
        lastNoticeMessage = "Removed tracked base \(baseID)."
        lastErrorMessage = nil
        refresh()
    }

    func setLaunchAtLoginEnabled(_ enabled: Bool) {
        runAction {
            try self.updateLaunchAtLogin(enabled)
            self.refreshLaunchAtLoginState()
            self.lastNoticeMessage = enabled
                ? "Launch at login enabled."
                : "Launch at login disabled."
            self.lastErrorMessage = nil
        }
    }

    func openLogLocation() {
        let candidatePaths = [launchdStdoutLogPath, launchdStderrLogPath, snapshot.logPath]
        let logURLs = candidatePaths
            .map { URL(fileURLWithPath: $0) }
            .filter { fileManager.fileExists(atPath: $0.path) }

        if !logURLs.isEmpty {
            NSWorkspace.shared.activateFileViewerSelecting(logURLs)
            return
        }

        openURL(URL(fileURLWithPath: snapshot.configDir, isDirectory: true))
    }

    func openConfigFolder() {
        openURL(URL(fileURLWithPath: snapshot.configDir, isDirectory: true))
    }

    func openSecretsFile() {
        let secretsURL = URL(fileURLWithPath: snapshot.secretsPath)
        if fileManager.fileExists(atPath: secretsURL.path) {
            NSWorkspace.shared.activateFileViewerSelecting([secretsURL])
        } else {
            openURL(URL(fileURLWithPath: snapshot.configDir, isDirectory: true))
        }
    }

    func copyEndpoint() {
        guard let endpointLabel else {
            return
        }

        copyToPasteboard(endpointLabel)
        lastNoticeMessage = "Copied endpoint to the clipboard."
        lastErrorMessage = nil
    }

    func openEndpoint() {
        guard let httpUrl = snapshot.httpUrl,
              let url = URL(string: httpUrl)
        else {
            return
        }

        openURL(url)
    }

    func openBaseSchema(_ base: LocaltableBase) {
        guard let url = daemonURL(path: "v0/meta/bases/\(base.id)/tables") else {
            return
        }
        openURL(url)
    }

    func copyBaseID(_ base: LocaltableBase) {
        copyToPasteboard(base.id)
        lastNoticeMessage = "Copied base ID \(base.id)."
        lastErrorMessage = nil
    }

    func openTableRecords(base: LocaltableBase, table: LocaltableBaseTable) {
        guard var components = daemonURL(path: "v0/\(base.id)/\(table.id)").flatMap({
            URLComponents(url: $0, resolvingAgainstBaseURL: false)
        }) else {
            return
        }
        components.queryItems = [URLQueryItem(name: "maxRecords", value: "10")]
        if let url = components.url {
            openURL(url)
        }
    }

    func copyTableEndpoint(base: LocaltableBase, table: LocaltableBaseTable) {
        guard let url = daemonURL(path: "v0/\(base.id)/\(table.id)") else {
            return
        }
        copyToPasteboard(url.absoluteString)
        lastNoticeMessage = "Copied table endpoint for \(table.name)."
        lastErrorMessage = nil
    }

    func openSettingsWindow() {
        NSApp.sendAction(Selector(("showSettingsWindow:")), to: nil, from: nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    func openInstallGuide() {
        guard let url = URL(string: "https://github.com/oleksiiluchnikov/localtable#run") else {
            return
        }
        openURL(url)
    }

    func quit() {
        NSApp.terminate(nil)
    }

    private func evaluateHealthBeforeHTTP(snapshot: LocaltableSnapshot) -> LocaltableHealthState {
        if snapshot.binaryPath == nil {
            return .cliMissing
        }
        if snapshot.httpUrl == nil {
            return .daemonUnavailable
        }
        if !snapshot.serviceInstalled {
            return .daemonReachableWithoutLaunchAgent
        }
        return .daemonReachable
    }

    private func refreshTrackedBases(from httpURL: URL) async throws {
        guard !trackedBaseIDs.isEmpty else {
            healthState = snapshot.serviceInstalled ? .daemonReachable : .daemonReachableWithoutLaunchAgent
            return
        }

        var loadedBases: [LocaltableBase] = []
        var sawAuthFailure = false
        var sawOtherFailure = false

        for baseID in trackedBaseIDs {
            do {
                let baseMetadata: BaseMetadataPayload = try await fetchJSON(
                    from: httpURL.appending(path: "v0/meta/bases/\(baseID)")
                )
                let tablesPayload: BaseTablesPayload = try await fetchJSON(
                    from: httpURL.appending(path: "v0/meta/bases/\(baseID)/tables")
                )
                loadedBases.append(
                    LocaltableBase(
                        id: baseID,
                        name: baseMetadata.name,
                        tables: tablesPayload.tables.map { LocaltableBaseTable(id: $0.id, name: $0.name) },
                        errorMessage: nil
                    )
                )
            } catch let error as LocaltableMenuError {
                switch error {
                case let .httpError(statusCode, _):
                    if statusCode == 401 || statusCode == 403 {
                        sawAuthFailure = true
                    } else {
                        sawOtherFailure = true
                    }
                default:
                    sawOtherFailure = true
                }
                loadedBases.append(
                    LocaltableBase(
                        id: baseID,
                        name: baseID,
                        tables: [],
                        errorMessage: error.localizedDescription
                    )
                )
            } catch {
                sawOtherFailure = true
                loadedBases.append(
                    LocaltableBase(
                        id: baseID,
                        name: baseID,
                        tables: [],
                        errorMessage: error.localizedDescription
                    )
                )
            }
        }

        trackedBases = loadedBases
        if sawAuthFailure {
            healthState = .authFailed
        } else if sawOtherFailure {
            healthState = .baseAccessDegraded
        } else {
            healthState = .healthy
        }
    }

    private func refreshLaunchAtLoginState() {
        let status = SMAppService.mainApp.status
        switch status {
        case .enabled:
            launchAtLoginEnabled = true
            launchAtLoginStatusText = "The menu bar app will launch when you log in."
        case .requiresApproval:
            launchAtLoginEnabled = false
            launchAtLoginStatusText = "Launch at login needs approval in System Settings."
        case .notRegistered:
            launchAtLoginEnabled = false
            launchAtLoginStatusText = "Launch at login is currently off."
        case .notFound:
            launchAtLoginEnabled = false
            launchAtLoginStatusText = "Launch at login works once this menu bar app is installed as an app bundle."
        @unknown default:
            launchAtLoginEnabled = false
            launchAtLoginStatusText = "Launch at login status is unavailable."
        }
    }

    private func updateLaunchAtLogin(_ enabled: Bool) throws {
        do {
            if enabled {
                try SMAppService.mainApp.register()
            } else {
                try SMAppService.mainApp.unregister()
            }
        } catch {
            throw LocaltableMenuError.launchAtLoginUnavailable(details: error.localizedDescription)
        }
    }

    private func runAction(
        showBusy: Bool = true,
        _ operation: @escaping @MainActor () async throws -> Void
    ) {
        Task { @MainActor in
            if showBusy {
                isBusy = true
            }

            lastNoticeMessage = nil

            defer {
                if showBusy {
                    isBusy = false
                }
            }

            do {
                try await operation()
            } catch {
                lastErrorMessage = error.localizedDescription
            }
        }
    }

    private func loadSnapshot() async throws -> LocaltableSnapshot {
        let defaultPaths = DefaultPaths.current(fileManager: fileManager)
        guard let binaryPath = resolveBinaryPath() else {
            return .missingBinary(defaultPaths: defaultPaths)
        }

        let output = try await runProcess(executablePath: binaryPath, arguments: ["status", "--json"])
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let payload = try decoder.decode(StatusPayload.self, from: output)

        let secretsPath = payload.service.secretsPath ?? defaultPaths.secretsPath
        return LocaltableSnapshot(
            binaryPath: binaryPath,
            daemonRunning: payload.daemon.running,
            daemonPid: payload.daemon.pid,
            httpUrl: payload.daemon.httpUrl,
            socketPath: payload.daemon.socketPath,
            serviceInstalled: payload.service.installed,
            serviceLabel: payload.service.label ?? defaultServiceLabel,
            configDir: payload.paths.configDir,
            logPath: payload.paths.logPath,
            secretsPath: secretsPath,
            apiKeyConfigured: fileManager.fileExists(atPath: secretsPath)
        )
    }

    private func resolveBinaryPath() -> String? {
        let bundledBinary = Bundle.main.resourceURL?.appendingPathComponent("localtable").path
        let pathCandidates = ProcessInfo.processInfo.environment["PATH"]?
            .split(separator: ":")
            .map { "\($0)/localtable" } ?? []
        let knownPaths: [String?] = [
            bundledBinary,
            "/opt/homebrew/bin/localtable",
            "/usr/local/bin/localtable",
            fileManager.homeDirectoryForCurrentUser.appendingPathComponent(".local/bin/localtable").path,
        ]

        var seen = Set<String>()
        for path in pathCandidates + knownPaths.compactMap({ $0 }) {
            if seen.insert(path).inserted, fileManager.isExecutableFile(atPath: path) {
                return path
            }
        }

        return nil
    }

    private func runLocaltable(arguments: [String]) async throws -> Data {
        guard let binaryPath = snapshot.binaryPath ?? resolveBinaryPath() else {
            throw LocaltableMenuError.cliNotFound
        }
        return try await runProcess(executablePath: binaryPath, arguments: arguments)
    }

    private func restartLaunchAgent() async throws {
        let domainTarget = "gui/\(getuid())/\(snapshot.serviceLabel)"
        _ = try await runProcess(executablePath: "/bin/launchctl", arguments: ["kickstart", "-k", domainTarget])
    }

    private func runProcess(executablePath: String, arguments: [String]) async throws -> Data {
        try await Task.detached(priority: .userInitiated) {
            try Self.runProcessSync(executablePath: executablePath, arguments: arguments)
        }.value
    }

    private func httpBaseURL() throws -> URL? {
        guard let httpUrl = snapshot.httpUrl else {
            return nil
        }
        guard let url = URL(string: httpUrl) else {
            throw LocaltableMenuError.invalidDaemonURL
        }
        return url
    }

    private func daemonURL(path: String) -> URL? {
        guard let baseURL = try? httpBaseURL() else {
            return nil
        }
        return baseURL.appending(path: path)
    }

    private func fetchJSON<T: Decodable>(from url: URL) async throws -> T {
        var request = URLRequest(url: url)
        request.timeoutInterval = 5
        let (data, response) = try await urlSession.data(for: request)
        guard let httpResponse = response as? HTTPURLResponse else {
            throw LocaltableMenuError.commandFailed(command: url.absoluteString, details: "No HTTP response")
        }

        guard (200 ... 299).contains(httpResponse.statusCode) else {
            let body = String(decoding: data, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
            throw LocaltableMenuError.httpError(statusCode: httpResponse.statusCode, body: body)
        }

        return try JSONDecoder().decode(T.self, from: data)
    }

    nonisolated private static func runProcessSync(executablePath: String, arguments: [String]) throws -> Data {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: executablePath)
        process.arguments = arguments

        let stdout = Pipe()
        let stderr = Pipe()
        process.standardOutput = stdout
        process.standardError = stderr

        try process.run()
        process.waitUntilExit()

        let stdoutData = stdout.fileHandleForReading.readDataToEndOfFile()
        let stderrData = stderr.fileHandleForReading.readDataToEndOfFile()

        guard process.terminationStatus == 0 else {
            let detailData = stderrData.isEmpty ? stdoutData : stderrData
            let details = String(decoding: detailData, as: UTF8.self)
                .trimmingCharacters(in: .whitespacesAndNewlines)
            let command = ([executablePath] + arguments).joined(separator: " ")
            throw LocaltableMenuError.commandFailed(command: command, details: details)
        }

        return stdoutData
    }

    private func existingApiKey() -> String {
        Self.existingApiKey(atPath: snapshot.secretsPath)
    }

    nonisolated private static func existingApiKey(atPath path: String) -> String {
        guard let contents = try? String(contentsOfFile: path, encoding: .utf8) else {
            return ""
        }

        for line in contents.split(separator: "\n") {
            if let key = line.split(separator: "=", maxSplits: 1).last,
               line.hasPrefix("AIRTABLE_API_KEY=")
            {
                return String(key)
            }
        }

        return ""
    }

    private func writeApiKey(_ apiKey: String) async throws {
        let secretsPath = snapshot.secretsPath
        try await Task.detached(priority: .userInitiated) {
            try Self.writeApiKeySync(apiKey, secretsPath: secretsPath)
        }.value
    }

    nonisolated private static func writeApiKeySync(_ apiKey: String, secretsPath: String) throws {
        let trimmedApiKey = apiKey.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedApiKey.isEmpty else {
            throw LocaltableMenuError.emptyApiKey
        }

        let fileManager = FileManager.default
        let secretsURL = URL(fileURLWithPath: secretsPath)
        try fileManager.createDirectory(
            at: secretsURL.deletingLastPathComponent(),
            withIntermediateDirectories: true,
            attributes: nil
        )
        try "AIRTABLE_API_KEY=\(trimmedApiKey)\n".write(to: secretsURL, atomically: true, encoding: .utf8)
        try fileManager.setAttributes([.posixPermissions: 0o600], ofItemAtPath: secretsURL.path)
    }

    private func persistTrackedBaseIDs() {
        userDefaults.set(trackedBaseIDs, forKey: trackedBaseIDsDefaultsKey)
    }

    private func copyToPasteboard(_ value: String) {
        let pasteboard = NSPasteboard.general
        pasteboard.clearContents()
        pasteboard.setString(value, forType: .string)
    }

    private func openURL(_ url: URL) {
        NSWorkspace.shared.open(url)
    }

    private static func loadTrackedBaseIDs(from userDefaults: UserDefaults) -> [String] {
        let values = userDefaults.stringArray(forKey: trackedBaseIDsDefaultsKey) ?? []
        return Array(Set(values)).sorted()
    }
}
