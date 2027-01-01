import 'dart:async';
import 'dart:math';
import 'dart:typed_data';

import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/lib.dart';
import 'package:telepathy/core/rust/overlay.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/core/testing/mock_overlay.dart';

/// Synthetic peer ids used by the mock scenarios. They are deliberately not
/// valid iroh public keys; the mock validator accepts them.
class MockPeers {
  static const String self = 'mock-peer-self';
  static const String ada = 'mock-peer-ada';
  static const String grace = 'mock-peer-grace';
  static const String alan = 'mock-peer-alan';
  static const String edsger = 'mock-peer-edsger';
  static const String margaret = 'mock-peer-margaret';
}

/// A pure-Dart [Contact] with mutable fields so the edit dialog behaves
/// exactly like it does against the Rust-backed contact.
class MockContact implements Contact {
  MockContact({required String peerId, required String nickname})
      : _peerId = peerId,
        _nickname = nickname;

  final String _peerId;
  String _nickname;
  double _outputVolume = 0.0;

  @override
  String id() => _peerId;

  @override
  String peerId() => _peerId;

  @override
  String nickname() => _nickname;

  @override
  void setNickname({required String nickname}) => _nickname = nickname;

  @override
  double outputVolume() => _outputVolume;

  @override
  void setOutputVolume({required double decibel}) => _outputVolume = decibel;

  @override
  Contact pubClone() => this;

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;
}

class MockStartOperation implements StartOperation {
  bool cancelled = false;

  @override
  void cancel() => cancelled = true;

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;
}

class MockArcHost implements ArcHost {
  @override
  void dispose() {}

  @override
  bool get isDisposed => false;
}

class MockSoundHandle implements FlutterSoundHandle {
  @override
  void cancel() {}

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;
}

class MockSoundPlayer implements SoundPlayer {
  final MockSoundHandle _handle = MockSoundHandle();

  @override
  ArcHost host() => MockArcHost();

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

/// Drives the [StateController] through the transitions that the real backend's
/// events cause, after short delays.
class MockTelepathy implements Telepathy {
  MockTelepathy({required StateController stateController})
      : _stateController = stateController;

  final StateController _stateController;

  int _lastCallId = 0;

  /// The mock never opens a prompt, so every answer is refused.
  @override
  bool answerCall({required int promptId, required bool accept}) => false;

  @override
  StartOperation newStartOperation() => MockStartOperation();

  @override
  Future<void> startSession({required Contact contact}) async {
    final String peerId = contact.peerId();
    _stateController.updateSession((peerId, const SessionStatus.connecting()));
    await Future<void>.delayed(const Duration(milliseconds: 1500));
    _stateController.updateSession((
      peerId,
      const SessionStatus.connected(
          relayed: false, remoteAddress: '192.168.1.42:4160'),
    ));
  }

  @override
  Future<void> stopSession({required Contact contact}) async {
    _stateController
        .updateSession((contact.peerId(), const SessionStatus.inactive()));
  }

  @override
  Future<void> blockPeer({required String peerId}) async {
    _stateController.updateSession((peerId, const SessionStatus.inactive()));
  }

  @override
  void unblockPeer({required String peerId}) {}

  @override
  Future<int?> startCall(
      {required Contact contact, required StartOperation operation}) async {
    await Future<void>.delayed(const Duration(milliseconds: 900));
    if ((operation as MockStartOperation).cancelled) {
      throw const DartError(message: 'Call was cancelled');
    }
    final int callId = ++_lastCallId;
    if (_stateController.takesEventOf(callId)) {
      _stateController.handleConnectedEvent();
    }
    return callId;
  }

  @override
  Future<int?> joinRoom(
      {required List<String> memberStrings,
      required StartOperation operation}) async {
    await Future<void>.delayed(const Duration(milliseconds: 900));
    if ((operation as MockStartOperation).cancelled) {
      throw const DartError(message: 'Room join was cancelled');
    }

    final int callId = ++_lastCallId;
    if (!_stateController.takesEventOf(callId)) return callId;
    // Mirror the real Waiting -> Connected -> RoomJoin event sequence.
    _stateController.promotePendingCall();
    _stateController.setStatus('Waiting for peers');

    final List<String> others =
        memberStrings.where((p) => p != MockPeers.self).toList();
    for (final String peer in others) {
      await Future<void>.delayed(const Duration(milliseconds: 1200));
      if (!_stateController.takesEventOf(callId)) break; // hung up meanwhile
      _stateController.handleConnectedEvent();
      _stateController.roomJoin(peer);
    }
    return callId;
  }

