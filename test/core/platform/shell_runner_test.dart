@TestOn('linux || mac-os')
library;

import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/platform/shell_runner.dart';

void main() {
  late Directory folder;

  setUp(() {
    folder = Directory.systemTemp.createTempSync('tp-shell');
    addTearDown(() => folder.deleteSync(recursive: true));
  });

  List<String> created() => <String>[
        for (final FileSystemEntity entry in folder.listSync())
          entry.path.substring(folder.path.length + 1),
      ];

  test('a file name from a peer is one argument, whatever it holds', () async {
    const String name =
        'Zoë & co; touch injected \$(touch injected) | "x" \'y\'';

    await TelepathyShellRunner()
        .runArguments('touch', <String>['${folder.path}/$name']);

    expect(created(), <String>[name]);
  });

  test('a command line is split into its arguments', () async {
    await TelepathyShellRunner()
        .run('touch "${folder.path}/one" "${folder.path}/two words"');

    expect(created(), unorderedEquals(<String>['one', 'two words']));
  });

  test('a command that fails or is missing is an error', () async {
    final TelepathyShellRunner shell = TelepathyShellRunner();
    final String missing = '${folder.path}/missing';

    await expectLater(
        shell.runArguments('ls', <String>[missing]), throwsA(anything));
    await expectLater(shell.runArguments('no-such-program-here', <String>[]),
        throwsA(anything));
    await expectLater(shell.run('ls "$missing"'), throwsA(anything));
  });
}
