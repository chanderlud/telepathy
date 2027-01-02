import AppIntents

enum CallAction: String, AppEnum {
  case mute, unmute, hangUp

  static let typeDisplayRepresentation: TypeDisplayRepresentation = "Call control"
  static let caseDisplayRepresentations: [Self: DisplayRepresentation] = [
    .mute: "Mute", .unmute: "Unmute", .hangUp: "End call",
  ]
}

struct CallControlIntent: LiveActivityIntent {
  static let title: LocalizedStringResource = "Control Telepathy call"
  static let isDiscoverable = false

  // LiveActivityIntent runs in the app process, where the call channel is registered.
  @MainActor static var handle: (@MainActor (String, CallAction) async -> Void)?

  @Parameter(title: "Activity") var activityID: String
  @Parameter(title: "Action") var action: CallAction

  init() {}

  init(_ action: CallAction, activityID: String) {
    self.action = action
    self.activityID = activityID
  }

  @MainActor
  func perform() async throws -> some IntentResult {
    await Self.handle?(activityID, action)
    return .result()
  }
}
