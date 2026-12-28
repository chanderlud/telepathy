import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/flutter/logging.dart';
import 'package:telepathy/core/rust/frb_generated.dart';
import 'package:telepathy/core/rust/overlay.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/rust/types.dart';

import '../support/native_rust_lib.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUpAll(initNativeRustLib);
  tearDownAll(RustLib.dispose);

  test('the console gets each record of the backend as one line', () async {
    // The trace files go into the working directory.
    final Directory previous = Directory.current;
    final Directory scratch = await Directory.systemTemp.createTemp(
      'telepathy-log-stream',
    );
    Directory.current = scratch;
    addTearDown(() async {
      Directory.current = previous;
      await scratch.delete(recursive: true);
    });
    rustSetUp();
    final List<String> lines = <String>[];
    createLogStream().listen(lines.add);

    logFrontend(level: FrontendLogLevel.error, message: 'shown already');
    for (int count = 0; count < 2; count++) {
      await _startWithUnreadableSettings();
    }

    final Stopwatch stopwatch = Stopwatch()..start();
    while (lines.where(_isReplaced).length < 2) {
      if (stopwatch.elapsed > const Duration(seconds: 15)) {
        fail('the records did not arrive, Dart received $lines');
      }
      await Future<void>.delayed(const Duration(milliseconds: 20));
    }
    expect(lines.where(_isReplaced), hasLength(2));
    expect(lines.where((String line) => line.contains('\n')), isEmpty);
    expect(
      lines.where((String line) => line.contains('shown already')),
      isEmpty,
      reason: 'the frontend shows its own records itself',
    );
  });
}

bool _isReplaced(String line) =>
    line.contains('WARN') &&
    line.contains('network_settings_replaced_by_defaults');

/// Makes the backend log one warning.
Future<void> _startWithUnreadableSettings() async {
  final Telepathy telepathy = Telepathy(
    host: SoundPlayer(outputVolume: 0).host(),
    networkSettings: const NetworkSettings(
      listenPort: 0,
      bindAddresses: <String>['localhost'],
    ),
    screenshareConfig: await ScreenshareConfig.default_(),
    overlay: await Overlay.default_(),
    codecConfig: const CodecConfig(
      enabled: false,
      vbr: false,
      residualBits: 4,
      vbrEffort: 0,
    ),
    onEvent: (CoreEvent _) async {},
  );
  await telepathy.shutdown();
}
