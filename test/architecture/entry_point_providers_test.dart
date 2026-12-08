import 'dart:io';

import 'package:flutter_test/flutter_test.dart';

/// The type an entry point offers the widget tree: the type argument of a
/// typed ChangeNotifierProvider or Provider constructed with .value(...).
final RegExp _providedType = RegExp(
  r'\b(?:ChangeNotifierProvider|Provider)<([A-Z]\w*)>(?:<[^>]*>)?\.value\(',
);

/// The type the UI asks the widget tree for: the type argument of a
/// BuildContext read, watch or select extension call, Provider.of,
/// Consumer or Selector.
final RegExp _consumedType = RegExp(
  r'\b(?:context\.(?:read|watch|select)|Provider\.of|Consumer|Selector)'
  r'<([A-Z]\w*)',
);

Set<String> _provided(String path) => _providedType
    .allMatches(File(path).readAsStringSync())
    .map((RegExpMatch m) => m.group(1)!)
    .toSet();

Iterable<File> _uiDartFiles() => Directory('lib')
    .listSync(recursive: true)
    .whereType<File>()
    .where((File f) => f.path.endsWith('.dart'))
    // Generated bridge types and the mock backend are not screens.
    .where((File f) =>
        !f.path.contains('lib/core/rust/') &&
        !f.path.contains('lib/core/testing/'));

void main() {
  test('the real entry point provides every type the UI asks for', () {
    final Set<String> consumed = <String>{
      for (final File file in _uiDartFiles())
        ..._consumedType
            .allMatches(file.readAsStringSync())
            .map((RegExpMatch m) => m.group(1)!),
    };
    final Set<String> provided = _provided('lib/main.dart');

    expect(provided, isNotEmpty,
        reason: 'lib/main.dart must spell out its provider types.');
    expect(consumed.difference(provided), isEmpty,
        reason: 'Screens read these types but lib/main.dart provides '
            'none of them.');
  });

  test('mock mode provides every type the real app provides', () {
    final Set<String> real = _provided('lib/main.dart');
    final Set<String> mock = _provided('lib/mock_main.dart');

    expect(real, isNotEmpty);
    expect(
      mock.difference(real),
      isEmpty,
      reason: 'Only the mock app provides these types.',
    );
    expect(
      real.difference(mock),
      isEmpty,
      reason: 'Mock mode lacks these providers, so a screen that reads one '
          'throws ProviderNotFoundException in mock mode (the Settings '
          'crash fixed in PR #121).',
    );
  });
}
