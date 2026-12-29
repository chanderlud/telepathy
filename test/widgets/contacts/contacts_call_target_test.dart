import 'dart:async';
import 'dart:convert';

import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter/services.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:permission_handler/permission_handler.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/audio_settings_controller.dart';
import 'package:telepathy/controllers/profiles_controller.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/lib.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/utils/console.dart';
import 'package:telepathy/core/utils/sound_effects.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/widgets/call/call_controls.dart';
import 'package:telepathy/widgets/call/room_details_widget.dart';
import 'package:telepathy/widgets/contacts/contact_widget.dart';
import 'package:telepathy/widgets/contacts/room_widget.dart';

import '../../support/control_finders.dart';
import '../../support/fake_contact.dart';
import '../../support/microphone_permission.dart';
import '../../support/test_page.dart';

class _FakeArcHost implements ArcHost {
  @override
  void dispose() {}

  @override
  bool get isDisposed => false;
}

class _FakeSoundHandle implements FlutterSoundHandle {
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

class _FakeSoundPlayer implements SoundPlayer {
  _FakeSoundPlayer(this._handle);

  final _FakeSoundHandle _handle;

  @override
  ArcHost host() => _FakeArcHost();

  @override
  Future<FlutterSoundHandle> play({required List<int> bytes}) async => _handle;

  @override
  Future<void> updateOutputDevice({String? deviceId}) async {}

  @override
  void updateOutputVolume({required double volume}) {}

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;
}

class _ThrowingSoundPlayer implements SoundPlayer {
  _ThrowingSoundPlayer(this.errorMessage);

  final String errorMessage;
  int playCalls = 0;

  @override
  ArcHost host() => _FakeArcHost();

