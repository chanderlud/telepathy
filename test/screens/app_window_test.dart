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
import 'package:shared_preferences/shared_preferences.dart';
import 'package:telepathy/app.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/models/index.dart';

import '../support/mock_app.dart';

/// The mock backend, recording what the window asks of it.
class _WindowTelepathy extends MockAppTelepathy {
  _WindowTelepathy({required super.stateController});

  final List<String> calls = <String>[];

  /// Holds a shutdown open until it is completed.
  Completer<void>? shuttingDown;

  @override
  void pauseStatistics() => calls.add('pause');

  @override
  void resumeStatistics() => calls.add('resume');

  @override
  Future<void> shutdown() async {
    calls.add('shutdown');
    await shuttingDown?.future;
  }
}

/// The profiles after secure storage could not be opened. Reaching that state
/// takes the Rust core, which makes the keys of the temporary profile.
class _SessionOnlyProfiles extends ProfilesController {
  _SessionOnlyProfiles(SharedPreferencesAsync options)
      : super(storage: const FlutterSecureStorage(), options: options) {
    profiles = <String, Profile>{
      'temporary': Profile(
        id: 'temporary',
        nickname: 'Default',
        peerId: 'peer-temporary',
        keypair: List<int>.filled(ProfilesController.identityKeyLength, 1),
        contacts: <String, Contact>{},
        rooms: <String, Room>{},
      ),
    };
  }

  @override
  bool get isSessionOnly => true;
}

const MethodChannel _windowChannel = MethodChannel('window_manager');

void main() {
  /// What the app asked of the window, such as `close`.
  late List<MethodCall> window;
  late _WindowTelepathy telepathy;

  /// Holds the window's answers until it is completed.
  Completer<void>? windowAnswer;

  Future<void> startApp(WidgetTester tester,
      {bool automaticUpdateChecks = false,
      bool sessionOnly = false,
      bool ringtoneLost = false}) async {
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
    telepathy = _WindowTelepathy(stateController: app.state);

    await tester.pumpWidget(MultiProvider(
      providers: [
        ...app.providers,
        if (sessionOnly)
          ChangeNotifierProvider<ProfilesController>(
              create: (_) => _SessionOnlyProfiles(app.options)),
        Provider<Telepathy>.value(value: telepathy),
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
    expect(find.text("Profiles Won't Be Saved"), findsNothing);
    expect(find.text('Update Available'), findsNothing);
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
