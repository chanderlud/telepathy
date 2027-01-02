import ActivityKit
import AVFAudio
import XCTest
@testable import Runner

class RunnerTests: XCTestCase {
  private let center = NotificationCenter()

  private func interrupt(
    _ type: AVAudioSession.InterruptionType, options: AVAudioSession.InterruptionOptions = []
  ) {
    center.post(
      name: AVAudioSession.interruptionNotification, object: AVAudioSession.sharedInstance(),
      userInfo: [
        AVAudioSessionInterruptionTypeKey: type.rawValue,
        AVAudioSessionInterruptionOptionKey: options.rawValue,
      ])
  }

  func testOnlyEndsTheCallWhenTheInterruptionPreventsResumption() {
    var ended: [Int64] = []
    let calls = CallInterruptions(center: center) { ended.append($0) }
    defer { withExtendedLifetime(calls) {} }
    calls.start(11)
    interrupt(.began)
    interrupt(.ended, options: .shouldResume)
    XCTAssertEqual(ended, [])

    interrupt(.began)
    XCTAssertEqual(ended, [])
    interrupt(.ended)
    XCTAssertEqual(ended, [11])
  }

  func testEndedOrReplacedCallsCannotHangUpTheNextCall() {
    var ended: [Int64] = []
    let calls = CallInterruptions(center: center) { ended.append($0) }
    defer { withExtendedLifetime(calls) {} }
    calls.start(11)
    interrupt(.began)
    calls.stop(11)
    interrupt(.ended)
    calls.start(12)
    interrupt(.began)
    calls.start(13)
    interrupt(.ended)
    XCTAssertEqual(ended, [])

    interrupt(.began)
    calls.stop(12)
    interrupt(.ended)
    XCTAssertEqual(ended, [13])
  }

  @MainActor
  func testCallActivityIgnoresLateEventsAndCleansUpOnRelaunch() async throws {
    typealias LiveCall = Activity<CallAttributes>
    try XCTSkipUnless(ActivityAuthorizationInfo().areActivitiesEnabled)
    let startedAt = Int64(Date().timeIntervalSince1970 * 1000)
    func publish(_ calls: CallActivity, _ generation: Int64, muted: Bool) {
      calls.publish([
        "generation": generation, "name": "Café", "room": true, "startedAt": startedAt,
        "muted": muted, "deafened": false, "reconnecting": false, "waiting": false,
      ])
    }

    let calls = CallActivity { _ in }
    calls.start(1)
    publish(calls, 1, muted: false)
    let first = try XCTUnwrap(LiveCall.activities.first)
    XCTAssertEqual(calls.generation(for: first.id), 1)
    XCTAssertEqual(first.content.state.name, "Café")
    XCTAssertEqual(first.attributes.startedAt.timeIntervalSince1970,
      Double(startedAt) / 1000, accuracy: 0.001)
    publish(calls, 1, muted: true)
    let muted = expectation(for: NSPredicate { _, _ in first.content.state.muted }, evaluatedWith: nil)
    await fulfillment(of: [muted], timeout: 5)

    let relaunched = CallActivity { _ in }
    relaunched.start(2)
    defer { relaunched.stop(2) }
    publish(relaunched, 1, muted: true)
    publish(relaunched, 2, muted: false)
    relaunched.stop(1)
    let replaced = expectation(for: NSPredicate { _, _ in
      LiveCall.activities.map { $0.attributes.generation } == [2]
    }, evaluatedWith: nil)
    await fulfillment(of: [replaced], timeout: 5)
    XCTAssertEqual(LiveCall.activities.first?.content.state.muted, false)

    let second = try XCTUnwrap(LiveCall.activities.first)
    XCTAssertNil(relaunched.generation(for: first.id))
    XCTAssertEqual(relaunched.generation(for: second.id), 2)
    relaunched.stop(2)
    XCTAssertNil(relaunched.generation(for: second.id))
    let ended = expectation(for: NSPredicate { _, _ in
      LiveCall.activities.isEmpty
    }, evaluatedWith: nil)
    await fulfillment(of: [ended], timeout: 5)
  }

  func testLaunchPreparesSoundEffectsWithoutMicrophoneInput() {
    let session = AVAudioSession.sharedInstance()
    XCTAssertEqual(session.category, .playback)
    XCTAssertTrue(session.categoryOptions.contains(.mixWithOthers))
    XCTAssertTrue(session.currentRoute.inputs.isEmpty)
    XCTAssertGreaterThan(session.outputNumberOfChannels, 0)
    XCTAssertGreaterThan(session.sampleRate, 0)
  }
}
