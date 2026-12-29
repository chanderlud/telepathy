import 'dart:async';
import 'dart:convert';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:package_info_plus/package_info_plus.dart';
import 'package:provider/provider.dart';
import 'package:provider/single_child_widget.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/app.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/models/index.dart';

import '../support/fake_contact.dart';
import '../support/mock_app.dart';
import '../support/parked_preferences.dart';
import '../support/ringtone_files.dart';

class _PreparedSwitch extends Fake implements PreparedIdentitySwitch {
  @override
  Future<void> commit() async {}
}

/// The mock backend, recording what the window asks of it.
class _WindowTelepathy extends MockAppTelepathy {
  _WindowTelepathy({required super.stateController});

  final List<String> calls = <String>[];

  /// Holds a shutdown open until it is completed.
  Completer<void>? shuttingDown;

  @override
  Future<void> startSession({required Contact contact}) async =>
      calls.add('dial ${contact.nickname()}');

  @override
  void pauseStatistics() => calls.add('pause');

  @override
  void resumeStatistics() => calls.add('resume');

  @override
  Future<PreparedIdentitySwitch> prepareIdentitySwitch(
      {required List<int> targetKey,
      required List<Contact> targetContacts,
      required List<String> targetBlocked}) async {
    calls.add('prepare a switch');
    return _PreparedSwitch();
  }

  /// Holds the change to other network settings until it is completed.
  final Completer<void> restarting = Completer<void>();

  @override
  Future<AppliedNetworkSettings> applyNetworkSettings(
      {required NetworkSettings settings}) async {
    await restarting.future;
    return AppliedNetworkSettings(settings: settings);
  }

  @override
  Future<void> shutdown() async {
    calls.add('shutdown');
    await shuttingDown?.future;
  }
}

/// A profile made without the Rust core, by default the temporary one of a
/// start on which secure storage could not be opened.
class _PresetProfiles extends ProfilesController {
  _PresetProfiles(
    SharedPreferencesAsync options, {
    super.storage = const FlutterSecureStorage(),
    this.sessionOnly = true,
  }) : super(
            options: options,
            roomHasher: ({required List<String> peers}) => peers.join('|')) {
    profiles = <String, Profile>{
      'temporary': Profile(
        id: 'temporary',
        nickname: 'Default',
        peerId: 'peer-temporary',
        keypair: List<int>.filled(ProfilesController.identityKeyLength, 1),
        contacts: <String, Contact>{},
        rooms: <String, Room>{},
        blocked: <String, String?>{},
      ),
    };
  }

  final bool sessionOnly;

  @override
  bool get isSessionOnly => sessionOnly;
}

const MethodChannel _windowChannel = MethodChannel('window_manager');

/// Checks new recording options until the test lets it end.
class _SlowScreenshareConfig extends MockAppScreenshareConfig {
  final Completer<void> checking = Completer<void>();

  @override
  Future<void> updateRecordingConfig({
    required String encoder,
    required String device,
    required int bitrate,
    required int framerate,
    int? height,
  }) =>
      checking.future;
}

/// A keychain that finishes its writes when the test says so.
class _SlowKeychain extends Fake implements FlutterSecureStorage {
  final Completer<void> disk = Completer<void>();
  final Map<String, String> records = <String, String>{};

  /// How many writes were asked for.
  int writes = 0;

  @override
  Future<void> write({
    required String key,
    required String? value,
    AppleOptions? iOptions,
    AndroidOptions? aOptions,
    LinuxOptions? lOptions,
    WebOptions? webOptions,
    AppleOptions? mOptions,
    WindowsOptions? wOptions,
  }) async {
    writes++;
    await disk.future;
    records[key] = value!;
  }
}