  @override
  Future<void> endCall({int? callId}) async {}

  @override
  Future<(List<AudioDevice>, List<AudioDevice>)> listDevices() async =>
      (<AudioDevice>[], <AudioDevice>[]);

  @override
  Future<void> audioTest() async {}

  @override
  ChatMessage buildChat(
          {required Contact contact,
          required String text,
          required List<(String, Uint8List)> attachments}) =>
      throw UnimplementedError('chat is not implemented in mock mode');

  @override
  void pauseStatistics() {}

  @override
  void resumeStatistics() {}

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
  Future<void> restartManager() async {
    _stateController.setSessionManager(ManagerState.starting);
    await Future<void>.delayed(const Duration(milliseconds: 800));
    _stateController.setSessionManager(ManagerState.active);
  }

  @override
  Future<void> sendChat({required ChatMessage message}) async {}

  @override
  void setContactOutputVolume({required Contact contact}) {}

  @override
  void setMemberOutputVolume(
      {required String peerId, required double decibel}) {}

  @override
  void setDeafened({required bool deafened}) {}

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
  void updateContact({required Contact contact}) {}

  @override
  Future<void> setInputDevice({String? deviceId}) async {}

  @override
  void setInputVolume({required double decibel}) {}

  @override
  Future<void> setModel({Uint8List? model}) async {}

  @override
  void setMuted({required bool muted}) {}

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
  Future<void> startManager() async {
    _stateController.setSessionManager(ManagerState.active);
  }

  @override
  Future<VideoStartOutcome> requestVideoSource({
    required Contact contact,
    required VideoSource source,
  }) async =>
      const VideoStartOutcome.unavailable(
          VideoUnavailable.runtimeUnavailable());

  @override
  Future<VideoStopOutcome> stopVideoSource({
    required VideoSessionIdentity identity,
  }) async =>
      VideoStopOutcome.notFound;

  @override
  Future<PreparedIdentitySwitch> prepareIdentitySwitch(
          {required List<int> targetKey,
          required List<Contact> targetContacts,
          required List<String> targetBlocked}) =>
      throw UnimplementedError('identity switch is not implemented in mock');

  @override
  void dispose() {}

  @override
  bool get isDisposed => false;
}

class MockAppContext {
  MockAppContext({
    required this.profilesController,
    required this.stateController,
    required this.telepathy,
    required this.soundPlayer,
    required this.overlay,
  });

  final ProfilesController profilesController;
  final StateController stateController;
  final MockTelepathy telepathy;
  final MockSoundPlayer soundPlayer;

