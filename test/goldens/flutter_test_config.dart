import 'dart:async';
import 'dart:convert';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

/// Loads every font the app bundles before any golden test runs.
///
/// Widget tests render unknown font families with the square-glyph test
/// font, which would make the goldens useless for judging typography. The
/// fonts come from the test asset bundle's FontManifest.json, so the set
/// follows pubspec.yaml: Nunito today plus MaterialIcons while
/// `uses-material-design` is on. Loading happens here because font loading
/// is real I/O, which never completes inside a test body's fake-async zone.
Future<void> testExecutable(FutureOr<void> Function() testMain) async {
  TestWidgetsFlutterBinding.ensureInitialized();
  await _loadBundledFonts();
  await testMain();
}

Future<void> _loadBundledFonts() async {
  final String manifestJson = await rootBundle.loadString('FontManifest.json');
  final List<dynamic> manifest = json.decode(manifestJson) as List<dynamic>;
  for (final dynamic entry in manifest) {
    final Map<String, dynamic> family = entry as Map<String, dynamic>;
    final FontLoader loader = FontLoader(family['family'] as String);
    for (final dynamic font in family['fonts'] as List<dynamic>) {
      final String asset = (font as Map<String, dynamic>)['asset'] as String;
      loader.addFont(rootBundle.load(asset));
    }
    await loader.load();
  }
}
