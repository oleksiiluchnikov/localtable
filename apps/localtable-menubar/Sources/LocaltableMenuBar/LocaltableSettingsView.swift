import SwiftUI

struct LocaltableSettingsView: View {
    @ObservedObject var controller: LocaltableController
    @State private var newBaseID = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 18) {
            Text("localtable Settings")
                .font(.title3)
                .fontWeight(.semibold)

            VStack(alignment: .leading, spacing: 10) {
                Toggle(
                    "Launch menu bar app at login",
                    isOn: Binding(
                        get: { controller.launchAtLoginEnabled },
                        set: { controller.setLaunchAtLoginEnabled($0) }
                    )
                )
                .disabled(!controller.canToggleLaunchAtLogin)

                Text(controller.launchAtLoginStatusText)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }

            VStack(alignment: .leading, spacing: 10) {
                Text("Tracked Bases")
                    .font(.headline)

                HStack(spacing: 8) {
                    TextField("appXXXXXXXXXXXXXX", text: $newBaseID)
                        .textFieldStyle(.roundedBorder)

                    Button("Add") {
                        let pendingBaseID = newBaseID
                        newBaseID = ""
                        controller.addTrackedBaseID(pendingBaseID)
                    }
                    .disabled(newBaseID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }

                if controller.trackedBaseIDs.isEmpty {
                    Text("Add one or more Airtable base IDs to browse their tables from the menu bar.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                } else {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 8) {
                            ForEach(controller.trackedBaseIDs, id: \.self) { baseID in
                                HStack {
                                    Text(baseID)
                                        .font(.system(.body, design: .monospaced))

                                    Spacer()

                                    Button("Remove") {
                                        controller.removeTrackedBaseID(baseID)
                                    }
                                }
                            }
                        }
                    }
                    .frame(maxHeight: 150)
                }
            }

            VStack(alignment: .leading, spacing: 10) {
                Text("Service")
                    .font(.headline)

                Text(controller.statusHeadline)
                    .font(.body)
                Text(controller.statusDetail)
                    .font(.caption)
                    .foregroundStyle(.secondary)

                HStack(spacing: 8) {
                    Button(controller.apiKeyButtonTitle, action: controller.promptForApiKey)
                    Button("Reveal Logs", action: controller.openLogLocation)
                    Button("Open Config Folder", action: controller.openConfigFolder)
                }
            }

            Spacer(minLength: 0)
        }
        .padding(20)
        .frame(width: 460, height: 380, alignment: .topLeading)
    }
}
