import 'dart:async';
import 'dart:convert';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:provider/single_child_widget.dart';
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
import 'package:telepathy/core/utils/sound_effects.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/widgets/call/call_controls.dart';
import 'package:telepathy/widgets/contacts/contact_widget.dart';
import 'package:telepathy/widgets/contacts/contacts_list.dart';

import 'support/control_finders.dart';
import 'support/fake_contact.dart';
import 'support/test_page.dart';

// Network race audit, scope flutter-ux. Every test here reproduces a
// finding in docs/findings/2026-12-18-network-race-audit/flutter-ux.md and
// fails on the code as audited (master @ cbbe3e6e). Each failure message
// names its finding ID.
//
// The Rust bridge is faked at the `Telepathy` boundary only: the widgets and
// controllers under test are the production ones.

/// The backend's `ErrorKind::RuntimeNotReady` text, as `DartError.message`.
const String runtimeNotReady =
    'Runtime configuration has not been applied by the session manager';

/// The backend's `ErrorKind::ManagerRestartDuringCall` text.
const String restartDuringCall =
    'Cannot restart manager while a call is active';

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

/// The backend surface the audited widgets use. Each call is recorded so a
/// test can assert what reached the backend; the start/restart entry points
/// can be scripted to fail with the backend's own error text.
class _ScriptedTelepathy implements Telepathy {
  Completer<void>? startSessionResponse;
  DartError? startSessionError;
  int startSessionCalls = 0;

  DartError? restartManagerError;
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
    final DartError? error = restartManagerError;
    if (error != null) {
      throw error;
    }
  }

  @override
  void setMuted({required bool muted}) => mutedValues.add(muted);

  @override
  void setDeafened({required bool deafened}) => deafenedValues.add(deafened);

  @override
  StartOperation newStartOperation() => _FakeStartOperation();

  @override
  Future<void> endCall() async {}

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
class _SvgAwareAssetBundle extends CachingAssetBundle {
  _SvgAwareAssetBundle(this.loadOther);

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
void _stubRootBundle(Future<ByteData?> Function(String key) load) {
  TestWidgetsFlutterBinding.ensureInitialized()
      .defaultBinaryMessenger
      .setMockMessageHandler('flutter/assets', (ByteData? message) async {
    final String key = utf8.decode(message!.buffer.asUint8List());
    return load(key);
  });
}

Future<ByteData?> _emptyAsset(String key) async => ByteData(0);

void _markConnected(StateController controller, Contact contact) {
  controller.updateSession((
    contact.peerId(),
    const SessionStatus.connected(
        relayed: false, remoteAddress: '10.0.0.7:4160'),
  ));
}

/// Seeds a one-profile controller whose contacts are [FakeContact]s keyed by
/// peer id, so `addContact` needs no Rust bridge.
Future<ProfilesController> _seededProfilesController() async {
  const String profileId = 'network-race-audit-profile';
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
  );
  await controller.init(const <String>[]);
  addTearDown(controller.dispose);
  return controller;
}

List<SingleChildWidget> _providers({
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

Future<void> _flush(WidgetTester tester) async {
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 16));
}

/// Runs [body] in a zone that collects the errors of futures nobody
/// listened to. The test binding fails a test outright on such an error, so
/// a test about whether the *user* was told must catch it here first.
Future<List<Object>> _collectUnhandled(Future<void> Function() body) async {
  final List<Object> escaped = <Object>[];
  await runZonedGuarded(body, (Object error, StackTrace stack) {
    escaped.add(error);
  });
  return escaped;
}

String _describeErrors(List<Object> escaped) => escaped
    .map((Object e) => e is DartError ? 'DartError(${e.message})' : '$e')
    .join(', ');

