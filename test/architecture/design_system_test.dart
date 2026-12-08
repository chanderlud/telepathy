import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';

const _bannedPackages = <String>{
  'material_ui',
  'cupertino_ui',
  'flutter_colorpicker',
  'cupertino_icons',
};

final RegExp _materialSdkPath = RegExp(
  r'^flutter/(?:(?:material|cupertino)\.dart$|src/(?:material|cupertino)/)',
);
final RegExp _deprecationIgnore = RegExp(
  r'^//+[ \t]*ignore(?:_for_file)?:.*\bdeprecated_member_use(?:_from_same_package)?\b',
  caseSensitive: false,
);

final RegExp _dartToken = RegExp(
  r'//[^\r\n]*|/\*|'
  r"""r(?<rawQuote>'{3}|"{3}|'|")(?<raw>[\s\S]*?)\k<rawQuote>|"""
  r"""(?<quote>'{3}|"{3}|'|")(?<literal>(?:\\[\s\S]|(?!\k<quote>)[^\\])*)\k<quote>|"""
  r'[\w$]+|\S',
);
final RegExp _blockCommentDelimiter = RegExp(r'/\*|\*/');

Iterable<RegExpMatch> _dartTokens(String source) sync* {
  int offset = 0;
  scan:
  while (offset < source.length) {
    for (final RegExpMatch token in _dartToken.allMatches(source, offset)) {
      if (token[0] == '/*') {
        int depth = 1;
        for (final RegExpMatch delimiter
            in _blockCommentDelimiter.allMatches(source, token.end)) {
          depth += delimiter[0] == '/*' ? 1 : -1;
          if (depth == 0) {
            offset = delimiter.end;
            continue scan;
          }
        }
        return;
      }
      yield token;
    }
    return;
  }
}

final RegExp _stringEscape = RegExp(
    r'\\(?:u\{([0-9a-fA-F]{1,6})\}|u([0-9a-fA-F]{4})|x([0-9a-fA-F]{2})|(.))');

String _unescape(String value) =>
    value.replaceAllMapped(_stringEscape, (Match match) {
      final String? hex = match[1] ?? match[2] ?? match[3];
      if (hex != null) return String.fromCharCode(int.parse(hex, radix: 16));
      return switch (match[4]!) {
        'n' => '\n',
        'r' => '\r',
        't' => '\t',
        'b' => '\b',
        'f' => '\f',
        'v' => '\v',
        final String char => char,
      };
    });

Iterable<({String value, int offset})> _directiveUris(
  String source, {
  bool exportsOnly = false,
}) sync* {
  final tokens = _dartTokens(source)
      .where((token) => !token[0]!.startsWith('//'))
      .iterator;
  while (tokens.moveNext()) {
    final String keyword = tokens.current[0]!;
    if (keyword != 'export' && (exportsOnly || keyword != 'import')) continue;
    if (!tokens.moveNext()) return;
    if (tokens.current.namedGroup('raw') == null &&
        tokens.current.namedGroup('literal') == null) {
      continue;
    }

    // A condition can compare a configuration value with a string. Only the
    // string outside the parentheses names the alternative library.
    bool inCondition = false;
    final StringBuffer uri = StringBuffer();
    int? uriOffset;
    do {
      final RegExpMatch token = tokens.current;
      final String? raw = token.namedGroup('raw');
      final String? literal = token.namedGroup('literal');
      if (!inCondition && (raw != null || literal != null)) {
        // Dart also permits one URI to be split into adjacent literals.
        uriOffset ??= token.start;
        uri.write(raw ?? _unescape(literal!));
        continue;
      }
      if (uriOffset != null) {
        yield (value: uri.toString(), offset: uriOffset);
        uri.clear();
        uriOffset = null;
      }
      if (token[0] == ';') break;
      if (token[0] == '(') inCondition = true;
      if (token[0] == ')') inCondition = false;
    } while (tokens.moveNext());
  }
}

Map<String, Uri> _packageLibraries() {
  final File config = File('.dart_tool/package_config.json').absolute;
  final Map<String, dynamic> json =
      jsonDecode(config.readAsStringSync()) as Map<String, dynamic>;
  final packages =
      (json['packages'] as List<dynamic>).cast<Map<String, dynamic>>();
  return <String, Uri>{
    for (final package in packages)
      package['name'] as String:
          Directory.fromUri(config.uri.resolve(package['rootUri'] as String))
              .uri
              .resolve(package['packageUri'] as String? ?? ''),
  };
}

