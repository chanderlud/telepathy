import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/frb_generated.dart';
import 'package:telepathy/core/rust/overlay.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/rust/types.dart';

import '../support/native_rust_lib.dart';

/// The backend delivers every observation from one task, so a Dart callback
/// that throws must cost only the observation it was called for.
void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUpAll(initNativeRustLib);
  tearDownAll(RustLib.dispose);

  test('observations after a throwing callback still arrive, in order',
      () async {
    final List<ManagerState> received = <ManagerState>[];
    final FlutterCallbacks callbacks = FlutterCallbacks(
      acceptCall: (_) => false,
      getContact: (_) => null,
      callState: (_) {},
      sessionStatus: (_) {},
      getContacts: (_) => <Contact>[],
      statistics: (_) {},
      messageReceived: (_) {},
      managerActive: (ManagerState state) {
        received.add(state);
        if (state == ManagerState.starting) {
          throw StateError('the page is gone');
        }
      },
      videoLifecycle: (_) {},
    );

    // Everything stays on loopback. The relay does not exist, so the manager
    // never gets past starting its endpoint.
    final Telepathy telepathy = Telepathy(
      host: SoundPlayer(outputVolume: 0).host(),
      networkConfig: NetworkConfig(
        listenPort: 0,
        bindAddresses: const <String>['127.0.0.1'],
        relays: const <String>['https://127.0.0.1:1'],
        pkarrRelay: 'https://127.0.0.1:1',
      ),
      screenshareConfig: await ScreenshareConfig.default_(),
      overlay: await Overlay.default_(),
      codecConfig: CodecConfig(enabled: false, vbr: false, residualBits: 4),
      callbacks: callbacks,
    );
    await telepathy
        .setIdentity(key: List<int>.filled(32, 7), contacts: <Contact>[]);
    await telepathy.startManager();
    await _waitForCount(received, 1);

    // A new identity stops the manager and starts it again.
    await telepathy
        .setIdentity(key: List<int>.filled(32, 8), contacts: <Contact>[]);
    await _waitForCount(received, 3);
    await telepathy.shutdown();
    await _waitForCount(received, 4);

    expect(received, <ManagerState>[
      ManagerState.starting,
      ManagerState.stopped,
      ManagerState.starting,
      ManagerState.stopped,
    ]);
  });
}

Future<void> _waitForCount(List<ManagerState> received, int count) async {
  final Stopwatch stopwatch = Stopwatch()..start();
  while (received.length < count) {
    if (stopwatch.elapsed > const Duration(seconds: 15)) {
      fail('expected $count manager states, Dart received $received');
    }
    await Future<void>.delayed(const Duration(milliseconds: 20));
  }
}