Future<void> _fillAddContactForm(
  WidgetTester tester, {
  required List<SingleChildWidget> providers,
  required String peerId,
}) async {
  await pumpPageInShell(
    tester,
    const Center(
      child: SizedBox(
        width: 600,
        height: 400,
        child: ContactsList(contacts: <Contact>[], rooms: <Room>[]),
      ),
    ),
    providers: providers,
    bundle: _SvgAwareAssetBundle(_emptyAsset),
  );

  await tester.tap(find.bySemanticsLabel('Add contact or room'));
  await tester.pumpAndSettle();
  await tester.tap(find.text('Contact'));
  await tester.pumpAndSettle();
  await tester.enterText(textFieldLabelled('Nickname'), 'Alice Ng');
  await tester.enterText(textFieldLabelled('Peer ID'), peerId);
  await tester.pump();
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUp(() {
    FlutterSecureStorage.setMockInitialValues(<String, String>{});
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
  });

  tearDown(() {
    outgoingSoundHandle?.cancel();
    otherSoundHandle?.cancel();
    outgoingSoundHandle = null;
    otherSoundHandle = null;
    rootBundle.clear();
    SharedPreferencesAsyncPlatform.instance = null;
  });

  group('ux-1: start and restart errors are swallowed at the API surface', () {
    late _FakeSoundHandle handle;
    late _FakeSoundPlayer player;
    late _ScriptedTelepathy telepathy;
    late StateController stateController;
    late ProfilesController profilesController;
    late FakeContact alice;

    setUp(() async {
      handle = _FakeSoundHandle();
      player = _FakeSoundPlayer(handle);
      telepathy = _ScriptedTelepathy();
      stateController = StateController();
      profilesController = await _seededProfilesController();
      alice = FakeContact(id: 'peer-alice', contactNickname: 'Alice Ng');
      _stubRootBundle(_emptyAsset);
    });

    testWidgets(
        'the retry-session button shows the backend error instead of '
        'dropping it', (WidgetTester tester) async {
      // An inactive session in a live iteration offers retry. The backend can
      // reject it if the iteration ends before the frontend gets that update.
      stateController.setSessionManager(ManagerState.active);
      stateController
          .updateSession((alice.peerId(), const SessionStatus.inactive()));
      telepathy.startSessionError = const DartError(message: runtimeNotReady);

      await pumpPageInShell(
        tester,
        ContactWidget(contact: alice),
        providers: _providers(
          state: stateController,
          profiles: profilesController,
          telepathy: telepathy,
          player: player,
        ),
        bundle: _SvgAwareAssetBundle(_emptyAsset),
      );

      final List<Object> escaped = await _collectUnhandled(() async {
        await tester.tap(
            buttonOf(find.bySemanticsLabel('Retry the session initiation')));
        await _flush(tester);
        await _flush(tester);
      });

      expect(telepathy.startSessionCalls, 1,
          reason: 'fixture precondition: the retry must reach the backend');
      expect(
        find.textContaining(runtimeNotReady),
        findsOneWidget,
        reason: 'ux-1: a rejected startSession (RuntimeNotReady) must be '
            'shown to the user; the retry button left the row unchanged and '
            'the error escaped unhandled: ${_describeErrors(escaped)}',
      );
    });

    testWidgets(
        'the add-contact dialog shows a rejected startSession instead of '
        'closing silently', (WidgetTester tester) async {
      telepathy.startSessionError = const DartError(message: runtimeNotReady);

      await _fillAddContactForm(
        tester,
        providers: _providers(
          state: stateController,
          profiles: profilesController,
          telepathy: telepathy,
          player: player,
        ),
        peerId: 'peer-alice',
      );

      final List<Object> escaped = await _collectUnhandled(() async {
        await tester.tap(buttonOf(find.text('Add Contact')));
        await _flush(tester);
        await _flush(tester);
      });

      expect(telepathy.startSessionCalls, 1,
          reason:
              'fixture precondition: adding the contact must start a session');
      expect(
        find.textContaining(runtimeNotReady),
        findsOneWidget,
        reason: 'ux-1: a startSession rejected with RuntimeNotReady after '
            'adding a contact must be shown; the dialog closed and the new '
            'contact was left with no status and no retry: '
            '${_describeErrors(escaped)}',
      );
    });

    testWidgets(
        'C23: add contact closes before reporting a rejected session start',
        (WidgetTester tester) async {
      const String peerId =
          'd51fd0c05f26fa8c107bd70ca8c530a20bf549350a4c214776e8cc941d194fba';
      await _fillAddContactForm(
        tester,
        providers: _providers(
          state: stateController,
          profiles: profilesController,
          telepathy: telepathy,
          player: player,
        ),
        peerId: peerId,
      );

      final escaped = await _collectUnhandled(() async {
        final response = Completer<void>();
        telepathy.startSessionResponse = response;
        telepathy.startSessionError = const DartError(message: runtimeNotReady);
        await tester.tap(buttonOf(find.text('Add Contact')));
        await tester.pumpAndSettle();

        expect(telepathy.startSessionCalls, 1);
        expect(profilesController.getContact(peerId)?.nickname(), 'Alice Ng');
        expect(textFieldLabelled('Nickname'), findsNothing,
            reason: 'Adding the contact must close the form while the '
                'session start is still pending');
        expect(find.textContaining(runtimeNotReady), findsNothing);

        response.complete();
        await tester.pumpAndSettle();
      });

      expect(find.textContaining(runtimeNotReady), findsOneWidget,
          reason: 'C23: a rejection after the add-contact form unmounts '
              'must be reported from the remaining screen. Escaped errors: '
              '${_describeErrors(escaped)}');
      expect(escaped, isEmpty);
    });

    testWidgets(
        'the restart-manager button shows the backend error instead of '
        'dropping it', (WidgetTester tester) async {
      stateController.setSessionManager(ManagerState.failed);
      telepathy.restartManagerError =
          const DartError(message: restartDuringCall);

      await pumpPageInShell(
        tester,
        const Center(
          child: SizedBox(
            width: 600,
            height: 400,
            child: ContactsList(contacts: <Contact>[], rooms: <Room>[]),
          ),
        ),
        providers: _providers(
          state: stateController,
          profiles: profilesController,
          telepathy: telepathy,
          player: player,
        ),
        bundle: _SvgAwareAssetBundle(_emptyAsset),
      );

      final List<Object> escaped = await _collectUnhandled(() async {
        await tester
            .tap(buttonOf(find.bySemanticsLabel('Restart session manager')));
        await _flush(tester);
        await _flush(tester);
      });

      expect(telepathy.restartManagerCalls, 1,
          reason: 'fixture precondition: the restart must reach the backend');
      expect(
        find.textContaining(restartDuringCall),
        findsOneWidget,
        reason: 'ux-1: a rejected restartManager (ManagerRestartDuringCall) '
            'must be shown; the header kept the failed icon and the error '
            'escaped unhandled: ${_describeErrors(escaped)}',
      );
    });
  });

  testWidgets(
      'ux-2: deleting a contact while on a call with someone else is refused',
      (WidgetTester tester) async {
    final _FakeSoundHandle handle = _FakeSoundHandle();
    final _FakeSoundPlayer player = _FakeSoundPlayer(handle);
    final _ScriptedTelepathy telepathy = _ScriptedTelepathy();
    final StateController stateController = StateController();
    final ProfilesController profilesController =
        await _seededProfilesController();
    _stubRootBundle(_emptyAsset);

    final FakeContact alice =
        FakeContact(id: 'peer-alice', contactNickname: 'Alice Ng');
    profilesController.addContact('Bob Lee', 'peer-bob');
    final Contact bob = profilesController.getContact('peer-bob')!;
    _markConnected(stateController, alice);
    _markConnected(stateController, bob);

    // The user is on an active direct call with Alice; Bob is idle.
    stateController
        .promotePendingCallAttempt(stateController.setPendingContact(alice));
    expect(stateController.isActiveContact(alice), isTrue);

    await pumpPageInShell(
      tester,
      ContactWidget(contact: bob),
      providers: _providers(
        state: stateController,
        profiles: profilesController,
        telepathy: telepathy,
        player: player,
      ),
      bundle: _SvgAwareAssetBundle(_emptyAsset),
    );

    await tester.tap(find.text('Bob Lee'));
    await tester.pumpAndSettle();
    await tester.tap(buttonOf(find.bySemanticsLabel('Delete contact icon')));
    await tester.pumpAndSettle();
    // The lock may engage at the trash press or at the confirmation; a fix
    // that refuses either way is fine, so only confirm when asked to.
    if (find.text('Delete').evaluate().isNotEmpty) {
      await tester.tap(buttonOf(find.text('Delete')));
      await tester.pumpAndSettle();
    }

    // `stopSession` makes the backend replace the desired runtime, which
    // drains every session of the live iteration, so the call with Alice
    // ends with "The session was stopped".
    expect(telepathy.stoppedSessions, isEmpty,
        reason: 'ux-2: deleting Bob while on a call with Alice must not '
            'reach stopSession, which restarts the runtime and ends the '
            'Alice call; stopSession was called for ${telepathy.stoppedSessions}');
    expect(profilesController.contacts, contains('peer-bob'),
        reason: 'ux-2: a contact deletion that would end the live call must '
            'leave the contact in place');
    expect(find.text('Cannot delete a contact while in an active call'),
        findsOneWidget,
        reason: 'ux-2: the delete lock must tell the user why the deletion '
            'was refused while a call is live');
    expect(stateController.isActiveContact(alice), isTrue,
        reason: 'ux-2: the Alice call must stay active');
  });

  testWidgets(
      'ux-3: a manager restart retires the session statuses the rows show',
      (WidgetTester tester) async {
    final _FakeSoundHandle handle = _FakeSoundHandle();
    final _FakeSoundPlayer player = _FakeSoundPlayer(handle);
    final _ScriptedTelepathy telepathy = _ScriptedTelepathy();
    final StateController stateController = StateController();
    final ProfilesController profilesController =
        await _seededProfilesController();
    _stubRootBundle(_emptyAsset);

    final FakeContact alice =
        FakeContact(id: 'peer-alice', contactNickname: 'Alice Ng');
    _markConnected(stateController, alice);
    stateController.setSessionManager(ManagerState.active);

    await pumpPageInShell(
      tester,
      ContactWidget(contact: alice),
      providers: _providers(
        state: stateController,
        profiles: profilesController,
        telepathy: telepathy,
        player: player,
      ),
      bundle: _SvgAwareAssetBundle(_emptyAsset),
    );

    expect(find.bySemanticsLabel('Call icon'), findsOneWidget,
        reason: 'fixture precondition: a connected contact offers a call');

    // The manager tears its iteration down (every session is drained; none
    // of them reports Inactive) and starts the next one.
    stateController.setSessionManager(ManagerState.stopped);
    await tester.pump();
    stateController.setSessionManager(ManagerState.starting);
    await tester.pump();

    expect(find.bySemanticsLabel('Call icon'), findsNothing,
        reason: 'ux-3: after Stopped/Starting no session exists, so the row '
            'must not keep showing Alice as connected with a call button; a '
            'call placed now waits for the new runtime and then fails');
    expect(find.bySemanticsLabel('Offline icon'), findsOneWidget,
        reason: 'ux-3: a contact without a live session shows as offline');
  });

  testWidgets(
      'ux-4: mute applies to the state and backend before the sound loads',
      (WidgetTester tester) async {
    final _FakeSoundHandle handle = _FakeSoundHandle();
    final _FakeSoundPlayer player = _FakeSoundPlayer(handle);
    final _ScriptedTelepathy telepathy = _ScriptedTelepathy();
    final StateController stateController = StateController();
    final ProfilesController profilesController =
        await _seededProfilesController();
    final AudioSettingsController audio =
        AudioSettingsController(options: SharedPreferencesAsync());
    await audio.init();
    addTearDown(audio.dispose);

    // The mute sound asset is slow to load; everything else is immediate.
    final Completer<ByteData?> muteAsset = Completer<ByteData?>();
    _stubRootBundle(
      (String key) =>
          key == 'assets/sounds/mute.sea' ? muteAsset.future : _emptyAsset(key),
    );

    await pumpPageInShell(
      tester,
      const CallControls(),
      providers: _providers(
        state: stateController,
        profiles: profilesController,
        telepathy: telepathy,
        player: player,
        audio: audio,
      ),
      bundle: _SvgAwareAssetBundle(_emptyAsset),
    );

    await tester.tap(find.bySemanticsLabel('Mute microphone'));
    await _flush(tester);

    expect(muteAsset.isCompleted, isFalse,
        reason: 'fixture precondition: the mute sound is still loading');
    expect(
      stateController.isMuted,
      isTrue,
      reason: 'ux-4: Mute must take effect when pressed; while the sound '
          'asset loads the microphone stays open and the icon still offers '
          '"Mute microphone", so a second press cancels the first',
    );
    expect(telepathy.mutedValues, <bool>[true],
        reason: 'ux-4: setMuted(true) must reach the backend before the '
            'optional sound plays');
    expect(find.bySemanticsLabel('Unmute microphone'), findsOneWidget,
        reason: 'ux-4: the control must reflect the new state at once');

    muteAsset.complete(ByteData(0));
    await _flush(tester);
    expect(player.playCalls, 1,
        reason: 'the mute sound is still best-effort played afterwards');
  });

  testWidgets(
      'ux-4: deafen applies to the state and backend before the sound loads',
      (WidgetTester tester) async {
    final _FakeSoundHandle handle = _FakeSoundHandle();
    final _FakeSoundPlayer player = _FakeSoundPlayer(handle);
    final _ScriptedTelepathy telepathy = _ScriptedTelepathy();
    final StateController stateController = StateController();
    final ProfilesController profilesController =
        await _seededProfilesController();
    final AudioSettingsController audio =
        AudioSettingsController(options: SharedPreferencesAsync());
    await audio.init();
    addTearDown(audio.dispose);

    final List<String> requestedSounds = [];
    final Completer<ByteData?> deafenAsset = Completer<ByteData?>();
    _stubRootBundle((String key) {
      if (key.startsWith('assets/sounds/')) requestedSounds.add(key);
      return key == 'assets/sounds/deafen.sea' ||
              key == 'assets/sounds/undeafen.sea'
          ? deafenAsset.future
          : _emptyAsset(key);
    });

    await pumpPageInShell(
      tester,
      const CallControls(),
      providers: _providers(
        state: stateController,
        profiles: profilesController,
        telepathy: telepathy,
        player: player,
        audio: audio,
      ),
      bundle: _SvgAwareAssetBundle(_emptyAsset),
    );

    await tester.tap(find.bySemanticsLabel('Deafen'));
    await _flush(tester);

    expect(deafenAsset.isCompleted, isFalse,
        reason: 'fixture precondition: the deafen sound is still loading');
    expect(
      stateController.isDeafened,
      isTrue,
      reason: 'ux-4: Deafen must take effect when pressed; while the sound '
          'asset loads the speaker stays open and the control still offers '
          '"Deafen", so a second press cancels the first',
    );
    expect(telepathy.mutedValues, <bool>[true],
        reason: 'ux-4: deafening must mute the backend at once');
    expect(telepathy.deafenedValues, <bool>[true],
        reason: 'ux-4: setDeafened(true) must reach the backend before the '
            'optional sound plays');
    expect(find.bySemanticsLabel('Undeafen'), findsOneWidget,
        reason: 'ux-4: the control must reflect the new state at once');
    expect(requestedSounds, ['assets/sounds/deafen.sea']);

    await tester.tap(find.bySemanticsLabel('Undeafen'));
    await _flush(tester);
    expect(stateController.isDeafened, isFalse);
    expect(telepathy.deafenedValues, <bool>[true, false]);
    expect(telepathy.mutedValues, <bool>[true, false]);
    expect(requestedSounds, [
      'assets/sounds/deafen.sea',
      'assets/sounds/undeafen.sea',
    ]);

    deafenAsset.complete(ByteData(0));
    await _flush(tester);
    expect(player.playCalls, 2);
    expect(stateController.isDeafened, isFalse,
        reason: 'Late sound playback must leave the latest state in place');
    expect(telepathy.deafenedValues, <bool>[true, false]);
  });
}
