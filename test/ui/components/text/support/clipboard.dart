import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

/// Stands in for the platform clipboard: the engine is absent in widget
/// tests, so Clipboard calls go to this handler on the platform channel.
/// The text it holds is observable through [text].
class MockClipboard {
  MockClipboard(this._tester, {String? text}) : _text = text {
    _tester.binding.defaultBinaryMessenger
        .setMockMethodCallHandler(SystemChannels.platform, _handle);
  }

  final WidgetTester _tester;
  String? _text;

  /// The current clipboard text, or null when empty.
  String? get text => _text;

  Future<Object?> _handle(MethodCall call) async {
    switch (call.method) {
      case 'Clipboard.getData':
        return _text == null ? null : <String, Object?>{'text': _text};
      case 'Clipboard.hasStrings':
        return <String, Object?>{'value': _text?.isNotEmpty ?? false};
      case 'Clipboard.setData':
        _text = (call.arguments as Map<Object?, Object?>)['text'] as String?;
        return null;
    }
    return null;
  }

  void dispose() {
    _tester.binding.defaultBinaryMessenger
        .setMockMethodCallHandler(SystemChannels.platform, null);
  }
}
