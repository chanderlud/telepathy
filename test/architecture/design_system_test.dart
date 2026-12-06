import 'dart:io';

import 'package:flutter_test/flutter_test.dart';

/// Keeps the app on its own design system (lib/ui) after the migration off
/// Material: Flutter deprecated package:flutter/material.dart and
/// cupertino.dart in 3.50, and the app's look comes from lib/ui tokens and
/// components rather than a Material theme.
final RegExp _bannedImport = RegExp(
  r'''^\s*(import|export)\s+['"]package:(flutter/(material|cupertino)\.dart|material_ui/|cupertino_ui/)''',
  multiLine: true,
);
final RegExp _suppressedDeprecation =
    RegExp(r'ignore(_for_file)?:.*deprecated_member_use');

Iterable<File> _dartFiles(String root) => Directory(root)
    .listSync(recursive: true)
    .whereType<File>()
    .where((File f) => f.path.endsWith('.dart'))
    // Generated Flutter Rust Bridge bindings are not app UI code.
    .where(
        (File f) => !f.path.replaceAll(r'\', '/').contains('lib/core/rust/'));

void main() {
  test('no file under lib/ or test/ imports Material or Cupertino', () {
    final List<String> offenders = <String>[
      for (final String root in <String>['lib', 'test'])
        for (final File file in _dartFiles(root))
          if (_bannedImport.hasMatch(file.readAsStringSync())) file.path,
    ];
    expect(offenders, isEmpty,
        reason: 'Build UI from package:telepathy/ui/ui.dart instead.');
  });

  test('no file suppresses deprecation warnings', () {
    final List<String> offenders = <String>[
      for (final String root in <String>['lib', 'test'])
        for (final File file in _dartFiles(root))
          if (_suppressedDeprecation.hasMatch(file.readAsStringSync()))
            file.path,
    ];
    expect(offenders, isEmpty);
  });

  test('pubspec ships no Material fonts or Material-based packages', () {
    final String pubspec = File('pubspec.yaml').readAsStringSync();
    expect(pubspec, isNot(matches(RegExp(r'uses-material-design:\s*true'))));
    for (final String package in <String>[
      'material_ui',
      'cupertino_ui',
      'flutter_colorpicker',
      'cupertino_icons',
    ]) {
      expect(pubspec, isNot(matches(RegExp('^\\s+$package:', multiLine: true))),
          reason: '$package depends on Material or Cupertino');
    }
  });

  test('the detector recognizes the imports it bans', () {
    for (final String source in <String>[
      "import 'package:flutter/material.dart';",
      'import "package:flutter/cupertino.dart" show CupertinoIcons;',
      "import 'package:material_ui/material_ui.dart';",
      "export 'package:cupertino_ui/cupertino_ui.dart';",
      "  import 'package:flutter/material.dart' hide Overlay;",
    ]) {
      expect(_bannedImport.hasMatch(source), isTrue, reason: source);
    }
    for (final String source in <String>[
      "import 'package:flutter/widgets.dart';",
      "import 'package:telepathy/ui/ui.dart';",
      '// Replaces package:flutter/material.dart widgets.',
    ]) {
      expect(_bannedImport.hasMatch(source), isFalse, reason: source);
    }
  });
}
