// A scripted Rust bridge for widget tests: the widgets and controllers under
// test are the production ones, and only the `Telepathy` and `SoundPlayer`
// boundaries are faked. Each call that reaches the backend is recorded.

import 'dart:async';
import 'dart:convert';

import 'package:flutter/services.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:provider/single_child_widget.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:telepathy/controllers/audio_settings_controller.dart';
import 'package:telepathy/controllers/profiles_controller.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/lib.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/rust/types.dart';

import 'fake_contact.dart';

class RecordingSoundHandle implements FlutterSoundHandle {
  int cancelCalls = 0;

  @override
  void cancel() {
    cancelCalls += 1;
  }

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;
}

class RecordingSoundPlayer implements SoundPlayer {
  RecordingSoundPlayer(this._handle);

  final RecordingSoundHandle _handle;
  int playCalls = 0;

  @override
  ArcHost host() => throw UnimplementedError();

  @override
  Future<FlutterSoundHandle> play({required List<int> bytes}) async {
    playCalls += 1;
    return _handle;
  }

  @override
  Future<void> updateOutputDevice({String? deviceId}) async {}

  @override
  void updateOutputVolume({required double volume}) {}

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;
}

class FakeStartOperation implements StartOperation {
  bool cancelled = false;

  @override
  void cancel() {
    cancelled = true;
  }

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;
}

/// The backend surface the audited widgets use. Each call is recorded so a
/// test can assert what reached the backend; the start/restart entry points
/// can be scripted to fail with the backend's own error text.
class ScriptedTelepathy implements Telepathy {
  Completer<void>? startSessionResponse;
  DartError? startSessionError;
  int startSessionCalls = 0;

  ManagerRestartError? restartManagerError;
  int restartManagerCalls = 0;

  /// Contacts passed to `stopSession`, in order.
  final List<String> stoppedSessions = <String>[];

  /// Mute values pushed through `setMuted`, in order.
  final List<bool> mutedValues = <bool>[];

  /// Deafen values pushed through `setDeafened`, in order.
  final List<bool> deafenedValues = <bool>[];

  @override
  Future<void> startSession({required Contact contact}) async {
    startSessionCalls += 1;
    final Completer<void>? response = startSessionResponse;
    if (response != null) {
      await response.future;
    }
    final DartError? error = startSessionError;
    if (error != null) {
      throw error;
    }
  }

  @override
  Future<void> stopSession({required Contact contact}) async {
    stoppedSessions.add(contact.peerId());
  }

  @override
  Future<void> restartManager() async {
    restartManagerCalls += 1;
    final ManagerRestartError? error = restartManagerError;
    if (error != null) {
      throw error;
    }
  }

  @override
  void setMuted({required bool muted}) => mutedValues.add(muted);

  @override
  void setDeafened({required bool deafened}) => deafenedValues.add(deafened);

  @override
  StartOperation newStartOperation() => FakeStartOperation();

  @override
  Future<void> endCall({int? callId}) async {}

  @override
  Future<(List<AudioDevice>, List<AudioDevice>)> listDevices() async =>
      (<AudioDevice>[], <AudioDevice>[]);

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;

  @override
  Object? noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

/// Resolves `.svg` requests to a minimal well-formed SVG. Sound and other
/// assets resolve through [loadOther].
class SvgAwareAssetBundle extends CachingAssetBundle {
  SvgAwareAssetBundle(this.loadOther);

  final Future<ByteData?> Function(String key) loadOther;

  @override
  Future<ByteData> load(String key) async {
    if (key.endsWith('.svg')) {
      const String minimalSvg = '<svg viewBox="0 0 10 10"></svg>';
      final Uint8List bytes = Uint8List.fromList(utf8.encode(minimalSvg));
      return bytes.buffer.asByteData();
    }
    return await loadOther(key) ?? ByteData(0);
  }
}

/// Serves `rootBundle` loads (`readSeaBytes`) from [load], keyed by asset
/// path. A gated return value lets a test hold a sound asset open.
void stubRootBundle(Future<ByteData?> Function(String key) load) {
  TestWidgetsFlutterBinding.ensureInitialized()
      .defaultBinaryMessenger
      .setMockMessageHandler('flutter/assets', (ByteData? message) async {
    final String key = utf8.decode(message!.buffer.asUint8List());
    return load(key);
  });
}

Future<ByteData?> emptyAsset(String key) async => ByteData(0);

/// Seeds a one-profile controller whose contacts are [FakeContact]s keyed by
/// peer id, so `addContact` needs no Rust bridge.
Future<ProfilesController> seededProfilesController() async {
  const String profileId = 'scripted-backend-profile';
  const FlutterSecureStorage storage = FlutterSecureStorage();
  final SharedPreferencesAsync options = SharedPreferencesAsync();

  await storage.write(
    key: '$profileId-keypair',
    value: base64Encode(List<int>.generate(32, (int index) => index)),
  );
  await storage.write(key: '$profileId-peerId', value: 'audit-self-peer-id');
  await storage.write(key: '$profileId-nickname', value: 'Audit User');
  await storage.write(key: '$profileId-contacts', value: '{}');
  await storage.write(key: '$profileId-rooms', value: '{}');
  await options.setStringList('profilesV2', const <String>[profileId]);
  await options.setString('activeProfile', profileId);

  final ProfilesController controller = ProfilesController(
    storage: storage,
    options: options,
    roomHasher: ({required List<String> peers}) => peers.join('|'),
    contactFactory: ({required nickname, required peerId}) =>
        FakeContact(id: peerId, contactNickname: nickname),
    peerIdValidator: (String peerId) => peerId.trim().isNotEmpty,
    peerIdDeriver: ({required key}) => 'audit-self-peer-id',
  );
  await controller.init(const <String>[]);
  addTearDown(controller.dispose);
  return controller;
}

List<SingleChildWidget> backendProviders({
  required StateController state,
  required ProfilesController profiles,
  required Telepathy telepathy,
  required SoundPlayer player,
  AudioSettingsController? audio,
}) {
  return <SingleChildWidget>[
    ChangeNotifierProvider<StateController>.value(value: state),
    ChangeNotifierProvider<ProfilesController>.value(value: profiles),
    Provider<Telepathy>.value(value: telepathy),
    Provider<SoundPlayer>.value(value: player),
    if (audio != null)
      ChangeNotifierProvider<AudioSettingsController>.value(value: audio),
  ];
}

Future<void> pumpFrames(WidgetTester tester) async {
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 16));
}
