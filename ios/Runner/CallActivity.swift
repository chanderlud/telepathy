import ActivityKit
import Flutter
import UIKit

final class CallActivity: NSObject, FlutterSceneLifeCycleDelegate {
  private typealias LiveCall = Activity<CallAttributes>

  private let showCall: (Int64) -> Void
  private var generation: Int64?
  private var activity: LiveCall?
  private var pending: (CallAttributes, CallAttributes.ContentState)?
  private var update: Task<Void, Never>?

  init(showCall: @escaping (Int64) -> Void) {
    self.showCall = showCall
    super.init()
    // A scene can become active before the application is ready to start an activity.
    NotificationCenter.default.addObserver(
      self, selector: #selector(requestIfActive), name: UIApplication.didBecomeActiveNotification,
      object: nil)
    // Only the activities present at launch belong to a previous process.
    for stale in LiveCall.activities {
      Task { await stale.end(nil, dismissalPolicy: .immediate) }
    }
  }

  func generation(for activityID: String) -> Int64? {
    // Flutter generations restart at launch. The ActivityKit ID also distinguishes processes.
    guard activity?.id == activityID else { return nil }
    return generation
  }

  func start(_ generation: Int64) {
    if let previous = self.generation, previous != generation { stop(previous) }
    self.generation = generation
  }

  func stop(_ generation: Int64) {
    guard self.generation == generation else { return }
    self.generation = nil
    pending = nil
    guard let activity else { return }
    self.activity = nil
    Task { [update] in
      await update?.value
      await activity.end(nil, dismissalPolicy: .immediate)
    }
    update = nil
  }

  func publish(_ arguments: Any?) {
    guard let fields = arguments as? [String: Any],
      let generation = fields["generation"] as? Int64, generation == self.generation,
      let room = fields["room"] as? Bool,
      let startedAt = fields["startedAt"] as? Int64,
      let name = fields["name"] as? String,
      let muted = fields["muted"] as? Bool,
      let deafened = fields["deafened"] as? Bool,
      let reconnecting = fields["reconnecting"] as? Bool,
      let waiting = fields["waiting"] as? Bool
    else { return }

    let state = CallAttributes.ContentState(
      name: name, muted: muted, deafened: deafened, reconnecting: reconnecting, waiting: waiting)
    if let activity {
      // Wait for earlier changes so a slow mute cannot overwrite a later unmute.
      update = Task { [update] in
        await update?.value
        await activity.update(ActivityContent(state: state, staleDate: nil))
      }
    } else {
      let attributes = CallAttributes(
        generation: generation, room: room,
        startedAt: Date(timeIntervalSince1970: Double(startedAt) / 1000))
      pending = (attributes, state)
      requestIfActive()
    }
  }

  @objc private func requestIfActive() {
    // iOS allows local updates in the background, but requires a foreground start.
    guard let (attributes, state) = pending, UIApplication.shared.applicationState == .active
    else { return }
    pending = nil
    guard ActivityAuthorizationInfo().areActivitiesEnabled else { return }
    do {
      activity = try LiveCall.request(
        attributes: attributes, content: ActivityContent(state: state, staleDate: nil))
    } catch {
      NSLog("Could not show call Live Activity: %@", error.localizedDescription)
    }
  }

  func scene(_ scene: UIScene, openURLContexts contexts: Set<UIOpenURLContext>) -> Bool {
    guard let activity, contexts.contains(where: { $0.url == activity.attributes.url })
    else { return false }
    showCall(activity.attributes.generation)
    return true
  }
}
