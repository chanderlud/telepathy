import Flutter
import QuickLook
import UIKit

@main
@objc class AppDelegate: FlutterAppDelegate, FlutterImplicitEngineDelegate,
  QLPreviewControllerDataSource
{
  private var previewed: URL?

  override func application(
    _ application: UIApplication,
    didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]?
  ) -> Bool {
    return super.application(application, didFinishLaunchingWithOptions: launchOptions)
  }

  func didInitializeImplicitFlutterEngine(_ engineBridge: FlutterImplicitEngineBridge) {
    GeneratedPluginRegistrant.register(with: engineBridge.pluginRegistry)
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
