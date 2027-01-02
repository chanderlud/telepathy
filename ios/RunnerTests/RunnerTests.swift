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

  func testLaunchPreparesSoundEffectsWithoutMicrophoneInput() {
    let session = AVAudioSession.sharedInstance()
    XCTAssertEqual(session.category, .playback)
    XCTAssertTrue(session.categoryOptions.contains(.mixWithOthers))
    XCTAssertTrue(session.currentRoute.inputs.isEmpty)
    XCTAssertGreaterThan(session.outputNumberOfChannels, 0)
    XCTAssertGreaterThan(session.sampleRate, 0)
  }
}