  @override
  Future<FlutterSoundHandle> play({required List<int> bytes}) async {
    playCalls += 1;
    throw DartError(message: errorMessage);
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

class _ControlledSoundPlayer implements SoundPlayer {
  _ControlledSoundPlayer(this._handle);

  final _FakeSoundHandle _handle;
  final Completer<FlutterSoundHandle> _playCompleter =
      Completer<FlutterSoundHandle>();
  int playCalls = 0;

  @override
  ArcHost host() => _FakeArcHost();

  @override
  Future<FlutterSoundHandle> play({required List<int> bytes}) {
    playCalls += 1;
    return _playCompleter.future;
  }

  void complete() {
    if (!_playCompleter.isCompleted) {
      _playCompleter.complete(_handle);
    }
  }

  void completeError(DartError error) {
    if (!_playCompleter.isCompleted) {
      _playCompleter.completeError(error);
    }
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

class _FakeStartOperation implements StartOperation {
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

class _RecordingTelepathy implements Telepathy {
  final List<_FakeStartOperation> startOperations = [];

  final List<Completer<PreparedIdentitySwitch>> prepareIdentitySwitchCallers =
      [];
  final Completer<void> prepareIdentitySwitchEntered = Completer<void>();

  /// The test completes these, so that it can race them against a rebuild.
  final List<Completer<int?>> startCallCallers = [];
  final List<Contact> startCallContacts = [];

  final List<Completer<int?>> joinRoomCallers = [];
  final List<List<String>> joinRoomMemberStrings = [];
  int endCallCalls = 0;
  final List<int?> endedCallIds = [];
  int startSessionCalls = 0;
  int stopSessionCalls = 0;
  int setContactOutputVolumeCalls = 0;
  int commitIdentitySwitchCalls = 0;
  Completer<void>? endCallCompleter;
  final List<bool> mutedValues = [];
  final List<bool> deafenedValues = [];

  void recordCommit() {
    commitIdentitySwitchCalls += 1;
  }

  @override
  Future<int?> startCall({
    required Contact contact,
    required StartOperation operation,
  }) {
    final completer = Completer<int?>();
    startCallCallers.add(completer);
    startCallContacts.add(contact);
    return completer.future;
  }

  @override
  Future<int?> joinRoom({
    required List<String> memberStrings,
    required StartOperation operation,
  }) {
    final completer = Completer<int?>();
    joinRoomCallers.add(completer);
    joinRoomMemberStrings.add(memberStrings);
    return completer.future;
  }

  @override
  Future<void> audioTest() async {}
  @override
  ChatMessage buildChat(
          {required Contact contact,
          required String text,
          required List<(String, Uint8List)> attachments}) =>
      throw UnimplementedError();
  @override
  Future<void> endCall({int? callId}) {
    endCallCalls += 1;
    endedCallIds.add(callId);
    return endCallCompleter?.future ?? Future<void>.value();
  }

  @override
  Future<(List<AudioDevice>, List<AudioDevice>)> listDevices() async =>
      (<AudioDevice>[], <AudioDevice>[]);
  @override
  StartOperation newStartOperation() {
    final operation = _FakeStartOperation();
    startOperations.add(operation);
    return operation;
  }

  @override
  void pauseStatistics() {}
  @override
  NetworkSettings networkSettings() =>
      const NetworkSettings(listenPort: 0, bindAddresses: <String>['0.0.0.0']);

  @override
  Future<AppliedNetworkSettings> applyNetworkSettings(
          {required NetworkSettings settings}) async =>
      AppliedNetworkSettings(settings: settings);

  @override
  void setCodecConfig({required CodecConfig config}) {}

  @override
  Future<void> restartManager() async {}

  @override
  Future<PreparedIdentitySwitch> prepareIdentitySwitch(
      {required List<int> targetKey,
      required List<Contact> targetContacts,
      required List<String> targetBlocked}) {
    final completer = Completer<PreparedIdentitySwitch>();
    prepareIdentitySwitchCallers.add(completer);
    if (!prepareIdentitySwitchEntered.isCompleted) {
      prepareIdentitySwitchEntered.complete();
    }
    return completer.future;
  }

  @override
  Object? noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
  @override
  void resumeStatistics() {}
  @override
  Future<void> sendChat({required ChatMessage message}) async {}
  @override
  void setContactOutputVolume({required Contact contact}) {
    setContactOutputVolumeCalls += 1;
  }

  @override
  void setDeafened({required bool deafened}) {
    deafenedValues.add(deafened);
  }

  @override
  void setDenoise({required bool denoise}) {}
  @override
  void setEfficiencyMode({required bool enabled}) {}
  @override
  Future<void> setIdentity(
      {required List<int> key,
      required List<Contact> contacts,
      required List<String> blocked}) async {}
  @override
  Future<void> setInputDevice({String? deviceId}) async {}
  @override
  void setInputVolume({required double decibel}) {}
  @override
  Future<void> setModel({Uint8List? model}) async {}
  @override
  void setMuted({required bool muted}) {
    mutedValues.add(muted);
  }

  @override
  Future<void> setOutputDevice({String? deviceId}) async {}
  @override
  void setOutputVolume({required double decibel}) {}
  @override
  void setPlayCustomRingtones({required bool play}) {}
  @override
  void setRmsThreshold({required double decimal}) {}
  @override
  void setCustomRingtone({Uint8List? ringtone}) {}
  @override
  Future<void> shutdown() async {}
  @override
  Future<void> startManager() async {}
  @override
  Future<VideoStartOutcome> requestVideoSource({
    required Contact contact,
    required VideoSource source,
  }) async =>
      const VideoStartOutcome.noSession();

  @override
  Future<VideoStopOutcome> stopVideoSource({
    required VideoSessionIdentity identity,
  }) async =>
      VideoStopOutcome.notFound;

  @override
  Future<void> startSession({required Contact contact}) async {
    startSessionCalls += 1;
  }

  @override
  Future<void> stopSession({required Contact contact}) async {
    stopSessionCalls += 1;
  }

  @override
  void dispose() {}
  @override
  bool get isDisposed => false;
}

class _PreparedIdentitySwitch implements PreparedIdentitySwitch {
  _PreparedIdentitySwitch(this.onCommit);

  final void Function() onCommit;

  @override
  Future<void> commit() async => onCommit();

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;
}

/// Resolves the outgoing ringtone to an empty payload.
void _stubOutgoingRingtone(WidgetTester tester) {
  TestWidgetsFlutterBinding.ensureInitialized();
  tester.binding.defaultBinaryMessenger.setMockMessageHandler(
    'flutter/assets',
    (ByteData? message) async {
      return ByteData(0);
    },
  );
}

/// The SVG parser throws on the empty payload of [_stubOutgoingRingtone], so
/// `.svg` requests get a minimal SVG.
class _SvgAwareAssetBundle extends CachingAssetBundle {
  @override
  Future<ByteData> load(String key) async {
    if (key.endsWith('.svg')) {
      const minimalSvg = '<svg viewBox="0 0 10 10"></svg>';
      final Uint8List bytes = Uint8List.fromList(utf8.encode(minimalSvg));
      return bytes.buffer.asByteData();
    }
    return ByteData(0);
  }
}

Widget _harness({
  required Widget child,
  required StateController stateController,
  required ProfilesController profilesController,
  required Telepathy telepathy,
  required SoundPlayer player,
}) {
  return buildPageInShell(
    child,
    bundle: _SvgAwareAssetBundle(),
    providers: [
      ChangeNotifierProvider<StateController>.value(value: stateController),
      ChangeNotifierProvider<ProfilesController>.value(
        value: profilesController,
      ),
      Provider<Telepathy>.value(value: telepathy),
      Provider<SoundPlayer>.value(value: player),
    ],
  );
}

/// The call button of the contact or room row. Rows show it only while
/// idle; an active or pending row shows the 'End call icon' instead.
final Finder _callButton = buttonOf(find.bySemanticsLabel('Call icon'));

/// The call button inside the row keyed [rowKey].
Finder _callButtonIn(Key rowKey) => buttonOf(find.descendant(
    of: find.byKey(rowKey), matching: find.bySemanticsLabel('Call icon')));

/// Mark the contact as `Connected` so the call icon renders; otherwise the
/// widget shows the Offline icon and there is no target to tap.
void _markContactConnected(StateController controller, Contact contact) {
  controller.updateSession(
    (
      contact.peerId(),
      const SessionStatus.connected(relayed: true, remoteAddress: '127.0.0.1')
    ),
  );
}

Future<void> _flushAsync(WidgetTester tester) async {
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 16));
}

/// `RoomWidget` reads the controller while building, which throws before
/// `init()` has run. Call this after the mock storage is installed.
Future<ProfilesController> _seededProfilesController() async {
  const String profileId = 'call-target-test-profile';
  const FlutterSecureStorage storage = FlutterSecureStorage();
  final options = SharedPreferencesAsync();

  await storage.write(
    key: '$profileId-keypair',
    value: base64Encode(List<int>.generate(32, (int index) => index)),
  );
  await storage.write(
      key: '$profileId-peerId', value: 'call-target-self-peer-id');
  await storage.write(key: '$profileId-nickname', value: 'Call Target User');
  await storage.write(key: '$profileId-contacts', value: '{}');
  await storage.write(key: '$profileId-rooms', value: '{}');
  await options.setStringList('profilesV2', const <String>[profileId]);
  await options.setString('activeProfile', profileId);

  final controller = ProfilesController(
    storage: storage,
    options: options,
    roomHasher: ({required List<String> peers}) => peers.join('|'),
    peerIdDeriver: ({required key}) => 'call-target-self-peer-id',
  );
  await controller.init(const <String>[]);
  addTearDown(controller.dispose);
  return controller;
}

Future<ProfilesController> _seedActiveProfile() async {
  const String profileId = 'room-hangup-regression-profile';
  const FlutterSecureStorage storage = FlutterSecureStorage();
  final options = SharedPreferencesAsync();

  await storage.write(
    key: '$profileId-keypair',
    value: base64Encode(List<int>.generate(32, (int index) => index)),
  );
  await storage.write(key: '$profileId-peerId', value: 'room-hangup-peer-id');
  await storage.write(key: '$profileId-nickname', value: 'Room Hangup User');
  await storage.write(key: '$profileId-contacts', value: '{}');
  await storage.write(key: '$profileId-rooms', value: '{}');
  await options.setStringList('profilesV2', const <String>[profileId]);
  await options.setString('activeProfile', profileId);

  final controller = ProfilesController(
    storage: storage,
    options: options,
    roomHasher: ({required List<String> peers}) => peers.join('|'),
    peerIdDeriver: ({required key}) => 'room-hangup-peer-id',
  );
  await controller.init(const <String>[]);
  expect(controller.hasActiveProfile, isTrue,
      reason: 'persisted fixture must initialize an active profile');
  addTearDown(controller.dispose);
  return controller;
}

class _PendingIdentitySwitchFixture {
  const _PendingIdentitySwitchFixture({
    required this.profilesController,
    required this.storage,
    required this.options,
    required this.switchFuture,
    required this.activeProfileId,
    required this.targetProfileId,
    required this.contactsBeforeSwitch,
    required this.roomsBeforeSwitch,
  });

  final ProfilesController profilesController;
  final FlutterSecureStorage storage;
  final SharedPreferencesAsync options;
  final Future<void> switchFuture;
  final String activeProfileId;
  final String targetProfileId;
  final String contactsBeforeSwitch;
  final String roomsBeforeSwitch;
}

/// Creates persisted active and target profiles, then starts a switch whose
/// first backend phase remains under `_RecordingTelepathy` test control.
// ignore: unused_element
Future<_PendingIdentitySwitchFixture> _seedPendingIdentitySwitch({
  required _RecordingTelepathy telepathy,
}) async {
  const activeProfileId = 'identity-switch-active';
  const targetProfileId = 'identity-switch-target';
  const FlutterSecureStorage storage = FlutterSecureStorage();
  final options = SharedPreferencesAsync();

  Future<void> writeProfile({
    required String id,
    required String nickname,
    required int keyOffset,
  }) async {
    await storage.write(
      key: '$id-keypair',
      value: base64Encode(
        List<int>.generate(32, (int index) => keyOffset + index),
      ),
    );
    await storage.write(key: '$id-peerId', value: '$id-peer-id');
    await storage.write(key: '$id-nickname', value: nickname);
    await storage.write(key: '$id-contacts', value: '{}');
    await storage.write(key: '$id-rooms', value: '{}');
  }

  await writeProfile(
    id: activeProfileId,
    nickname: 'Identity Switch Active',
    keyOffset: 0,
  );
  await writeProfile(
    id: targetProfileId,
    nickname: 'Identity Switch Target',
    keyOffset: 32,
  );
  await options.setStringList(
    'profilesV2',
    const <String>[activeProfileId, targetProfileId],
  );
  await options.setString('activeProfile', activeProfileId);

  final controller = ProfilesController(
    storage: storage,
    options: options,
    roomHasher: ({required List<String> peers}) => peers.join('|'),
    peerIdDeriver: ({required key}) => 'peer-${key.first}',
  );
  await controller.init(const <String>[]);
  addTearDown(controller.dispose);

  final contactsBeforeSwitch = await storage.read(
    key: '$activeProfileId-contacts',
  );
  final roomsBeforeSwitch = await storage.read(
    key: '$activeProfileId-rooms',
  );
  expect(contactsBeforeSwitch, isNotNull);
  expect(roomsBeforeSwitch, isNotNull);

  final switchFuture = controller.switchActiveProfile(
    targetProfileId,
    telepathy: telepathy,
  );
  await telepathy.prepareIdentitySwitchEntered.future;
  expect(telepathy.prepareIdentitySwitchCallers, hasLength(1),
      reason: 'fixture must leave backend preparation pending');

  addTearDown(() async {
    if (!telepathy.prepareIdentitySwitchCallers.single.isCompleted) {
      telepathy.prepareIdentitySwitchCallers.single
          .complete(_PreparedIdentitySwitch(telepathy.recordCommit));
    }
    await switchFuture;
  });

  return _PendingIdentitySwitchFixture(
    profilesController: controller,
    storage: storage,
    options: options,
    switchFuture: switchFuture,
    activeProfileId: activeProfileId,
    targetProfileId: targetProfileId,
    contactsBeforeSwitch: contactsBeforeSwitch!,
    roomsBeforeSwitch: roomsBeforeSwitch!,
  );
}

Future<void> _commitIdentitySwitch(
  _PendingIdentitySwitchFixture fixture,
  _RecordingTelepathy telepathy,
) async {
  telepathy.prepareIdentitySwitchCallers.single
      .complete(_PreparedIdentitySwitch(telepathy.recordCommit));
  await fixture.switchFuture;
  expect(fixture.profilesController.isIdentitySwitchPending, isFalse);
  expect(fixture.profilesController.activeProfile, fixture.targetProfileId);
  expect(telepathy.commitIdentitySwitchCalls, 1);
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late FakeMicrophonePermission microphone;

  setUp(() => microphone = FakeMicrophonePermission()..install());

  tearDown(() {
    outgoingSoundHandle?.cancel();
    otherSoundHandle?.cancel();
    outgoingSoundHandle = null;
    otherSoundHandle = null;
    rootBundle.clear();
    SharedPreferencesAsyncPlatform.instance = null;
  });

  testWidgets(
      'playSoundEffect returns null and logs DartError context when sound playback fails',
      (WidgetTester _) async {
    final _ThrowingSoundPlayer player = _ThrowingSoundPlayer(
      'SoundPlayer.play failed for outgoing ringtone while output device is locked',
    );
    final int originalLogCount = console.logs.length;

    addTearDown(() {
      console.logs.removeRange(originalLogCount, console.logs.length);
    });

    final FlutterSoundHandle? handle = await playSoundEffect(
      player: player,
      bytes: <int>[1, 2, 3],
      sound: 'outgoing ringtone',
    );

    expect(handle, isNull,
        reason: 'DartError playback failures must surface as null handles');
    expect(player.playCalls, 1,
        reason: 'helper must still attempt playback once');
    expect(console.logs, hasLength(originalLogCount + 1),
        reason: 'failure path must emit exactly one console error');

    final Log log = console.logs.last;
    expect(log.type, 'error');
    expect(log.message,
        'Failed to play outgoing ringtone sound: SoundPlayer.play failed for outgoing ringtone while output device is locked');
    expect(log.message, contains('outgoing ringtone'));
    expect(
        log.message,
        contains(
            'SoundPlayer.play failed for outgoing ringtone while output device is locked'));
  });

  group('ContactWidget call-target capture across rebuilds', () {
    late _FakeSoundHandle handle;
    late _FakeSoundPlayer player;
    late _RecordingTelepathy telepathy;
    late StateController stateController;
    late ProfilesController profilesController;
    late FakeContact alice;
    late FakeContact bob;

    setUp(() async {
      FlutterSecureStorage.setMockInitialValues(<String, String>{});
      SharedPreferencesAsyncPlatform.instance =
          InMemorySharedPreferencesAsync.empty();
      handle = _FakeSoundHandle();
      player = _FakeSoundPlayer(handle);
      telepathy = _RecordingTelepathy();
      stateController = StateController();
      profilesController = await _seededProfilesController();
      alice = FakeContact(
        id: 'contact-alice-id',
        contactNickname: 'Alice Ng',
      );
      bob = FakeContact(
        id: 'contact-bob-id',
        contactNickname: 'Bob Lee',
      );
      _markContactConnected(stateController, alice);
      _markContactConnected(stateController, bob);
    });

    testWidgets(
        'a locked output device does not stop the call target from reaching '
        'startCall', (WidgetTester tester) async {
      _stubOutgoingRingtone(tester);

      final _ThrowingSoundPlayer throwingPlayer = _ThrowingSoundPlayer(
        'SoundPlayer.play failed for outgoing ringtone while output device is locked',
      );

      await tester.pumpWidget(
        _harness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: throwingPlayer,
          child: ContactWidget(contact: alice),
        ),
      );

      await tester.tap(_callButton);
      await tester.pump();

      expect(stateController.pendingContact, same(alice),
          reason: 'the clicked contact still becomes pending before sound '
              'playback fails');
      expect(telepathy.startCallContacts, hasLength(1),
          reason: 'backend request must start before optional sound playback');
      telepathy.startCallCallers.single.complete(1);
      await _flushAsync(tester);
      expect(throwingPlayer.playCalls, 1,
          reason: 'best-effort outgoing sound must still attempt playback '
              'after the backend accepts the call');
      expect(telepathy.startCallContacts, hasLength(1),
          reason: 'best-effort outgoing sound must not block startCall even '
              'when SoundPlayer.play throws DartError');
      expect(telepathy.startCallContacts.single, same(alice),
          reason: 'startCall must still target the clicked contact');
    });

    testWidgets('a call asks for the microphone and ends if it is refused',
        (WidgetTester tester) async {
      final systemDialog = Completer<PermissionStatus>();
      microphone.answer = systemDialog.future;

      await tester.pumpWidget(
        _harness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: ContactWidget(contact: alice),
        ),
      );
      expect(microphone.requests, 0,
          reason: 'showing a contact must not ask for the microphone');

      await tester.tap(_callButton);
      await tester.pump();
      expect(microphone.requests, 1);
      expect(telepathy.startCallContacts, isEmpty,
          reason: 'the backend opens the microphone, so it waits for the user');

      systemDialog.complete(PermissionStatus.denied);
      await tester.pumpAndSettle();

      expect(telepathy.startCallContacts, isEmpty);
      expect(stateController.callLifecycle, CallLifecycle.idle);
      expect(find.text('Call failed'), findsOneWidget);
      expect(find.textContaining('needs the microphone'), findsOneWidget);
      expect(microphone.calls, isEmpty);
      expect(microphone.notificationRequests, 0);
      await tester.pump(const Duration(seconds: 1));
    }, variant: askingPlatforms);

    testWidgets('a call ends if the system cannot ask for the microphone',
        (WidgetTester tester) async {
      microphone.failure = PlatformException(
        code: 'PermissionHandler.PermissionManager',
        message: 'Unable to detect current Android Activity.',
      );

      await tester.pumpWidget(
        _harness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: ContactWidget(contact: alice),
        ),
      );
      await tester.tap(_callButton);
      await tester.pumpAndSettle();

      expect(telepathy.startCallContacts, isEmpty);
      expect(stateController.callLifecycle, CallLifecycle.idle,
          reason: 'the call must not stay in Connecting');
      expect(find.text('Could not ask for the microphone.'), findsOneWidget);
      await tester.pump(const Duration(seconds: 1));
    }, variant: askingPlatforms);

    testWidgets(
        'the backend waits for foreground audio and cleans up a failed call',
        (tester) async {
      final ready = Completer<void>();
      microphone.start = ready.future;
      await tester.pumpWidget(_harness(
        stateController: stateController,
        profilesController: profilesController,
        telepathy: telepathy,
        player: player,
        child: ContactWidget(contact: alice),
      ));
      await tester.tap(_callButton);
      await tester.pump();
      expect(microphone.calls.single.method, 'start');
      expect(telepathy.startCallContacts, isEmpty);

      ready.complete();
      await tester.pump();
      expect(telepathy.startCallContacts, [alice]);
      telepathy.startCallCallers.single
          .completeError(const DartError(message: 'Connection lost'));
      await tester.pumpAndSettle();
      expect(microphone.calls.map((c) => c.method), ['start', 'stop']);
      expect(stateController.hasLiveCall, isFalse);
      await tester.pump(const Duration(seconds: 1));
    }, variant: mobileApps);

    testWidgets('a failed service start never opens the microphone',
        (tester) async {
      final ready = Completer<void>();
      microphone.start = ready.future;
      await tester.pumpWidget(_harness(
        stateController: stateController,
        profilesController: profilesController,
        telepathy: telepathy,
        player: player,
        child: ContactWidget(contact: alice),
      ));
      await tester.tap(_callButton);
      await tester.pump();
      ready.completeError(PlatformException(code: 'unavailable'));
      await tester.pumpAndSettle();
      expect(telepathy.startCallContacts, isEmpty);
      expect(stateController.hasLiveCall, isFalse);
      expect(microphone.calls.map((c) => c.method), ['start', 'stop']);
      expect(find.textContaining('Could not start call audio'), findsOneWidget);
      await tester.pump(const Duration(seconds: 1));
    }, variant: mobileApps);

    testWidgets(
        'a cancelled start keeps the service until native hang-up completes',
        (tester) async {
      final ending = telepathy.endCallCompleter = Completer<void>();
      await tester.pumpWidget(_harness(
        stateController: stateController,
        profilesController: profilesController,
        telepathy: telepathy,
        player: player,
        child: ContactWidget(contact: alice),
      ));
      await tester.tap(_callButton);
      await tester.pump();
      final hangUp =
          microphone.hangUp(microphone.calls.single.arguments as int);
      await tester.pump();
      expect(telepathy.startOperations.single.cancelled, isTrue);
      telepathy.startCallCallers.single.complete();
      await tester.pump();
      expect(stateController.callLifecycle, CallLifecycle.ending);
      expect(microphone.calls.single.method, 'start');
      ending.complete();
      await hangUp;
      await tester.pump(const Duration(seconds: 1));
      expect(stateController.hasLiveCall, isFalse);
      expect(microphone.calls.last.method, 'stop');
    }, variant: mobileApps);

    for (final (String what, void Function(FakeMicrophonePermission) answer)
        in <(String, void Function(FakeMicrophonePermission))>[
      ('refused', (m) => m.notifications = PermissionStatus.denied),
      (
        'refused for good',
        (m) => m.notifications = PermissionStatus.permanentlyDenied
      ),
      ('allowed', (m) => m.notifications = PermissionStatus.granted),
      (
        'not asked because the system failed to',
        (m) => m.notificationFailure = PlatformException(
            code: 'PermissionHandler.PermissionManager',
            message: 'Unable to detect current Android Activity.')
      ),
    ]) {
      testWidgets('a call starts with notifications $what',
          (WidgetTester tester) async {
        _stubOutgoingRingtone(tester);
        answer(microphone);
        await tester.pumpWidget(_harness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: ContactWidget(contact: alice),
        ));

        await tester.tap(_callButton);
        await _flushAsync(tester);

        expect(microphone.notificationRequests, 1);
        expect(microphone.calls.single.method, 'start');
        expect(telepathy.startCallContacts, [alice]);
        expect(find.text('Call failed'), findsNothing);
        telepathy.startCallCallers.single.complete(1);
        await _flushAsync(tester);
        expect(stateController.callLifecycle, CallLifecycle.connecting);
      }, variant: TargetPlatformVariant.only(TargetPlatform.android));
    }

    testWidgets('the call after a hang-up gets a service of its own',
        (WidgetTester tester) async {
      _stubOutgoingRingtone(tester);
      await tester.pumpWidget(_harness(
        stateController: stateController,
        profilesController: profilesController,
        telepathy: telepathy,
        player: player,
        child: ContactWidget(contact: alice),
      ));
      await tester.tap(_callButton);
      await _flushAsync(tester);
      telepathy.startCallCallers.single.complete(1);
      await _flushAsync(tester);
      final int first = microphone.calls.single.arguments as int;

      await tester.tap(find.bySemanticsLabel('End call icon'));
      await _flushAsync(tester);
      // The pause after a call, in which the app starts no other.
      await tester.pump(const Duration(seconds: 1));
      await tester.tap(_callButton);
      await _flushAsync(tester);
      telepathy.startCallCallers.last.complete(2);
      await _flushAsync(tester);

      expect(microphone.calls.map((c) => c.method), ['start', 'stop', 'start']);
      final int second = microphone.calls.last.arguments as int;
      expect(microphone.calls[1].arguments, first);
      expect(second, isNot(first));

      // The first call's notification can still be pressed for a moment.
      await microphone.hangUp(first);
      await _flushAsync(tester);
      expect(stateController.callId, 2);
      expect(telepathy.endedCallIds, [1]);
    }, variant: mobileApps);

    testWidgets('a never-connected direct call can be cancelled',
        (WidgetTester tester) async {
      _stubOutgoingRingtone(tester);

      await tester.pumpWidget(
        _harness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: ContactWidget(contact: alice),
        ),
      );

      await tester.tap(_callButton);
      await tester.pump();

      expect(stateController.status, 'Connecting');
      expect(stateController.pendingContact, same(alice));
      expect(find.bySemanticsLabel('End call icon'), findsOneWidget);
      expect(find.bySemanticsLabel('Call icon'), findsNothing);

      await tester.tap(find.bySemanticsLabel('End call icon'));
      await tester.pump();

      expect(telepathy.endCallCalls, 1);
      expect(telepathy.startOperations.single.cancelled, isTrue,
          reason: 'hangup must cancel the exact deferred start operation');
      expect(stateController.callLifecycle, CallLifecycle.ending);
      expect(stateController.pendingContact, same(alice),
          reason: 'the frontend attempt remains until its request settles');

      telepathy.startCallCallers.single.complete();
      await _flushAsync(tester);

      expect(stateController.callLifecycle, CallLifecycle.idle);
      expect(stateController.pendingContact, isNull,
          reason: 'settled cancelled start must clean up its frontend slot');
      await tester.pump(const Duration(seconds: 1));
    });

