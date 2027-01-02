import AVFAudio
import Flutter
import QuickLook
import UIKit

@main
@objc class AppDelegate: FlutterAppDelegate, FlutterImplicitEngineDelegate,
  QLPreviewControllerDataSource
{
  private var previewed: URL?
  private var callActivity: CallActivity?
  private var callInterruptions: CallInterruptions?

  override func application(
    _ application: UIApplication,
    didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]?
  ) -> Bool {
    // Like call audio, cues should play in Silent Mode. Leave activation to the
    // first stream and allow other apps' audio to keep playing.
    do {
      try AVAudioSession.sharedInstance().setCategory(.playback, options: .mixWithOthers)
    } catch {
      NSLog("Could not configure sound effect playback: %@", error.localizedDescription)
    }
    return super.application(application, didFinishLaunchingWithOptions: launchOptions)
  }

  func didInitializeImplicitFlutterEngine(_ engineBridge: FlutterImplicitEngineBridge) {
    GeneratedPluginRegistrant.register(with: engineBridge.pluginRegistry)
    if let registrar = engineBridge.pluginRegistry.registrar(forPlugin: "TelepathyCall") {
      let channel = FlutterMethodChannel(name: "telepathy/call", binaryMessenger: registrar.messenger())
      let interruptions = CallInterruptions { generation in
        channel.invokeMethod("hangUp", arguments: generation)
      }
      callInterruptions = interruptions
      let activity = CallActivity { generation in
        channel.invokeMethod("showCall", arguments: generation)
      }
      callActivity = activity
      registrar.addSceneDelegate(activity)
      CallControlIntent.handle = { [weak activity] id, action in
        guard let generation = activity?.generation(for: id) else { return }
        await withCheckedContinuation { finished in
          channel.invokeMethod(action.rawValue, arguments: generation) { _ in
            finished.resume()
          }
        }
      }
      channel.setMethodCallHandler { [weak interruptions, weak activity] call, result in
        if call.method == "activity" {
          activity?.publish(call.arguments)
          result(nil)
          return
        }
        guard let generation = call.arguments as? Int64 else {
          result(FlutterError(code: "invalid", message: "Missing call identifier", details: nil))
          return
        }
        switch call.method {
        case "start":
          interruptions?.start(generation)
          activity?.start(generation)
        case "stop":
          interruptions?.stop(generation)
          activity?.stop(generation)
        default:
          result(FlutterMethodNotImplemented)
          return
        }
        result(nil)
      }
    }
    if let registrar = engineBridge.pluginRegistry.registrar(forPlugin: "TelepathyFiles") {
      FlutterMethodChannel(name: "telepathy/files", binaryMessenger: registrar.messenger())
        .setMethodCallHandler { [weak self] call, result in self?.handleFile(call, result) }
    }
  }

  private func handleFile(_ call: FlutterMethodCall, _ result: FlutterResult) {
    guard let arguments = call.arguments as? [String: Any],
      let path = arguments["path"] as? String,
      FileManager.default.fileExists(atPath: path),
      let screen = topViewController()
    else {
      result(FlutterError(code: "missing", message: "The file or the screen is gone", details: nil))
      return
    }
    let url = URL(fileURLWithPath: path)

    switch call.method {
    case "open":
      guard QLPreviewController.canPreview(url as NSURL) else {
        result(false)
        return
      }
      previewed = url
      let preview = QLPreviewController()
      preview.dataSource = self
      screen.present(preview, animated: true)
      result(true)
    case "share":
      let sheet = UIActivityViewController(activityItems: [url], applicationActivities: nil)
      // An iPad raises an exception when the sheet has no source.
      sheet.popoverPresentationController?.sourceView = screen.view
      sheet.popoverPresentationController?.sourceRect = CGRect(
        x: arguments["x"] as? Double ?? 0,
        y: arguments["y"] as? Double ?? 0,
        width: arguments["width"] as? Double ?? 1,
        height: arguments["height"] as? Double ?? 1)
      screen.present(sheet, animated: true)
      result(nil)
    default:
      result(FlutterMethodNotImplemented)
    }
  }

  private func topViewController() -> UIViewController? {
    let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
    var top = scenes.compactMap(\.keyWindow).first?.rootViewController
    while let presented = top?.presentedViewController { top = presented }
    return top
  }

  func numberOfPreviewItems(in controller: QLPreviewController) -> Int {
    previewed == nil ? 0 : 1
  }

  func previewController(_ controller: QLPreviewController, previewItemAt index: Int)
    -> QLPreviewItem
  {
    previewed! as NSURL
  }
}

final class CallInterruptions: NSObject {
  private let hangUp: (Int64) -> Void
  private var generation: Int64?
  private var interrupted = false

  init(center: NotificationCenter = .default, hangUp: @escaping (Int64) -> Void) {
    self.hangUp = hangUp
    super.init()
    center.addObserver(
      self, selector: #selector(handleInterruption), name: AVAudioSession.interruptionNotification,
      object: AVAudioSession.sharedInstance())
  }

  func start(_ generation: Int64) {
    if self.generation != generation {
      self.generation = generation
      interrupted = false
    }
  }

  func stop(_ generation: Int64) {
    if self.generation == generation {
      self.generation = nil
      interrupted = false
    }
  }

  @objc private func handleInterruption(_ notification: Notification) {
    guard let generation,
      let type = notification.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt
    else { return }

    if type == AVAudioSession.InterruptionType.began.rawValue {
      interrupted = true
      return
    }
    guard interrupted, type == AVAudioSession.InterruptionType.ended.rawValue else { return }
    interrupted = false
    let options = notification.userInfo?[AVAudioSessionInterruptionOptionKey] as? UInt ?? 0
    // CPAL only restarts the audio units when iOS allows resumption.
    if !AVAudioSession.InterruptionOptions(rawValue: options).contains(.shouldResume) {
      hangUp(generation)
    }
  }
}
