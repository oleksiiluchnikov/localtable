import AppKit
import SwiftUI

final class LocaltableMenuBarAppDelegate: NSObject, NSApplicationDelegate {
    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.setActivationPolicy(.accessory)
    }
}

@main
struct LocaltableMenuBarApp: App {
    @NSApplicationDelegateAdaptor(LocaltableMenuBarAppDelegate.self) private var appDelegate
    @StateObject private var controller = LocaltableController()

    var body: some Scene {
        MenuBarExtra(controller.menuBarTitle, systemImage: controller.menuSystemImage) {
            VStack(alignment: .leading, spacing: 12) {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(alignment: .center, spacing: 8) {
                        Circle()
                            .fill(controller.statusColor)
                            .frame(width: 10, height: 10)

                        Text(controller.statusHeadline)
                            .font(.headline)

                        Spacer(minLength: 0)

                        if controller.isBusy {
                            ProgressView()
                                .controlSize(.small)
                        }
                    }

                    Text(controller.statusDetail)
                        .font(.caption)
                        .foregroundStyle(.secondary)

                    if let endpointLabel = controller.endpointLabel {
                        Text(endpointLabel)
                            .font(.caption.monospaced())
                            .textSelection(.enabled)
                    }

                    Text(controller.apiKeyStatus)
                        .font(.caption2)
                        .foregroundStyle(.secondary)

                    if let version = controller.daemonVersion {
                        Text("Daemon version \(version)")
                            .font(.caption2)
                            .foregroundStyle(.tertiary)
                    }

                    Text(controller.lastUpdatedLabel)
                        .font(.caption2)
                        .foregroundStyle(.tertiary)
                }

                if let feedbackMessage = controller.feedbackMessage {
                    Divider()

                    Text(feedbackMessage)
                        .font(.caption)
                        .foregroundStyle(controller.feedbackColor)
                        .fixedSize(horizontal: false, vertical: true)
                }

                Divider()

                Group {
                    if controller.trackedBases.isEmpty {
                        Text("Add tracked bases in Settings to browse tables here.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    } else {
                        ForEach(controller.trackedBases) { base in
                            Menu(base.menuTitle) {
                                Button("Open Base Schema", action: { controller.openBaseSchema(base) })
                                Button("Copy Base ID", action: { controller.copyBaseID(base) })

                                if let errorMessage = base.errorMessage {
                                    Divider()
                                    Text(errorMessage)
                                        .foregroundStyle(.secondary)
                                } else {
                                    Divider()
                                    ForEach(base.tables) { table in
                                        Menu(table.name) {
                                            Button("Open Records", action: { controller.openTableRecords(base: base, table: table) })
                                            Button("Copy Table Endpoint", action: { controller.copyTableEndpoint(base: base, table: table) })
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                Divider()

                Group {
                    Button("Refresh Now", action: controller.refresh)

                    if controller.canCopyEndpoint {
                        Button("Copy Endpoint", action: controller.copyEndpoint)
                    }

                    if controller.canOpenEndpoint {
                        Button("Open Endpoint in Browser", action: controller.openEndpoint)
                    }
                }

                Divider()

                Button("Settings...", action: controller.openSettingsWindow)

                Divider()

                Group {
                    Button(controller.installButtonTitle, action: controller.installOrRestartService)
                        .disabled(!controller.canInstallOrRestartService)

                    Button("Uninstall Launch Agent", action: controller.uninstallService)
                        .disabled(!controller.canUninstallService)

                    Button(controller.apiKeyButtonTitle, action: controller.promptForApiKey)
                        .disabled(controller.isBusy)
                }

                Divider()

                Group {
                    Button("Reveal Logs", action: controller.openLogLocation)
                    Button("Reveal Secrets File", action: controller.openSecretsFile)
                    Button("Open Config Folder", action: controller.openConfigFolder)

                    if controller.isCliMissing {
                        Button("Open Install Guide", action: controller.openInstallGuide)
                    }
                }

                Divider()
                Button("Quit", action: controller.quit)
                    .disabled(controller.isBusy)
            }
            .padding(12)
            .frame(minWidth: 340, alignment: .leading)
        }

        Settings {
            LocaltableSettingsView(controller: controller)
        }
    }
}