  /// The overlay bridge, so the Windows-only Overlay settings section can
  /// open in mock mode.
  final Overlay overlay;
}

/// [options] must be an in-memory preferences instance, so the mock profile
/// never touches real user data.
Future<MockAppContext> createMockAppContext({
  required String scenario,
  required SharedPreferencesAsync options,
}) async {
  const String profileId = 'mock-profile';
  const FlutterSecureStorage storage = FlutterSecureStorage();

  await storage.write(
    key: '$profileId-keypair',
    value: 'AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=', // 32 bytes, base64
  );
  await storage.write(key: '$profileId-peerId', value: MockPeers.self);
  await storage.write(key: '$profileId-nickname', value: 'Mock User');
  await storage.write(key: '$profileId-contacts', value: '{}');
  await storage.write(key: '$profileId-rooms', value: '{}');
  await options.setStringList('profilesV2', const <String>[profileId]);
  await options.setString('activeProfile', profileId);

  final ProfilesController profilesController = ProfilesController(
    storage: storage,
    options: options,
    roomHasher: ({required List<String> peers}) =>
        'room-${Object.hashAllUnordered(peers)}',
    contactFactory: ({required nickname, required peerId}) =>
        MockContact(peerId: peerId, nickname: nickname),
    peerIdValidator: (String peerId) => peerId.trim().isNotEmpty,
    peerIdDeriver: ({required key}) => MockPeers.self,
  );
  await profilesController.init(const <String>[]);

  final StateController stateController = StateController();
  final MockTelepathy telepathy =
      MockTelepathy(stateController: stateController);

  if (scenario != 'empty') {
    _seedDemoData(profilesController, stateController);
  }

  if (scenario == 'room-active') {
    // Enter the first room as if the user had just joined it: pending ->
    // active, then peers join. Deferred so the first frame can build.
    final Room room = profilesController.rooms.values.first;
    Timer(const Duration(milliseconds: 400), () {
      stateController.setPendingRoom(room);
      stateController.promotePendingCall();
      stateController.setStatus('Active');
      stateController.roomJoin(MockPeers.ada);
      stateController.roomJoin(MockPeers.grace);
    });
  }

  return MockAppContext(
    profilesController: profilesController,
    stateController: stateController,
    telepathy: telepathy,
    soundPlayer: MockSoundPlayer(),
    overlay: const MockOverlay(),
  );
}

/// Reports made-up statistics while a call or room is active. The returned timer
/// runs until it is cancelled.
Timer simulateStatistics(
    StateController stateController, StatisticsController statistics) {
  final Random random = Random(226);
  final Map<String, int> ticks = <String, int>{};
  return Timer.periodic(const Duration(milliseconds: 100), (_) {
    if (!stateController.isCallActive) {
      ticks.clear();
      return;
    }

    final Set<String> online =
        stateController.activeRoom?.online ?? const <String>{};
    final List<MemberStatistics> members = <MemberStatistics>[
      for (final (int index, String peerId) in online.indexed)
        () {
          final int tick = ticks[peerId] = (ticks[peerId] ?? 0) + 1;
          return MemberStatistics(
            peerId: peerId,
            // The backend measures once a second.
            latency: tick < 10
                ? null
                : BigInt.from(24 + 63 * index + (tick ~/ 10) % 5),
            uploadBandwidth: BigInt.from(tick * 1200),
            downloadBandwidth: BigInt.from(tick * 1100),
          );
        }(),
    ];
    BigInt sum(BigInt Function(MemberStatistics) of) =>
        members.map(of).fold(BigInt.zero, (BigInt a, BigInt b) => a + b);

    statistics.setStatistics(Statistics(
      inputLevel: random.nextDouble(),
      outputLevel: random.nextDouble(),
      latency: members
          .map((MemberStatistics member) => member.latency ?? BigInt.zero)
          .fold(BigInt.zero, (BigInt a, BigInt b) => a > b ? a : b),
      uploadBandwidth: sum((MemberStatistics member) => member.uploadBandwidth),
      downloadBandwidth:
          sum((MemberStatistics member) => member.downloadBandwidth),
      loss: BigInt.from(random.nextInt(12) == 0 ? random.nextInt(480) : 0),
      members: members,
    ));
  });
}

void _seedDemoData(
    ProfilesController profilesController, StateController stateController) {
  final Map<String, Contact> contacts = profilesController.contacts;
  for (final MockContact contact in [
    MockContact(peerId: MockPeers.ada, nickname: 'Ada Lovelace'),
    MockContact(peerId: MockPeers.grace, nickname: 'Grace Hopper'),
    MockContact(peerId: MockPeers.alan, nickname: 'Alan Turing'),
    MockContact(peerId: MockPeers.edsger, nickname: 'Edsger Dijkstra'),
    MockContact(peerId: MockPeers.margaret, nickname: 'Margaret Hamilton'),
  ]) {
    contacts[contact.id()] = contact;
  }

  stateController.updateSession((
    MockPeers.ada,
    const SessionStatus.connected(
        relayed: false, remoteAddress: '192.168.1.42:4160'),
  ));
  stateController.updateSession((
    MockPeers.grace,
    const SessionStatus.connected(
        relayed: true, remoteAddress: 'usw1-1.relay.iroh.network'),
  ));
  stateController
      .updateSession((MockPeers.alan, const SessionStatus.connecting()));
  // Edsger has no session entry -> unknown/offline.
  stateController
      .updateSession((MockPeers.margaret, const SessionStatus.inactive()));

  profilesController.addRoom(
      'Weekend Gaming', [MockPeers.self, MockPeers.ada, MockPeers.grace]);
  profilesController.addRoom('Team Standup',
      [MockPeers.self, MockPeers.ada, MockPeers.grace, MockPeers.alan]);

  stateController.setSessionManager(ManagerState.active);
}