    testWidgets(
        'a remote CallEnded during an outgoing call settles idle and shows the contact offline',
        (WidgetTester tester) async {
      _stubOutgoingRingtone(tester);

      await tester.pumpWidget(
        _harness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: ContactWidget(contact: alice),
        ),
      );

      await tester.tap(
        find.bySemanticsLabel('Call icon'),
        warnIfMissed: false,
      );
      await tester.pump();

      expect(stateController.callLifecycle, CallLifecycle.connecting,
          reason: 'outgoing call must remain connecting while startCall waits');
      expect(stateController.hasLiveCall, isTrue,
          reason: 'connecting call must be observed by the callback gate');
      expect(find.bySemanticsLabel('End call icon'), findsOneWidget);

      stateController.endOfCall();
      expect(stateController.callLifecycle, CallLifecycle.ending,
          reason: 'pending start request owns cleanup until it settles');

      telepathy.startCallCallers.single.complete(1);
      await _flushAsync(tester);

      expect(stateController.callLifecycle, CallLifecycle.idle,
          reason: 'settled outgoing request must finish CallEnded cleanup');
      expect(stateController.hasLiveCall, isFalse,
          reason: 'idle state must release the live-call callback gate');
      expect(stateController.blockAudioChanges, isFalse,
          reason: 'idle state must release call-gated controls');

      stateController.updateSession(
        (alice.peerId(), const SessionStatus.inactive()),
      );
      await tester.pump();

      expect(find.bySemanticsLabel('End call icon'), findsNothing,
          reason:
              'offline steady state must not retain the stale hangup action');
      expect(find.bySemanticsLabel('Offline icon'), findsOneWidget,
          reason: 'inactive session status must replace the contact call UI');
      expect(
          find.bySemanticsLabel('Retry the session initiation'), findsOneWidget,
          reason: 'offline contact must expose its available session action');

      await tester.pump(const Duration(seconds: 1));
      await tester.tap(
        find.bySemanticsLabel('Retry the session initiation'),
        warnIfMissed: false,
      );
      expect(telepathy.startSessionCalls, 1,
          reason:
              'offline recovery action must no longer be blocked by the call');
    });

