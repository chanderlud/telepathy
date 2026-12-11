import 'package:telepathy/core/rust/overlay.dart';

/// The overlay bridge of the mock app: every call succeeds and changes
/// nothing, and the screen is 1920x1080. It lets the Windows-only Overlay
/// settings section open on any platform in mock mode.
class MockOverlay implements Overlay {
  const MockOverlay();

  @override
  (int, int) screenResolution() => (1920, 1080);

  @override
  Future<void> disable() async {}

  @override
  Future<void> enable() async {}

  @override
  Future<void> hide_() async {}

  @override
  Future<void> show_() async {}

  @override
  Future<void> moveOverlay({
    required int x,
    required int y,
    required int width,
    required int height,
  }) async {}

  @override
  Future<void> setBackgroundColor({required int backgroundColor}) async {}

  @override
  Future<void> setFontColor({required int fontColor}) async {}

  @override
  Future<void> setFontHeight({required int height}) async {}

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;
}