String? _readLibrary(Uri uri, Map<String, Uri> packageLibraries) {
  final Uri? path = switch (uri.scheme) {
    'package' when uri.path.contains('/') =>
      packageLibraries[uri.pathSegments.first]
          ?.resolve(uri.path.substring(uri.path.indexOf('/') + 1)),
    'file' => uri,
    _ => null,
  };
  if (path == null || path.path.contains('/lib/core/rust/')) return null;
  final File file = File.fromUri(path);
  return file.existsSync() ? file.readAsStringSync() : null;
}

class _MaterialExports {
  _MaterialExports(this._readSource);

  final String? Function(Uri) _readSource;
  final Map<Uri, List<Uri>> _exports = <Uri, List<Uri>>{};
  final Map<Uri, bool> _results = <Uri, bool>{};

  bool containsMaterial(Uri entry) => _results.putIfAbsent(entry, () {
        final pending = <Uri>[entry];
        final visited = <Uri>{};
        while (pending.isNotEmpty) {
          final Uri uri = pending.removeLast();
          if (!visited.add(uri)) continue;
          if (uri.scheme == 'package' &&
              (_materialSdkPath.hasMatch(uri.path) ||
                  _bannedPackages.contains(uri.pathSegments.firstOrNull))) {
            return true;
          }
          pending.addAll(_exports.putIfAbsent(uri, () {
            final String? source = _readSource(uri);
            return <Uri>[
              if (source != null)
                for (final directive
                    in _directiveUris(source, exportsOnly: true))
                  uri.resolve(directive.value),
            ];
          }));
        }
        return false;
      });
}

const String _yamlQuoted = r"""(?:"(?:\\[\s\S]|[^"\\])*"|'(?:''|[^'])*')""";
const String _yamlWord = r'[a-zA-Z_][\w-]*';
final RegExp _yamlKey = RegExp(
  r'(?:^[ \t]*|[,{][ \t]*)(?:\?[ \t]+)?'
  '(?<key>$_yamlQuoted|$_yamlWord)'
  r'[ \t]*(?:#[^\r\n]*)?(?:\r?\n[ \t]*)?:|#[^\r\n]*|'
  '$_yamlQuoted',
  multiLine: true,
);
final RegExp _yamlScalar = RegExp(
  r'(?:\s|#[^\r\n]*)*'
  '($_yamlQuoted|$_yamlWord)'
  r'(?=[\s#,}\]]|$)',
);

String _yamlText(String token) {
  if (token.startsWith('"')) {
    return _unescape(token.substring(1, token.length - 1));
  }
  if (token.startsWith("'")) {
    return token.substring(1, token.length - 1).replaceAll("''", "'");
  }
  return token;
}

// Only the policy keys and scalar values are needed from the two YAML files.
Iterable<({String key, String? value, int offset})> _yamlEntries(
  String source,
) sync* {
  for (final RegExpMatch match in _yamlKey.allMatches(source)) {
    final String? key = match.namedGroup('key');
    if (key == null) continue;
    final String? value = _yamlScalar.matchAsPrefix(source, match.end)?[1];
    yield (
      key: _yamlText(key),
      value: value == null ? null : _yamlText(value),
      offset: match.start + match[0]!.indexOf(key),
    );
  }
}

String _offender(String path, String source, int offset) {
  final int line = '\n'.allMatches(source.substring(0, offset)).length + 1;
  final int start = offset == 0 ? 0 : source.lastIndexOf('\n', offset - 1) + 1;
  final int end = source.indexOf('\n', offset);
  final String text = source.substring(start, end < 0 ? source.length : end);
  return '$path:$line: ${text.trim()}';
}

Iterable<String> _materialImports(
  String path,
  String source,
  _MaterialExports material,
) sync* {
  final Uri file = File(path).absolute.uri;
  for (final directive in _directiveUris(source)) {
    if (material.containsMaterial(file.resolve(directive.value))) {
      yield _offender(path, source, directive.offset);
    }
  }
}

final Uri _designSystemRoot = Directory('lib/ui').absolute.uri;

bool _allowedInUi(Uri uri) => switch (uri.scheme) {
      'dart' => true,
      'package' => const <String>['flutter/', 'flutter_svg/', 'telepathy/ui/']
          .any(uri.path.startsWith),
      'file' => uri.path.startsWith(_designSystemRoot.path),
      _ => false,
    };