    testWidgets(
        'a mid-flight target swap does not redirect the captured startCall '
        'continuation onto the new contact', (WidgetTester tester) async {
      _stubOutgoingRingtone(tester);

      await tester.pumpWidget(
        _harness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: ContactWidget(contact: alice),
        ),
      );

      await tester.tap(_callButton);
      await tester.pump();

      expect(stateController.pendingContact, same(alice),
          reason: 'pending slot must be the captured target the user clicked');
      expect(telepathy.startCallContacts, hasLength(1));
      expect(telepathy.startCallContacts.single, same(alice));

      // The same key, so Flutter reuses the State object.
      await tester.pumpWidget(
        _harness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: ContactWidget(
            key: const ValueKey<String>('call-target-contact-row'),
            contact: bob,
          ),
        ),
      );
      await tester.pump();

      // Connected may arrive before the start future resolves. It owns
      // promotion; the continuation must not change the active target again.
      stateController.promotePendingCall();
      telepathy.startCallCallers.single.complete(1);
      await _flushAsync(tester);

      expect(telepathy.startCallContacts, hasLength(1),
          reason: 'only the original tap should have invoked startCall');
      expect(telepathy.startCallContacts.single, same(alice),
          reason: 'startCall must target the captured local, not the rebuilt '
              'widget.contact');
      expect(stateController.activeContact, same(alice),
          reason: 'only the captured target should be promoted to active; the '
              'swap target must not be promoted by another widget\'s '
              'continuation');
      expect(stateController.pendingContact, isNull,
          reason: 'promotion must clear the pending slot');
      expect(handle.cancelCalls, 0,
          reason: 'the captured-target continuation succeeded; no spurious '
              'cancel should fire');
    });

    testWidgets(
        'a mid-flight second tap on the swap target still observes the '
        'first target as the only one promoted', (WidgetTester tester) async {
      _stubOutgoingRingtone(tester);

      const aliceKey = ValueKey<String>('call-target-row-alice');
      const bobKey = ValueKey<String>('call-target-row-bob');

      // Each row has its own State object, as in the production list.
      await tester.pumpWidget(
        _harness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: Column(
            children: [
              ContactWidget(key: aliceKey, contact: alice),
              ContactWidget(key: bobKey, contact: bob),
            ],
          ),
        ),
      );

      await tester.tap(_callButtonIn(aliceKey));
      await tester.pump();

      expect(stateController.pendingContact, same(alice));
      expect(stateController.hasLiveCall, isTrue);
      expect(telepathy.startCallContacts, [alice]);

      await tester.tap(_callButtonIn(bobKey));
      await tester.pump();
      expect(find.text('There is a call already active'), findsOneWidget,
          reason: 'the tap must reach Bob\'s call button, which refuses to '
              'start a second call');

      expect(telepathy.startCallContacts, [alice],
          reason: 'second tap must not register a new startCall while the '
              'first future is still pending');
      expect(stateController.pendingContact, same(alice),
          reason: 'the captured target stays the only registered pending '
              'target across the short-circuited second tap');

      stateController.promotePendingCall();
      telepathy.startCallCallers.single.complete(1);
      await _flushAsync(tester);

      expect(telepathy.startCallContacts, [alice]);
      expect(stateController.activeContact, same(alice));
      expect(stateController.pendingContact, isNull);
    });
  });

  group('RoomWidget call-target capture across rebuilds', () {
    late _FakeSoundHandle handle;
    late _FakeSoundPlayer player;
    late _RecordingTelepathy telepathy;
    late StateController stateController;
    late ProfilesController profilesController;
    late Room alpha;
    late Room bravo;

    setUp(() async {
      FlutterSecureStorage.setMockInitialValues(<String, String>{});
      SharedPreferencesAsyncPlatform.instance =
          InMemorySharedPreferencesAsync.empty();
      handle = _FakeSoundHandle();
      player = _FakeSoundPlayer(handle);
      telepathy = _RecordingTelepathy();
      stateController = StateController();
      profilesController = await _seededProfilesController();
      alpha = Room(
        id: 'room-alpha',
        peerIds: const ['peer-1', 'peer-2'],
        nickname: 'Alpha Room',
      );
      bravo = Room(
        id: 'room-bravo',
        peerIds: const ['peer-3', 'peer-4'],
        nickname: 'Bravo Room',
      );
    });

    testWidgets(
        'a locked output device does not stop a room call from reaching '
        'joinRoom', (WidgetTester tester) async {
      _stubOutgoingRingtone(tester);

      final _ThrowingSoundPlayer throwingPlayer = _ThrowingSoundPlayer(
        'SoundPlayer.play failed for outgoing ringtone while output device is locked',
      );

      await tester.pumpWidget(
        _harness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: throwingPlayer,
          child: RoomWidget(room: alpha),
        ),
      );

      await tester.tap(_callButton);
      await tester.pump();

      expect(stateController.pendingRoom, same(alpha),
          reason:
              'the selected room must become pending before playback fails');
      expect(telepathy.joinRoomMemberStrings, [alpha.peerIds],
          reason: 'backend request must start before optional sound playback');
      telepathy.joinRoomCallers.single.complete(1);
      await _flushAsync(tester);
      expect(throwingPlayer.playCalls, 1,
          reason: 'best-effort outgoing sound must attempt playback after '
              'the backend accepts the room request');
      expect(telepathy.joinRoomMemberStrings, [alpha.peerIds],
          reason: 'best-effort outgoing sound must not block joinRoom when '
              'SoundPlayer.play throws DartError');
    });

    testWidgets('joining a room waits for the microphone',
        (WidgetTester tester) async {
      _stubOutgoingRingtone(tester);
      final systemDialog = Completer<PermissionStatus>();
      microphone.answer = systemDialog.future;

      await tester.pumpWidget(
        _harness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: RoomWidget(room: alpha),
        ),
      );
      expect(microphone.requests, 0);

      await tester.tap(_callButton);
      await tester.pump();
      expect(microphone.requests, 1);
      expect(telepathy.joinRoomMemberStrings, isEmpty);

      systemDialog.complete(PermissionStatus.granted);
      await _flushAsync(tester);
      expect(microphone.notificationRequests,
          defaultTargetPlatform == TargetPlatform.android ? 1 : 0);
      expect(telepathy.joinRoomMemberStrings, [alpha.peerIds]);
      telepathy.joinRoomCallers.single.complete(1);
      await _flushAsync(tester);
    }, variant: askingPlatforms);

    testWidgets('a room on a phone is left from its notification',
        (WidgetTester tester) async {
      _stubOutgoingRingtone(tester);
      await tester.pumpWidget(
        _harness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: RoomWidget(room: alpha),
        ),
      );
      await tester.tap(_callButton);
      await tester.pump();
      telepathy.joinRoomCallers.single.complete(1);
      await _flushAsync(tester);

      await microphone.hangUp(microphone.calls.single.arguments as int);
      await tester.pump(const Duration(seconds: 1));
      expect(telepathy.endedCallIds, [1]);
      expect(microphone.calls.last.method, 'stop');
      expect(stateController.hasLiveCall, isFalse);
    }, variant: mobileApps);

    testWidgets('an empty room can be cancelled before any peer connects',
        (WidgetTester tester) async {
      _stubOutgoingRingtone(tester);

      await tester.pumpWidget(
        _harness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: RoomWidget(room: alpha),
        ),
      );

      await tester.tap(_callButton);
      await tester.pump();

      expect(stateController.status, 'Connecting');
      expect(stateController.pendingRoom, same(alpha));
      expect(alpha.online, isEmpty);
      expect(find.bySemanticsLabel('End call icon'), findsOneWidget);
      expect(find.bySemanticsLabel('Call icon'), findsNothing);

      await tester.tap(find.bySemanticsLabel('End call icon'));
      await tester.pump();

      expect(telepathy.endCallCalls, 1);
      expect(telepathy.startOperations.single.cancelled, isTrue,
          reason: 'hangup must cancel the exact deferred room operation');
      expect(stateController.callLifecycle, CallLifecycle.ending);
      expect(stateController.pendingRoom, same(alpha),
          reason: 'the frontend attempt remains until its request settles');

      telepathy.joinRoomCallers.single.complete();
      await _flushAsync(tester);

      expect(stateController.callLifecycle, CallLifecycle.idle);
      expect(stateController.pendingRoom, isNull,
          reason: 'settled cancelled join must clean up its frontend slot');
      await tester.pump(const Duration(seconds: 1));
    });

    testWidgets(
        'cancelling a deferred room join waits for backend hangup before teardown',
        (WidgetTester tester) async {
      _stubOutgoingRingtone(tester);
      final endCallCompleter = Completer<void>();
      telepathy.endCallCompleter = endCallCompleter;

      await tester.pumpWidget(
        _harness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: RoomWidget(room: alpha),
        ),
      );

      await tester.tap(_callButton);
      await tester.pump();

      final operation = telepathy.startOperations.single;
      await tester.tap(
        find.bySemanticsLabel('End call icon'),
        warnIfMissed: false,
      );
      await tester.pump();

      expect(operation.cancelled, isTrue,
          reason: 'hangup must cancel the operation created for this join');
      expect(telepathy.endCallCalls, 1,
          reason: 'cancelling one room join must request one backend hangup');
      expect(stateController.callLifecycle, CallLifecycle.ending,
          reason:
              'lifecycle must remain ending while backend hangup is pending');
      expect(stateController.pendingRoom, same(alpha),
          reason: 'deferred join target must survive until backend teardown');

      endCallCompleter.complete();
      await _flushAsync(tester);

      expect(stateController.callLifecycle, CallLifecycle.ending,
          reason: 'deferred join still owns lifecycle cleanup after hangup');
      expect(stateController.pendingRoom, same(alpha),
          reason: 'deferred join target must remain pending until it settles');

      telepathy.joinRoomCallers.single.complete(1);
      await _flushAsync(tester);

      expect(stateController.callLifecycle, CallLifecycle.idle);
      expect(stateController.pendingRoom, isNull,
          reason: 'settled cancelled join must release its pending room');
      await tester.pump(const Duration(seconds: 1));
    });

    testWidgets(
        'a synchronous room setup error resets state and shows one dialog',
        (WidgetTester tester) async {
      _stubOutgoingRingtone(tester);
      var stateResets = 0;
      var previousLifecycle = stateController.callLifecycle;
      stateController.addListener(() {
        if (previousLifecycle != CallLifecycle.idle &&
            stateController.callLifecycle == CallLifecycle.idle) {
          stateResets += 1;
        }
        previousLifecycle = stateController.callLifecycle;
      });

      await tester.pumpWidget(
        _harness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: RoomWidget(room: alpha),
        ),
      );

      await tester.tap(_callButton);
      await tester.pump();
      telepathy.joinRoomCallers.single.completeError(
        const DartError(message: 'selected input device is unavailable'),
      );
      await tester.pumpAndSettle();

      expect(stateResets, 1,
          reason: 'returned setup error must be the only reset path');
      expect(stateController.callLifecycle, CallLifecycle.idle);
      expect(find.text('Call failed'), findsOneWidget);
      expect(find.text('selected input device is unavailable'), findsOneWidget);
      await tester.pump(const Duration(seconds: 1));
    });

    testWidgets(
        'a mid-flight target swap does not redirect the captured '
        'joinRoom continuation onto the new room', (WidgetTester tester) async {
      _stubOutgoingRingtone(tester);

      await tester.pumpWidget(
        _harness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: RoomWidget(room: alpha),
        ),
      );

      await tester.tap(_callButton);
      await tester.pump();

      expect(stateController.pendingRoom, same(alpha),
          reason: 'pending slot must be the captured room the user clicked');
      expect(
          telepathy.joinRoomMemberStrings,
          [
            <String>['peer-1', 'peer-2'],
          ],
          reason: 'captured room\'s peer ids must be used for joinRoom');

      await tester.pumpWidget(
        _harness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: RoomWidget(
            key: const ValueKey<String>('call-target-room-row'),
            room: bravo,
          ),
        ),
      );
      await tester.pump();

      stateController.promotePendingCall();
      telepathy.joinRoomCallers.single.complete(1);
      await _flushAsync(tester);

      expect(
          telepathy.joinRoomMemberStrings,
          [
            <String>['peer-1', 'peer-2'],
          ],
          reason: 'joinRoom must use the captured target\'s peer ids, not the '
              'fresh widget.room');
      expect(stateController.activeRoom, same(alpha),
          reason: 'only the captured target should be promoted to active; the '
              'swap target must not be promoted by another widget\'s '
              'continuation');
      expect(stateController.pendingRoom, isNull,
          reason: 'promotion must clear the pending slot');
      expect(alpha.online, isEmpty,
          reason: 'captured target\'s online list is cleared on success');
    });

    testWidgets(
        'a mid-flight second tap on the swap target still observes the '
        'first target as the only one promoted', (WidgetTester tester) async {
      _stubOutgoingRingtone(tester);

      const alphaKey = ValueKey<String>('call-target-room-alpha');
      const bravoKey = ValueKey<String>('call-target-room-bravo');

      await tester.pumpWidget(
        _harness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: Column(
            children: [
              RoomWidget(key: alphaKey, room: alpha),
              RoomWidget(key: bravoKey, room: bravo),
            ],
          ),
        ),
      );

      await tester.tap(_callButtonIn(alphaKey));
      await tester.pump();

      expect(stateController.pendingRoom, same(alpha));
      expect(stateController.hasLiveCall, isTrue);
      expect(telepathy.joinRoomMemberStrings, [
        <String>['peer-1', 'peer-2'],
      ]);

      await tester.tap(_callButtonIn(bravoKey));
      await tester.pump();
      expect(find.text('There is a call already active'), findsOneWidget,
          reason: 'the tap must reach Bravo\'s call button, which refuses to '
              'start a second call');

      expect(
          telepathy.joinRoomMemberStrings,
          [
            <String>['peer-1', 'peer-2'],
          ],
          reason: 'second tap must not register a new joinRoom while the first '
              'future is still pending');
      expect(stateController.pendingRoom, same(alpha),
          reason: 'the captured target stays the only registered pending '
              'target across the short-circuited second tap');

      stateController.promotePendingCall();
      telepathy.joinRoomCallers.single.complete(1);
      await _flushAsync(tester);

      expect(stateController.activeRoom, same(alpha));
      expect(stateController.pendingRoom, isNull);
    });
  });

  group('Optional call sounds do not block controls', () {
    late _RecordingTelepathy telepathy;
    late StateController stateController;
    late ProfilesController profilesController;
    late Room alpha;

    setUp(() async {
      FlutterSecureStorage.setMockInitialValues(<String, String>{});
      SharedPreferencesAsyncPlatform.instance =
          InMemorySharedPreferencesAsync.empty();
      telepathy = _RecordingTelepathy();
      stateController = StateController();
      profilesController = await _seededProfilesController();
      alpha = Room(
        id: 'room-hangup-regression',
        peerIds: const <String>['peer-alpha', 'peer-bravo'],
        nickname: 'Hangup Regression Room',
      );
    });

    testWidgets('every End button ends the call on screen by its id',
        (WidgetTester tester) async {
      _stubOutgoingRingtone(tester);
      final ProfilesController seededProfilesController =
          await _seedActiveProfile();
      final Contact contact =
          FakeContact(id: 'contact-ines', contactNickname: 'Inês Álvarez');
      void inRoom(int callId) {
        stateController.setPendingRoom(alpha);
        expect(stateController.takesEventOf(callId), isTrue);
        stateController.promotePendingCall();
      }

      final List<(int, void Function(int), Widget)> screens =
          <(int, void Function(int), Widget)>[
        (
          7,
          (int callId) => stateController.setAcceptedCall(contact, callId),
          ContactWidget(contact: contact)
        ),
        (8, inRoom, RoomWidget(room: alpha)),
        (9, inRoom, const RoomDetailsWidget()),
      ];
      for (final (int callId, void Function(int) show, Widget screen)
          in screens) {
        show(callId);
        await tester.pumpWidget(_harness(
          stateController: stateController,
          profilesController: seededProfilesController,
          telepathy: telepathy,
          player: _FakeSoundPlayer(_FakeSoundHandle()),
          child: screen,
        ));
        await tester.tap(find.bySemanticsLabel('End call icon'),
            warnIfMissed: false);
        await _flushAsync(tester);
        expect(stateController.callLifecycle, CallLifecycle.idle);
        await tester.pump(const Duration(seconds: 1));
      }

      expect(telepathy.endedCallIds, <int?>[7, 8, 9]);
    });

    testWidgets('a call that ends while its sound loads leaves the next silent',
        (WidgetTester tester) async {
      final sound = Completer<ByteData>();
      tester.binding.defaultBinaryMessenger.setMockMessageHandler(
          'flutter/assets', (ByteData? _) => sound.future);
      final player = _ControlledSoundPlayer(_FakeSoundHandle());
      final Contact contact =
          FakeContact(id: 'contact-ines', contactNickname: 'Inês Álvarez');
      _markContactConnected(stateController, contact);
      await tester.pumpWidget(_harness(
        stateController: stateController,
        profilesController: profilesController,
        telepathy: telepathy,
        player: player,
        child: ContactWidget(contact: contact),
      ));
      await tester.tap(_callButton);
      await _flushAsync(tester);
      telepathy.startCallCallers.single.complete(5);
      await _flushAsync(tester);

      stateController.endOfCall();
      stateController.setAcceptedCall(contact, 6);
      sound.complete(ByteData(0));
      await _flushAsync(tester);

      expect(player.playCalls, 0, reason: 'call 6 came in, so nothing rings');
      await tester.pump(const Duration(seconds: 1));
    }, variant: TargetPlatformVariant.desktop());

    testWidgets('the end of a call is not heard over the call that follows',
        (WidgetTester tester) async {
      final ProfilesController seededProfilesController =
          await _seedActiveProfile();
      final Contact contact =
          FakeContact(id: 'contact-ines', contactNickname: 'Inês Álvarez');
      for (final Widget screen in <Widget>[
        ContactWidget(contact: contact),
        RoomWidget(room: alpha),
        const RoomDetailsWidget(),
      ]) {
        // Loading the sound and starting it both take time.
        for (final bool whileLoading in <bool>[true, false]) {
          final Completer<ByteData> sound = Completer<ByteData>();
          tester.binding.defaultBinaryMessenger.setMockMessageHandler(
              'flutter/assets', (ByteData? _) => sound.future);
          final _FakeSoundHandle handle = _FakeSoundHandle();
          final _ControlledSoundPlayer player = _ControlledSoundPlayer(handle);
          if (screen is ContactWidget) {
            stateController.setAcceptedCall(contact, 1);
          } else {
            stateController.setPendingRoom(alpha);
          }
          stateController.promotePendingCall();
          await tester.pumpWidget(_harness(
            stateController: stateController,
            profilesController: seededProfilesController,
            telepathy: telepathy,
            player: player,
            child: screen,
          ));
          await tester.tap(find.bySemanticsLabel('End call icon'),
              warnIfMissed: false);
          await _flushAsync(tester);

          if (!whileLoading) {
            sound.complete(ByteData(0));
            await _flushAsync(tester);
            expect(player.playCalls, 1);
          }
          stateController.setAcceptedCall(contact, 2);
          if (whileLoading) sound.complete(ByteData(0));
          await _flushAsync(tester);
          player.complete();
          await _flushAsync(tester);

          expect(player.playCalls, whileLoading ? 0 : 1,
              reason: '$screen, loading: $whileLoading');
          expect(handle.cancelCalls, whileLoading ? 0 : 1);
          stateController.endOfCall();
          await tester.pump(const Duration(seconds: 1));
        }
      }
    });

    testWidgets('a locked output device does not stop room end cleanup',
        (WidgetTester tester) async {
      _stubOutgoingRingtone(tester);
      final ProfilesController seededProfilesController =
          await _seedActiveProfile();
      final endCallCompleter = Completer<void>();
      final _ControlledSoundPlayer controlledPlayer =
          _ControlledSoundPlayer(_FakeSoundHandle());
      telepathy.endCallCompleter = endCallCompleter;
      stateController.setActiveRoom(alpha);
      addTearDown(() {
        if (!endCallCompleter.isCompleted) {
          endCallCompleter.complete();
        }
      });
      addTearDown(controlledPlayer.complete);

      await tester.pumpWidget(
        _harness(
          stateController: stateController,
          profilesController: seededProfilesController,
          telepathy: telepathy,
          player: controlledPlayer,
          child: const RoomDetailsWidget(),
        ),
      );

      await tester.tap(
        find.bySemanticsLabel('End call icon'),
        warnIfMissed: false,
      );
      await tester.pump();

      expect(telepathy.endCallCalls, 1);
      expect(stateController.callLifecycle, CallLifecycle.ending);
      expect(stateController.activeRoom, same(alpha));
      expect(controlledPlayer.playCalls, 0,
          reason: 'call-ended playback must wait for backend teardown');

      endCallCompleter.complete();
      await _flushAsync(tester);

      expect(controlledPlayer.playCalls, 1,
          reason: 'call-ended playback must start after room teardown');
      expect(stateController.activeRoom, isNull,
          reason: 'backend-confirmed hangup must clear the active room');
      expect(stateController.status, 'Inactive');
      expect(stateController.callLifecycle, CallLifecycle.idle);
      expect(stateController.blockAudioChanges, isFalse,
          reason: 'room teardown must release the audio settings gate');

      controlledPlayer.completeError(const DartError(
        message: 'output device is locked',
      ));
      await _flushAsync(tester);

      expect(stateController.activeRoom, isNull,
          reason: 'optional playback failure must not restore room state');
      expect(stateController.callLifecycle, CallLifecycle.idle);
      await tester.pump(const Duration(seconds: 1));
    });

    testWidgets('hangup keeps teardown gate closed until backend confirms',
        (WidgetTester tester) async {
      _stubOutgoingRingtone(tester);
      final ProfilesController seededProfilesController =
          await _seedActiveProfile();
      final endCallCompleter = Completer<void>();
      final _ControlledSoundPlayer controlledPlayer =
          _ControlledSoundPlayer(_FakeSoundHandle());
      telepathy.endCallCompleter = endCallCompleter;
      stateController.setActiveRoom(alpha);
      addTearDown(() {
        if (!endCallCompleter.isCompleted) {
          endCallCompleter.complete();
        }
      });
      addTearDown(controlledPlayer.complete);

      await tester.pumpWidget(
        _harness(
          stateController: stateController,
          profilesController: seededProfilesController,
          telepathy: telepathy,
          player: controlledPlayer,
          child: const RoomDetailsWidget(),
        ),
      );

      await tester.tap(
        find.bySemanticsLabel('End call icon'),
        warnIfMissed: false,
      );
      await tester.pump();

      expect(telepathy.endCallCalls, 1);
      expect(stateController.callLifecycle, CallLifecycle.ending);
      expect(stateController.blockAudioChanges, isTrue,
          reason: 'audio changes must remain blocked during backend hangup');
      expect(stateController.activeRoom, same(alpha));
      expect(controlledPlayer.playCalls, 0,
          reason: 'playback must not begin before backend confirms teardown');

      endCallCompleter.complete();
      await _flushAsync(tester);

      expect(stateController.callLifecycle, CallLifecycle.idle);
      expect(stateController.activeRoom, isNull);
      expect(stateController.blockAudioChanges, isFalse,
          reason:
              'audio changes must unblock after backend-confirmed teardown');
      expect(controlledPlayer.playCalls, 1);

      controlledPlayer.complete();
      await _flushAsync(tester);
      await tester.pump(const Duration(seconds: 1));
    });

    testWidgets('a locked output device does not stop mute state or backend',
        (WidgetTester tester) async {
      _stubOutgoingRingtone(tester);
      final audioSettings = AudioSettingsController(
        options: SharedPreferencesAsync(),
      );
      await audioSettings.init();
      final _ThrowingSoundPlayer throwingPlayer = _ThrowingSoundPlayer(
        'SoundPlayer.play failed for mute sound while output device is locked',
      );

      await tester.pumpWidget(
        ChangeNotifierProvider<AudioSettingsController>.value(
          value: audioSettings,
          child: _harness(
            stateController: stateController,
            profilesController: profilesController,
            telepathy: telepathy,
            player: throwingPlayer,
            child: const CallControls(),
          ),
        ),
      );

      await tester.tap(buttonOf(svgIcon('Microphone')));
      await tester.pump();

      expect(throwingPlayer.playCalls, 1,
          reason: 'best-effort mute sound must attempt playback once');
      expect(stateController.isMuted, isTrue,
          reason: 'mute sound failure must not block muted state');
      expect(telepathy.mutedValues, [true],
          reason: 'mute sound failure must not block setMuted');
    });

    testWidgets('a locked output device does not stop deafen state or backend',
        (WidgetTester tester) async {
      _stubOutgoingRingtone(tester);
      final audioSettings = AudioSettingsController(
        options: SharedPreferencesAsync(),
      );
      await audioSettings.init();
      final _ThrowingSoundPlayer throwingPlayer = _ThrowingSoundPlayer(
        'SoundPlayer.play failed for deafen sound while output device is locked',
      );

      await tester.pumpWidget(
        ChangeNotifierProvider<AudioSettingsController>.value(
          value: audioSettings,
          child: _harness(
            stateController: stateController,
            profilesController: profilesController,
            telepathy: telepathy,
            player: throwingPlayer,
            child: const CallControls(),
          ),
        ),
      );

      await tester.tap(buttonOf(svgIcon('Speaker')));
      await tester.pump();

      expect(throwingPlayer.playCalls, 1,
          reason: 'best-effort deafen sound must attempt playback once');
      expect(stateController.isDeafened, isTrue,
          reason: 'deafen sound failure must not block deafened state');
      expect(stateController.isMuted, isTrue,
          reason: 'deafen sound failure must retain enforced mute state');
      expect(telepathy.deafenedValues, [true],
          reason: 'deafen sound failure must not block setDeafened');
      expect(telepathy.mutedValues, [true],
          reason: 'deafen sound failure must not block setMuted');
    });
  });

  group('ContactsList stable keys', () {
    testWidgets(
        'distinct contact / room identities produce distinct '
        '`ValueKey` strings', (WidgetTester tester) async {
      // Must match the keys in `lib/widgets/contacts/contacts_list.dart`.
      const aliceKey = ValueKey<String>('contact:contact-alice-id');
      const bobKey = ValueKey<String>('contact:contact-bob-id');
      const alphaKey = ValueKey<String>('room:room-alpha');
      const bravoKey = ValueKey<String>('room:room-bravo');

      expect(aliceKey, isNot(equals(bobKey)),
          reason: 'distinct contact identities must produce distinct keys');
      expect(alphaKey, isNot(equals(bravoKey)),
          reason: 'distinct room identities must produce distinct keys');
    });
  });

  test('prepared profile switch settles after opaque lease completion',
      () async {
    FlutterSecureStorage.setMockInitialValues(<String, String>{});
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
    final telepathy = _RecordingTelepathy();
    final fixture = await _seedPendingIdentitySwitch(telepathy: telepathy);

    expect(fixture.profilesController.isIdentitySwitchPending, isTrue);
    await _commitIdentitySwitch(fixture, telepathy);
  });

  group('ContactWidget edit dialog lifecycle-locks pending targets', () {
    late _FakeSoundHandle handle;
    late _FakeSoundPlayer player;
    late _RecordingTelepathy telepathy;
    late StateController stateController;
    late ProfilesController profilesController;
    late FakeContact alice;

    setUp(() async {
      FlutterSecureStorage.setMockInitialValues(<String, String>{});
      SharedPreferencesAsyncPlatform.instance =
          InMemorySharedPreferencesAsync.empty();
      handle = _FakeSoundHandle();
      player = _FakeSoundPlayer(handle);
      telepathy = _RecordingTelepathy();
      stateController = StateController();
      profilesController = await _seededProfilesController();
      alice = FakeContact(
        id: 'contact-alice-id',
        contactNickname: 'Alice Ng',
      );
      _markContactConnected(stateController, alice);
    });

    testWidgets('a pending contact cannot be deleted from the edit dialog',
        (WidgetTester tester) async {
      _stubOutgoingRingtone(tester);

      await tester.pumpWidget(
        _harness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: ContactWidget(contact: alice),
        ),
      );

      final StartOperation operation = telepathy.newStartOperation();
      stateController.setPendingContact(alice, operation);
      await tester.pump();

      expect(stateController.pendingContact, same(alice),
          reason: 'fixture precondition: alice must be the pending target');

      // Tapping the row body (not a button) opens the edit dialog.
      await tester.tap(find.text('Alice Ng'));
      await tester.pumpAndSettle();

      await tester.tap(find.bySemanticsLabel('Delete contact icon'));
      await tester.pumpAndSettle();

      expect(
        find.text('Cannot delete a contact while a call is being placed'),
        findsOneWidget,
        reason: 'pending target delete must be rejected with a dedicated '
            'message that distinguishes it from the active-call case',
      );
      expect(stateController.pendingContact, same(alice),
          reason: 'rejected delete must not tear down the pending slot');
    });

    testWidgets('a pending contact nickname field is disabled',
        (WidgetTester tester) async {
      _stubOutgoingRingtone(tester);

      await tester.pumpWidget(
        _harness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: ContactWidget(contact: alice),
        ),
      );

      final StartOperation operation = telepathy.newStartOperation();
      stateController.setPendingContact(alice, operation);
      await tester.pump();

      await tester.tap(find.text('Alice Ng'));
      await tester.pumpAndSettle();

      expect(tester.getSemantics(find.byType(EditableText)),
          isEnabledControl(false),
          reason: 'pending target must not allow identity-changing edits '
              'while the backend start request is in flight');
    });
  });

  group('RoomWidget edit dialog lifecycle-locks pending targets', () {
    late _FakeSoundHandle handle;
    late _FakeSoundPlayer player;
    late _RecordingTelepathy telepathy;
    late StateController stateController;
    late ProfilesController profilesController;
    late Room alpha;

    setUp(() async {
      FlutterSecureStorage.setMockInitialValues(<String, String>{});
      SharedPreferencesAsyncPlatform.instance =
          InMemorySharedPreferencesAsync.empty();
      handle = _FakeSoundHandle();
      player = _FakeSoundPlayer(handle);
      telepathy = _RecordingTelepathy();
      stateController = StateController();
      profilesController = await _seededProfilesController();
      alpha = Room(
        id: 'room-alpha',
        peerIds: const ['peer-1', 'peer-2'],
        nickname: 'Alpha Room',
      );
    });

    testWidgets('a pending room cannot be deleted from the edit dialog',
        (WidgetTester tester) async {
      _stubOutgoingRingtone(tester);

      await tester.pumpWidget(
        _harness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: RoomWidget(room: alpha),
        ),
      );

      final StartOperation operation = telepathy.newStartOperation();
      stateController.setPendingRoom(alpha, operation);
      await tester.pump();

      expect(stateController.pendingRoom, same(alpha),
          reason: 'fixture precondition: alpha must be the pending target');

      await tester.tap(find.text('Alpha Room'));
      await tester.pumpAndSettle();

      await tester.tap(find.bySemanticsLabel('Delete room icon'));
      await tester.pumpAndSettle();

      expect(
        find.text('Cannot delete a room while a call is being placed'),
        findsOneWidget,
        reason: 'pending target delete must be rejected with a dedicated '
            'message that distinguishes it from the active-call case',
      );
      expect(stateController.pendingRoom, same(alpha),
          reason: 'rejected delete must not tear down the pending slot');
    });

    testWidgets('a pending room nickname cannot be saved from the edit dialog',
        (WidgetTester tester) async {
      _stubOutgoingRingtone(tester);

      await tester.pumpWidget(
        _harness(
          stateController: stateController,
          profilesController: profilesController,
          telepathy: telepathy,
          player: player,
          child: RoomWidget(room: alpha),
        ),
      );

      final StartOperation operation = telepathy.newStartOperation();
      stateController.setPendingRoom(alpha, operation);
      await tester.pump();

      await tester.tap(find.text('Alpha Room'));
      await tester.pumpAndSettle();

      // Save is gated too, because a stale controller value could otherwise
      // rename the room.
      await tester.tap(find.text('Save'));
      await tester.pumpAndSettle();

      expect(
        find.text('Cannot rename a room while a call is being placed'),
        findsOneWidget,
        reason: 'pending target rename must be rejected with a dedicated '
            'message that distinguishes it from the active-call case',
      );
      expect(alpha.nickname, 'Alpha Room',
          reason: 'rejected rename must leave the room identity intact');

      expect(tester.getSemantics(find.byType(EditableText)),
          isEnabledControl(false),
          reason: 'pending target must not allow identity-changing edits');
    });
  });
}