void main() {
  /// What the app asked of the window, such as `close`.
  late List<MethodCall> window;
  late _WindowTelepathy telepathy;

  /// Holds the window's answers until it is completed.
  Completer<void>? windowAnswer;

  Future<void> startApp(WidgetTester tester,
      {bool automaticUpdateChecks = false,
      bool sessionOnly = false,
      bool ringtoneLost = false,
      bool ringtoneUnread = false,
      bool denoiseModelRefused = false,
      Future<List<SingleChildWidget>> Function(MockApp app)? settings}) async {
    window = <MethodCall>[];
    windowAnswer = null;
    tester.binding.defaultBinaryMessenger
        .setMockMethodCallHandler(_windowChannel, (MethodCall call) async {
      window.add(call);
      await windowAnswer?.future;
      return null;
    });
    addTearDown(() => tester.binding.defaultBinaryMessenger
        .setMockMethodCallHandler(_windowChannel, null));
    final MockApp app = await MockApp.create('empty');
    await app.options.setBool('automaticUpdateChecks', automaticUpdateChecks);
    await app.preferences.init();
    app.preferences.customRingtoneLost = ringtoneLost;
    app.preferences.customRingtoneUnread = ringtoneUnread;
    app.audioSettings.denoiseModelRefused = denoiseModelRefused;
    telepathy = _WindowTelepathy(stateController: app.state);
    final List<SingleChildWidget>? own = await settings?.call(app);

    await tester.pumpWidget(MultiProvider(
      providers: [
        ...app.providers,
        if (sessionOnly)
          ChangeNotifierProvider<ProfilesController>(
              create: (_) => _PresetProfiles(app.options)),
        Provider<Telepathy>.value(value: telepathy),
        ...?own,
      ],
      child: const TelepathyApp(),
    ));
    await settle(tester);
  }

  /// Reports [name] the way the window manager plugin reports a window event.
  Future<void> windowEvent(WidgetTester tester, String name) async {
    await tester.binding.defaultBinaryMessenger.handlePlatformMessage(
      _windowChannel.name,
      _windowChannel.codec.encodeMethodCall(
          MethodCall('onEvent', <String, dynamic>{'eventName': name})),
      (_) {},
    );
    await tester.pump();
  }

  List<String> windowMethods() =>
      <String>[for (final MethodCall call in window) call.method];

  testWidgets('closing the window shuts the backend down first',
      (WidgetTester tester) async {
    await startApp(tester);
    expect(window.single.method, 'setPreventClose');
    expect(window.single.arguments, <String, dynamic>{'isPreventClose': true},
        reason: 'the window asks the app before it closes');
    telepathy.shuttingDown = Completer<void>();

    await windowEvent(tester, 'close');
    expect(telepathy.calls, <String>['shutdown']);
    expect(windowMethods(), <String>['setPreventClose'],
        reason: 'the window stays until the backend is down');

    telepathy.shuttingDown!.complete();
    await tester.pump();
    expect(windowMethods(),
        <String>['setPreventClose', 'setPreventClose', 'close']);
    expect(window[1].arguments, <String, dynamic>{'isPreventClose': false});
  });

  testWidgets('the window may close before it is asked to',
      (WidgetTester tester) async {
    await startApp(tester);
    final Completer<void> allowed = windowAnswer = Completer<void>();

    await windowEvent(tester, 'close');
    expect(windowMethods(), <String>['setPreventClose', 'setPreventClose'],
        reason: 'a window that still prevents closing ignores the request');

    allowed.complete();
    await tester.pump();
    expect(windowMethods().last, 'close');
  });

  group('settings that are still being saved', () {
    late ParkedPreferences store;
    late AudioSettingsController audio;
    late PreferencesController preferences;
    late InterfaceController interface;
    late NetworkSettingsController network;

    /// Starts the app with settings in a store that holds every write.
    Future<void> start(WidgetTester tester) async {
      store = ParkedPreferences();
      await startApp(tester, settings: (MockApp app) async {
        SharedPreferencesAsyncPlatform.instance = store;
        final SharedPreferencesAsync options = SharedPreferencesAsync();
        audio = AudioSettingsController(options: options);
        preferences = PreferencesController(options: options);
        interface = InterfaceController(options: options);
        await options.setBool('automaticUpdateChecks', false);
        await Future.wait(<Future<void>>[
          audio.init(),
          preferences.init(),
          interface.init(),
        ]);
        network = NetworkSettingsController(options: options)
          ..codecConfig = app.network.codecConfig
          ..overlayConfig = app.network.overlayConfig;
        return <SingleChildWidget>[
          ChangeNotifierProvider<AudioSettingsController>.value(value: audio),
          ChangeNotifierProvider<PreferencesController>.value(
              value: preferences),
          ChangeNotifierProvider<InterfaceController>.value(value: interface),
          ChangeNotifierProvider<NetworkSettingsController>.value(
              value: network),
        ];
      });
      store.parking = true;
    }

    final Map<String, void Function()> twoChanges = <String, void Function()>{
      'a volume': () {
        unawaited(audio.updateOutputVolume(3));
        unawaited(audio.updateOutputVolume(9));
      },
      'a switch': () {
        unawaited(preferences.updateEfficiencyMode(true));
        unawaited(preferences.updateEfficiencyMode(false));
      },
      'the accent': () {
        unawaited(interface.setPrimaryColor(0xFF14B8A6));
        unawaited(interface.setPrimaryColor(0xFFEF4444));
      },
      'the codec': () {
        unawaited(network.updateCodec(residualBits: 3));
        unawaited(network.updateCodec(residualBits: 7));
      },
    };
    for (final MapEntry(key: what, value: change) in twoChanges.entries) {
      testWidgets('hold the window open, such as $what',
          (WidgetTester tester) async {
        await start(tester);
        change();
        await tester.pump();

        await windowEvent(tester, 'close');
        int writes = 0;
        while (store.waiting.isNotEmpty) {
          expect(windowMethods(), isNot(contains('close')),
              reason: 'write ${writes + 1} is not on the disk');
          store.finish(store.waiting.single);
          writes++;
          await tester.pump();
        }

        expect(writes, greaterThanOrEqualTo(2));
        expect(windowMethods().last, 'close');
      });
    }

    const TargetPlatformVariant phones = TargetPlatformVariant(
        <TargetPlatform>{TargetPlatform.android, TargetPlatform.iOS});
    for (final AppLifecycleState state in <AppLifecycleState>[
      AppLifecycleState.inactive,
      AppLifecycleState.hidden,
      AppLifecycleState.paused,
      AppLifecycleState.detached,
    ]) {
      testWidgets('go out when a phone app becomes ${state.name}',
          (WidgetTester tester) async {
        await start(tester);
        for (final void Function() change in twoChanges.values) {
          change();
        }
        await tester.pump();
        expect(store.waiting, hasLength(twoChanges.length),
            reason: 'one write of each kind is with the store');
        addTearDown(() => tester.binding
            .handleAppLifecycleStateChanged(AppLifecycleState.resumed));

        tester.binding.handleAppLifecycleStateChanged(state);
        await tester.pump();

        int written = 0;
        expect(
            store.waiting,
            unorderedEquals(<String>[
              for (final String key in <String>[
                'outputVolume',
                'efficiencyMode',
                'primaryColor',
                'codecEnabled',
                'codecVbr',
                'codecResidualBits',
                'codecVbrEffort',
              ]) ...<String>[key, key],
            ]),
            reason: 'the system may end the app before a slow write is done');

        // The store of a phone carries them out in the order it got them.
        while (store.waiting.isNotEmpty) {
          store.finish(store.waiting.first);
          await tester.pump();
          written++;
        }
        expect(written, 14, reason: 'each is written once');
        store.parking = false;
        final SharedPreferencesAsync options = SharedPreferencesAsync();
        expect(await options.getDouble('outputVolume'), 9);
        expect(await options.getBool('efficiencyMode'), isFalse);
        expect(await options.getInt('primaryColor'), 0xFFEF4444);
        expect(await options.getDouble('codecResidualBits'), 7);
      }, variant: phones);
    }

    testWidgets('go out again for a change made while the app is left',
        (WidgetTester tester) async {
      await start(tester);
      addTearDown(() => tester.binding
          .handleAppLifecycleStateChanged(AppLifecycleState.resumed));
      unawaited(audio.updateOutputVolume(3));
      unawaited(audio.updateOutputVolume(9));
      await tester.pump();
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      unawaited(audio.updateOutputVolume(5));
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
      expect(store.waiting, hasLength(3));

      for (int write = 0; write < 3; write++) {
        store.finish('outputVolume');
        await tester.pump();
      }

      expect(store.waiting, isEmpty);
      await audio.settled();
      store.parking = false;
      expect(await SharedPreferencesAsync().getDouble('outputVolume'), 5);
    }, variant: phones);

    testWidgets('go out for a new room when a phone app is left',
        (WidgetTester tester) async {
      final _SlowKeychain keychain = _SlowKeychain();
      late final ProfilesController profiles;
      await startApp(tester, settings: (MockApp app) async {
        profiles =
            _PresetProfiles(app.options, storage: keychain, sessionOnly: false);
        return <SingleChildWidget>[
          ChangeNotifierProvider<ProfilesController>.value(value: profiles),
        ];
      });
      profiles
        ..addRoom('Friday Retro', <String>['peer-ada'])
        ..addRoom('Compilers 101', <String>['peer-grace']);
      await tester.pump();
      expect(keychain.writes, 1);
      addTearDown(() => tester.binding
          .handleAppLifecycleStateChanged(AppLifecycleState.resumed));

      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
      expect(keychain.writes, 2);

      keychain.disk.complete();
      await tester.pump();
      expect(keychain.records.values.single, contains('Compilers 101'));
    }, variant: phones);

    final FakeContact ines =
        FakeContact(id: 'peer-ines', contactNickname: 'Inês Álvarez');
    final Room compilers = Room(
        id: 'compilers',
        peerIds: <String>['peer-grace'],
        nickname: 'Compilers 101');
    final Map<String, void Function(ProfilesController profiles)> edits =
        <String, void Function(ProfilesController profiles)>{
      'a changed contact': (ProfilesController profiles) =>
          unawaited(profiles.saveContact(ines, telepathy: telepathy)),
      'a removed contact': (ProfilesController profiles) =>
          profiles.removeContact(ines),
      'a removed room': (ProfilesController profiles) =>
          profiles.removeRoom(compilers),
      'a renamed room': (ProfilesController profiles) {
        compilers.nickname = 'Compilers 102';
        unawaited(profiles.saveRooms());
      },
    };
    for (final MapEntry(key: what, value: edit) in edits.entries) {
      testWidgets('go out for $what when a phone app is left',
          (WidgetTester tester) async {
        final _SlowKeychain keychain = _SlowKeychain();
        late final ProfilesController profiles;
        await startApp(tester, settings: (MockApp app) async {
          profiles = _PresetProfiles(app.options,
              storage: keychain, sessionOnly: false);
          profiles.contacts[ines.id()] = ines;
          profiles.rooms[compilers.id] = compilers;
          return <SingleChildWidget>[
            ChangeNotifierProvider<ProfilesController>.value(value: profiles),
          ];
        });
        profiles.addRoom('Friday Retro', <String>['peer-ada']);
        edit(profiles);
        await tester.pump();
        expect(keychain.writes, 1, reason: 'the edit waits for the new room');
        addTearDown(() => tester.binding
            .handleAppLifecycleStateChanged(AppLifecycleState.resumed));

        tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);

        expect(keychain.writes, 2);
        keychain.disk.complete();
        await tester.pump();
        expect(keychain.writes, 2, reason: 'each is written once');
      }, variant: phones);
    }

    testWidgets(
        'keep a switch of the profile in its turn when a phone app is left',
        (WidgetTester tester) async {
      final _SlowKeychain keychain = _SlowKeychain();
      late final ProfilesController profiles;
      await startApp(tester, settings: (MockApp app) async {
        profiles =
            _PresetProfiles(app.options, storage: keychain, sessionOnly: false);
        profiles.profiles['work'] = Profile(
          id: 'work',
          nickname: 'Work',
          peerId: 'peer-work',
          keypair: List<int>.filled(ProfilesController.identityKeyLength, 2),
          contacts: <String, Contact>{},
          rooms: <String, Room>{},
          blocked: <String, String?>{},
        );
        return <SingleChildWidget>[
          ChangeNotifierProvider<ProfilesController>.value(value: profiles),
        ];
      });
      profiles.addRoom('Friday Retro', <String>['peer-ada']);
      final Future<void> switched =
          profiles.switchActiveProfile('work', telepathy: telepathy);
      await tester.pump();
      addTearDown(() => tester.binding
          .handleAppLifecycleStateChanged(AppLifecycleState.resumed));

      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
      await tester.pump();
      expect(telepathy.calls, isNot(contains('prepare a switch')),
          reason: 'it takes several steps, and the new room comes first');

      keychain.disk.complete();
      await tester.pumpAndSettle();
      await switched;
      expect(profiles.activeProfile, 'work');
    }, variant: phones);

    testWidgets('keep their turn when a desktop window loses the focus',
        (WidgetTester tester) async {
      await start(tester);
      twoChanges['a volume']!();
      await tester.pump();
      addTearDown(() => tester.binding
          .handleAppLifecycleStateChanged(AppLifecycleState.resumed));

      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      await tester.pump();

      expect(store.waiting, <String>['outputVolume'],
          reason: 'two writes at once can damage the file they share');
      store.parking = false;
      store.finish('outputVolume');
    }, variant: TargetPlatformVariant.desktop());

    /// Starts a change and returns what lets it end.
    final Map<String, void Function() Function()> slowChanges =
        <String, void Function() Function()>{
      'network settings the backend takes over': () {
        unawaited(network.applyNetworkSettings(
          const NetworkSettings(
              listenPort: 40199, bindAddresses: <String>['::']),
          telepathy: telepathy,
        ));
        return telepathy.restarting.complete;
      },
      'screenshare options the backend checks': () {
        final _SlowScreenshareConfig config = _SlowScreenshareConfig();
        network.screenshareConfig = config;
        unawaited(network.updateRecordingConfig(TemporaryConfig(
            encoder: 'h264',
            device: 'gdigrab',
            bitrate: 2000000,
            framerate: 60)));
        return config.checking.complete;
      },
      'a custom ringtone that is removed': () {
        store.parking = true;
        unawaited(preferences.clearCustomRingtone(telepathy));
        return () => store.finish('customRingtoneFile');
      },
    };
    for (final MapEntry(key: what, value: change) in slowChanges.entries) {
      testWidgets('hold the window open for $what',
          (WidgetTester tester) async {
        useScratchSupportDirectory();
        await start(tester);
        store.parking = false;
        final void Function() finish = change();
        await tester.pump();

        await windowEvent(tester, 'close');
        expect(windowMethods(), isNot(contains('close')));

        store.parking = false;
        finish();
        // The stored ringtone is deleted from the disk, which takes real time.
        for (int i = 0; i < 500 && windowMethods().last != 'close'; i++) {
          await tester.runAsync(
              () => Future<void>.delayed(const Duration(milliseconds: 5)));
          await tester.pump();
        }
        expect(windowMethods().last, 'close');
      });
    }

    testWidgets('hold the window open for a new room too',
        (WidgetTester tester) async {
      final _SlowKeychain keychain = _SlowKeychain();
      await startApp(tester, settings: (MockApp app) async {
        final ProfilesController profiles =
            _PresetProfiles(app.options, storage: keychain, sessionOnly: false);
        profiles.addRoom('Friday Retro', <String>['peer-ada']);
        return <SingleChildWidget>[
          ChangeNotifierProvider<ProfilesController>.value(value: profiles),
        ];
      });

      await windowEvent(tester, 'close');
      expect(windowMethods(), isNot(contains('close')));

      keychain.disk.complete();
      await tester.pump();
      expect(keychain.records.values.single, contains('Friday Retro'));
      expect(windowMethods().last, 'close');
    });

    testWidgets('do not hold it open for longer than three seconds',
        (WidgetTester tester) async {
      await start(tester);
      unawaited(audio.updateOutputVolume(3));

      await windowEvent(tester, 'close');
      await tester.pump(const Duration(milliseconds: 2900));
      expect(windowMethods(), isNot(contains('close')));
      await tester.pump(const Duration(milliseconds: 200));
      expect(windowMethods().last, 'close');
    });

    testWidgets('do not hold back a second close', (WidgetTester tester) async {
      await start(tester);
      unawaited(audio.updateOutputVolume(3));

      await windowEvent(tester, 'close');
      expect(windowMethods(), isNot(contains('close')));
      await windowEvent(tester, 'close');
      expect(windowMethods().last, 'close');
      await tester.pump(const Duration(seconds: 3));
    });
  });

  testWidgets('a second close does not wait for a shutdown that hangs',
      (WidgetTester tester) async {
    await startApp(tester);
    telepathy.shuttingDown = Completer<void>();

    await windowEvent(tester, 'close');
    await windowEvent(tester, 'close');

    expect(telepathy.calls, <String>['shutdown']);
    expect(windowMethods().last, 'close');
  });

  testWidgets('a minimized window pauses the statistics until it is back',
      (WidgetTester tester) async {
    await startApp(tester);

    await windowEvent(tester, 'minimize');
    expect(telepathy.calls, <String>['pause']);
    await windowEvent(tester, 'restore');
    expect(telepathy.calls, <String>['pause', 'resume']);
    await windowEvent(tester, 'minimize');
    await windowEvent(tester, 'maximize');
    expect(telepathy.calls, <String>['pause', 'resume', 'pause', 'resume']);
  });

  testWidgets(
      'a phone app that returns to the front dials the sessions it lost',
      (WidgetTester tester) async {
    final FakeContact ines =
        FakeContact(id: 'ines', contactNickname: 'Ines', peerId: 'peer-ines');
    final FakeContact omar =
        FakeContact(id: 'omar', contactNickname: 'Omar', peerId: 'peer-omar');
    late final StateController state;
    await startApp(tester, settings: (MockApp app) async {
      state = app.state;
      final ProfilesController profiles =
          _PresetProfiles(app.options, sessionOnly: false);
      profiles.contacts[ines.id()] = ines;
      profiles.contacts[omar.id()] = omar;
      return <SingleChildWidget>[
        ChangeNotifierProvider<ProfilesController>.value(value: profiles),
      ];
    });
    state
      ..updateSession((ines.peerId(), const SessionStatus.inactive()))
      ..updateSession((
        omar.peerId(),
        const SessionStatus.connected(relayed: true, remoteAddress: 'euc1-1')
      ));

    for (final AppLifecycleState state in <AppLifecycleState>[
      AppLifecycleState.inactive,
      AppLifecycleState.hidden,
      AppLifecycleState.paused,
      AppLifecycleState.hidden,
      AppLifecycleState.inactive,
    ]) {
      tester.binding.handleAppLifecycleStateChanged(state);
    }
    expect(telepathy.calls, isEmpty);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);

    expect(telepathy.calls, <String>['dial Ines']);
  },
      variant: const TargetPlatformVariant(
          <TargetPlatform>{TargetPlatform.android, TargetPlatform.iOS}));

  group('the service that keeps a call alive behind another app', () {
    const MethodChannel channel = MethodChannel('telepathy/call');
    final FakeContact ines =
        FakeContact(id: 'ines', contactNickname: 'Ines', peerId: 'peer-ines');
    late List<String> service;
    late StateController state;

    /// The pause after a call, in which the app starts no other.
    const Duration pauseAfterCall = Duration(seconds: 1);

    Future<void> start(WidgetTester tester) async {
      service = <String>[];
      tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(channel,
          (MethodCall call) async {
        service.add(call.method);
        return null;
      });
      addTearDown(() => tester.binding.defaultBinaryMessenger
          .setMockMethodCallHandler(channel, null));
      await startApp(tester, settings: (MockApp app) async {
        state = app.state;
        return <SingleChildWidget>[];
      });
    }

    testWidgets('runs on Android from the start of a call until its end',
        (WidgetTester tester) async {
      await start(tester);
      expect(service, isEmpty);

      state.setPendingContact(ines);
      state.promotePendingCall();
      state.setStatus('Active');
      expect(service, <String>['start']);

      state.endOfCall();
      expect(service, <String>['start', 'stop']);
      await tester.pump(pauseAfterCall);
    }, variant: TargetPlatformVariant.only(TargetPlatform.android));

    testWidgets('runs for a room too', (WidgetTester tester) async {
      await start(tester);

      state.setPendingRoom(Room(
          id: 'retro',
          nickname: 'Friday Retro',
          peerIds: <String>['peer-ada']));
      expect(service, <String>['start']);

      state.endOfCall();
      expect(service, <String>['start', 'stop']);
      await tester.pump(pauseAfterCall);
    }, variant: TargetPlatformVariant.only(TargetPlatform.android));

    testWidgets('is not asked for where there is none',
        (WidgetTester tester) async {
      await start(tester);

      state.setPendingContact(ines);
      state.endOfCall();
      await tester.pump(pauseAfterCall);

      expect(service, isEmpty);
    },
        variant: const TargetPlatformVariant(
            <TargetPlatform>{TargetPlatform.iOS, TargetPlatform.linux}));
  });

  testWidgets('window events after the app is gone are ignored',
      (WidgetTester tester) async {
    await startApp(tester);
    await tester.pumpWidget(const SizedBox.shrink());

    await windowEvent(tester, 'minimize');
    await windowEvent(tester, 'close');

    expect(telepathy.calls, isEmpty);
    expect(tester.takeException(), isNull);
  });

  testWidgets('a start with nothing to report opens no dialog',
      (WidgetTester tester) async {
    await startApp(tester);

    expect(find.text('Custom Ringtone Removed'), findsNothing);
    expect(find.text('Custom Ringtone Unavailable'), findsNothing);
    expect(find.text('Noise Suppression Model Unavailable'), findsNothing);
    expect(find.text("Profiles Won't Be Saved"), findsNothing);
    expect(find.text('Update Available'), findsNothing);
  });

  testWidgets('a ringtone that could not be read is reported as kept',
      (WidgetTester tester) async {
    await startApp(tester, ringtoneUnread: true);

    expect(find.text('Custom Ringtone Unavailable'), findsOneWidget);
    expect(find.text('Custom Ringtone Removed'), findsNothing);
  });

  testWidgets('a noise suppression model that could not be used is reported',
      (WidgetTester tester) async {
    await startApp(tester, denoiseModelRefused: true);

    expect(find.text('Noise Suppression Model Unavailable'), findsOneWidget);
  });

  group('at startup', () {
    /// Answers the release lookup with [tag] as the latest version.
    Future<void> startWithLatestRelease(WidgetTester tester, String tag,
        {required bool automaticUpdateChecks,
        bool sessionOnly = false,
        bool ringtoneLost = false}) {
      PackageInfo.setMockInitialValues(
        appName: 'Telepathy',
        packageName: 'telepathy',
        version: '1.4.0',
        buildNumber: '1',
        buildSignature: '',
      );
      return http.runWithClient(
        () => startApp(tester,
            automaticUpdateChecks: automaticUpdateChecks,
            sessionOnly: sessionOnly,
            ringtoneLost: ringtoneLost),
        () => MockClient((http.Request request) async =>
            http.Response(jsonEncode(<String, String>{'tag_name': tag}), 200)),
      );
    }

    testWidgets('a newer release is announced', (WidgetTester tester) async {
      await startWithLatestRelease(tester, 'v1.5.0',
          automaticUpdateChecks: true);

      expect(find.text('Update Available'), findsOneWidget);
      expect(find.textContaining('1.5.0 is available'), findsOneWidget);
    });

    testWidgets('profiles that will not be saved are announced before the rest',
        (WidgetTester tester) async {
      await startWithLatestRelease(tester, 'v1.5.0',
          automaticUpdateChecks: true, sessionOnly: true, ringtoneLost: true);

      expect(find.text("Profiles Won't Be Saved"), findsOneWidget);
      expect(find.text('Custom Ringtone Removed'), findsNothing);
      expect(find.text('Update Available'), findsNothing);

      await tester.tap(find.text('OK'));
      await settle(tester);
      expect(find.text("Profiles Won't Be Saved"), findsNothing);
      expect(find.text('Custom Ringtone Removed'), findsOneWidget);
      expect(find.text('Update Available'), findsOneWidget);
    });

    testWidgets('nothing follows the warning when the app closes over it',
        (WidgetTester tester) async {
      await startWithLatestRelease(tester, 'v1.5.0',
          automaticUpdateChecks: true, sessionOnly: true);
      expect(find.text("Profiles Won't Be Saved"), findsOneWidget);

      await tester.pumpWidget(const SizedBox.shrink());
      await settle(tester);

      expect(tester.takeException(), isNull);
    });

    testWidgets('the installed release is not announced',
        (WidgetTester tester) async {
      await startWithLatestRelease(tester, 'v1.4.0',
          automaticUpdateChecks: true);

      expect(find.text('Update Available'), findsNothing);
    });

    testWidgets('nothing is looked up when update checks are off',
        (WidgetTester tester) async {
      await startWithLatestRelease(tester, 'v1.5.0',
          automaticUpdateChecks: false);

      expect(find.text('Update Available'), findsNothing);
    });
  });
}