Iterable<String> _layeringViolations(String path, String source) sync* {
  final Uri file = File(path).absolute.uri;
  for (final directive in _directiveUris(source)) {
    if (!_allowedInUi(file.resolve(directive.value))) {
      yield _offender(path, source, directive.offset);
    }
  }
}

Iterable<String> _dartSuppressions(String path, String source) sync* {
  for (final RegExpMatch token in _dartTokens(source)) {
    if (_deprecationIgnore.hasMatch(token[0]!)) {
      yield _offender(path, source, token.start);
    }
  }
}

Iterable<String> _analyzerSuppressions(String source) sync* {
  for (final entry in _yamlEntries(source)) {
    if ((entry.key == 'deprecated_member_use' ||
            entry.key == 'deprecated_member_use_from_same_package') &&
        entry.value == 'ignore') {
      yield _offender('analysis_options.yaml', source, entry.offset);
    }
  }
}

Iterable<String> _pubspecViolations(String source) sync* {
  for (final entry in _yamlEntries(source)) {
    if (_bannedPackages.contains(entry.key) ||
        (entry.key == 'uses-material-design' &&
            entry.value?.toLowerCase() == 'true')) {
      yield _offender('pubspec.yaml', source, entry.offset);
    }
  }
}

Iterable<File> _dartFiles(String root) => Directory(root)
    .listSync(recursive: true)
    .whereType<File>()
    .where((File f) =>
        f.path.endsWith('.dart') &&
        !f.path.replaceAll(r'\', '/').contains('lib/core/rust/'));

Iterable<File> _appDartFiles() => <String>['lib', 'test'].expand(_dartFiles);

void main() {
  const String sourcePath = 'lib/ui/components/tp_calendar.dart';
  final directImports = _MaterialExports((_) => null);

  test('no file under lib/ or test/ imports Material or Cupertino', () {
    final Map<String, Uri> libraries = _packageLibraries();
    final material =
        _MaterialExports((Uri uri) => _readLibrary(uri, libraries));
    final List<String> offenders = <String>[
      for (final File file in _appDartFiles())
        ..._materialImports(file.path, file.readAsStringSync(), material),
    ];
    expect(offenders, isEmpty,
        reason: 'Build UI from package:telepathy/ui/ui.dart instead.');
  });

  test('no file suppresses deprecation warnings', () {
    final List<String> offenders = <String>[
      for (final File file in _appDartFiles())
        ..._dartSuppressions(file.path, file.readAsStringSync()),
      ..._analyzerSuppressions(
          File('analysis_options.yaml').readAsStringSync()),
    ];
    expect(offenders, isEmpty);
  });

  test('pubspec ships no Material fonts or Material-based packages', () {
    expect(
        _pubspecViolations(File('pubspec.yaml').readAsStringSync()), isEmpty);
  });

  test('the detector recognizes the imports it bans', () {
    for (final String source in <String>[
      "import 'package:flutter/material.dart';",
      'import "package:flutter/cupertino.dart" show CupertinoIcons;',
      "import 'package:material_ui/material_ui.dart';",
      "export 'package:cupertino_ui/cupertino_ui.dart';",
      "  import 'package:flutter/material.dart' hide Overlay;",
    ]) {
      expect(_materialImports(sourcePath, source, directImports), isNotEmpty,
          reason: source);
    }
    for (final String source in <String>[
      "import 'package:flutter/widgets.dart';",
      "import 'package:telepathy/ui/ui.dart';",
      '// Replaces package:flutter/material.dart widgets.',
      "/* import 'package:flutter/cupertino.dart'; */",
      "import 'local_theme.dart' if (example.flag == "
          "'package:flutter/material.dart') 'platform_theme.dart';",
    ]) {
      expect(_materialImports(sourcePath, source, directImports), isEmpty,
          reason: source);
    }
  });

  group('the detector recognizes bypasses in Dart directives', () {
    for (final (name, source) in [
      (
        'Material implementation paths',
        "import 'package:flutter/src/material/segmented_button.dart';",
      ),
      (
        'Cupertino implementation paths',
        "export 'package:flutter/src/cupertino/switch.dart';",
      ),
      (
        'comments before the URI',
        "import /* Prefer 'use_widgets.dart' */ 'package:flutter/material.dart';",
      ),
      (
        'conditional imports',
        "import 'local_theme.dart' if (dart.library.io) "
            "'package:flutter/material.dart';",
      ),
      (
        'conditional exports',
        "export 'widgets.dart' if (dart.library.html) 'web_widgets.dart' "
            "if (dart.library.io) 'package:flutter/cupertino.dart';",
      ),
      (
        'adjacent URI strings',
        "import 'package:flutter/' /* layout */ 'material.dart';",
      ),
    ]) {
      test(
          name,
          () => expect(
              _materialImports(sourcePath, source, directImports), isNotEmpty,
              reason: source));
    }
  });

  test('the detector follows the exports of an imported dependency', () {
    final libraries = <Uri, String>{
      Uri.parse('package:calendar_kit/widgets.dart'):
          "export 'src/picker.dart';",
      Uri.parse('package:calendar_kit/src/picker.dart'):
          "export '../widgets.dart';\n"
              "export 'picker_stub.dart' if (dart.library.io) "
              "'package:flutter/material.dart' show CalendarDatePicker;",
      Uri.parse('package:calendar_kit/widgets_only.dart'):
          "import 'package:flutter/material.dart';",
    };
    final material = _MaterialExports((Uri uri) => libraries[uri]);
    const String reexport = "import 'package:calendar_kit/widgets.dart';";
    expect(
      _materialImports(sourcePath, '// Calendar controls\n$reexport', material),
      <String>['$sourcePath:2: $reexport'],
    );
    expect(
      _materialImports(
        sourcePath,
        "import 'package:calendar_kit/widgets_only.dart';",
        material,
      ),
      isEmpty,
    );
  });

  group('the detector recognizes analyzer deprecation suppressions', () {
    for (final (name, source) in [
      (
        'block mapping',
        'analyzer:\n  errors:\n    deprecated_member_use: ignore\n',
      ),
      (
        'quoted flow mapping',
        'analyzer: { errors: { "deprecated_member_use": "ignore" } }\n',
      ),
    ]) {
      test(name, () {
        expect(_analyzerSuppressions(source), isNotEmpty, reason: source);
      });
    }
  });

  test('the detector recognizes Dart ignore comments and reports their lines',
      () {
    const String suppression = '/// ignore: DEPRECATED_MEMBER_USE';
    expect(
      _dartSuppressions(sourcePath, 'library calendar;\n$suppression\n'),
      <String>['$sourcePath:2: $suppression'],
    );
    expect(
      _dartSuppressions(sourcePath, "const comment = '$suppression';"),
      isEmpty,
    );
  });

  group('the detector recognizes alternate pubspec spellings', () {
    for (final (name, source) in [
      ('quoted dependency', "dependencies:\n  'cupertino_icons' : ^1.0.8\n"),
      ('spaced dependency', 'dependencies:\n  material_ui : any\n'),
      (
        'escaped dependency key',
        'dependencies:\n  "material\\u005fui": any\n',
      ),
      ('flow dependency', 'dependencies: { "flutter_colorpicker": any }\n'),
      ('Material fonts', 'flutter: { "uses-material-design" : TRUE }\n'),
    ]) {
      test(name,
          () => expect(_pubspecViolations(source), isNotEmpty, reason: source));
    }
  });

  test('lib/ui directives stay inside the design system', () {
    final List<String> offenders = <String>[
      for (final File file in _dartFiles('lib/ui'))
        ..._layeringViolations(file.path, file.readAsStringSync()),
    ];
    expect(offenders, isEmpty);
  });

  group('the detector recognizes imports that leave lib/ui', () {
    for (final (name, source, banned) in [
      (
        'app controller',
        "import 'package:telepathy/controllers/interface_controller.dart';",
        true,
      ),
      ('unapproved package', "import 'package:provider/provider.dart';", true),
      (
        'relative escape',
        "import '../../controllers/interface_controller.dart';",
        true,
      ),
      (
        'conditional export',
        "export 'platform_stub.dart' if (dart.library.io) "
            "'package:telepathy/controllers/interface_controller.dart';",
        true,
      ),
      ('Dart library', "import 'dart:math';", false),
      ('Flutter library', "import 'package:flutter/widgets.dart';", false),
      ('SVG library', "import 'package:flutter_svg/flutter_svg.dart';", false),
      (
        'design system package URI',
        "import 'package:telepathy/ui/ui.dart';",
        false
      ),
      ('local theme', "export '../theme/tp_colors.dart';", false),
    ]) {
      test(name, () {
        expect(_layeringViolations(sourcePath, source).isNotEmpty, banned,
            reason: source);
      });
    }
  });
}
