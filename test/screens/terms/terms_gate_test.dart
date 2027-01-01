import 'dart:async';
import 'dart:convert';

import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/app/app.dart';
import 'package:telepathy/screens/terms/terms.dart';
import 'package:telepathy/screens/terms/privacy_notice.dart';
import 'package:telepathy/screens/terms/terms_gate.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:url_launcher_platform_interface/link.dart';
import 'package:url_launcher_platform_interface/url_launcher_platform_interface.dart';

import '../../support/app_shell_harness.dart';
import '../../support/control_finders.dart';
import '../../support/mock_app.dart';
import '../../ui/support.dart';

final class _Disk extends InMemorySharedPreferencesAsync {
  _Disk() : super.empty();

  Completer<void>? writing;

  @override
  Future<bool> setString(
      String key, String value, SharedPreferencesOptions options) async {
    if (key == 'termsAcceptance') await writing?.future;
    return super.setString(key, value, options);
  }
}

class _Browser extends UrlLauncherPlatform {
  final opened = <String>[];

  @override
  LinkDelegate? get linkDelegate => null;

  @override
  Future<bool> launchUrl(String url, LaunchOptions options) async {
    opened.add(url);
    return true;
  }
}

void main() {
  setUpAll(loadNunito);
  late _Disk disk;
  late SharedPreferencesAsync options;
  late _Browser browser;
  late List<bool> starts;

  setUp(() {
    disk = _Disk();
    SharedPreferencesAsyncPlatform.instance = disk;
    options = SharedPreferencesAsync();
    starts = [];
    final previous = UrlLauncherPlatform.instance;
    browser = _Browser();
    UrlLauncherPlatform.instance = browser;
    addTearDown(() {
      SharedPreferencesAsyncPlatform.instance = null;
      UrlLauncherPlatform.instance = previous;
    });
  });

  Future<void> launch(WidgetTester tester, {bool offline = false}) async {
    await tester.pumpWidget(TermsGate(
      key: UniqueKey(),
      options: options,
      startOffline: offline,
      start: (privacyChanged) async {
        starts.add(privacyChanged);
        return const SizedBox.shrink();
      },
    ));
    await tester.pumpAndSettle();
  }

  final agree = find.text('Agree and continue');

  testWidgets('hover highlights only the pointed link without shifting it',
      (tester) async {
    await launch(tester);
    final terms = find.text('Terms of Service');
    final privacy = find.text('Privacy Policy');
    final bounds = tester.getRect(terms);
    Color? color(Finder label) => tester.widget<Text>(label).style?.color;
    final resting = color(terms);
    final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
    await mouse.addPointer();
    addTearDown(mouse.removePointer);

    await mouse.moveTo(bounds.center);
    await tester.pumpAndSettle();
    expect(color(terms), isNot(resting));
    expect(color(privacy), resting);
    expect(tester.getRect(terms), bounds);

    await mouse.moveTo(tester.getCenter(privacy));
    await tester.pumpAndSettle();
    expect(color(terms), resting);
    expect(color(privacy), isNot(resting));
    expect(browser.opened, isEmpty);
  });

  testWidgets('closing stays offline, agreeing once survives a restart',
      (tester) async {
    await launch(tester);
    expect(agree, findsOneWidget);
    await tester.pumpWidget(const SizedBox.shrink());
    expect(starts, isEmpty);
    expect(await options.getString('termsAcceptance'), isNull);
    await launch(tester);
    await tester.tap(agree);
    await tester.pumpAndSettle();
    expect(starts, [false]);
    final record = jsonDecode((await options.getString('termsAcceptance'))!);
    expect(record['version'], Terms.version);
    expect(DateTime.parse(record['acceptedAt']).isUtc, isTrue);
    await launch(tester);
    expect(starts, [false, false]);
    expect(agree, findsNothing);
    await options.remove('termsAcceptance');
    await launch(tester);
    expect(agree, findsOneWidget);
    expect(starts, hasLength(2));
  });

  testWidgets('old terms or a damaged record require agreement',
      (tester) async {
    for (final record in [
      jsonEncode(
          {'version': '2025-01-01', 'acceptedAt': '2025-01-02T00:00:00.000Z'}),
      jsonEncode({'version': Terms.version, 'acceptedAt': 'invalid'}),
      jsonEncode({'version': Terms.version}),
      'broken',
    ]) {
      await options.setString('termsAcceptance', record);
      await launch(tester);
      expect(agree, findsOneWidget);
      expect(starts, isEmpty);
    }
  });

  testWidgets('a failed write stays offline and can be retried',
      (tester) async {
    disk.writing = Completer<void>();
    await launch(tester);
    await tester.tap(agree);
    await tester.pump();
    expect(find.text('Saving…'), findsOneWidget);
    expect(starts, isEmpty);
    disk.writing!.completeError(PlatformException(code: 'no-space'));
    await tester.pumpAndSettle();
    expect(find.textContaining('Could not save'), findsOneWidget);
    expect(starts, isEmpty);
    disk.writing = null;
    await tester.tap(agree);
    await tester.pumpAndSettle();
    expect(starts, [false]);
  });

  testWidgets('Mac App Store defers the terms until Go online', (tester) async {
    await launch(tester, offline: true);
    expect(agree, findsNothing);
    expect(starts, isEmpty);
    await tester.tap(find.text('Go online'));
    await tester.pumpAndSettle();
    expect(agree, findsOneWidget);
    expect(starts, isEmpty);
    await tester.tap(agree);
    await tester.pumpAndSettle();
    expect(starts, [false]);
    await launch(tester, offline: true);
    expect(find.text('Go online'), findsNothing);
    expect(starts, [false, false]);
  });

  testWidgets(
      'keyboard reaches links before consent at twice normal size on a phone',
      (tester) async {
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(320, 568);
    tester.platformDispatcher.textScaleFactorTestValue = 2;
    addTearDown(tester.view.reset);
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    await launch(tester);
    expect(Focus.of(tester.element(find.text('Welcome to Telepathy'))).hasFocus,
        isTrue);
    for (final label in [
      'Terms of Service',
      'Privacy Policy',
      'Agree and continue'
    ]) {
      await tester.sendKeyEvent(LogicalKeyboardKey.tab);
      await tester.pumpAndSettle();
      expect(Focus.of(tester.element(find.text(label))).hasFocus, isTrue);
      expect(find.text(label).hitTestable(), findsOneWidget);
      if (label == 'Agree and continue') {
        expect(tester.getSemantics(buttonOf(agree)),
            isSemantics(isButton: true, hasTapAction: true));
      } else {
        expect(tester.getSemantics(find.text(label)),
            isSemantics(isLink: true, hasTapAction: true));
      }
      expect(starts, isEmpty);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pumpAndSettle();
    }
    expect(browser.opened, [
      'https://telepathy.nexus/terms',
      'https://telepathy.nexus/privacy/policy'
    ]);
    expect(starts, [false]);
  });

  testWidgets('large text keeps the policy and dismissal keyboard accessible',
      (tester) async {
    tester.platformDispatcher.textScaleFactorTestValue = 2;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    final navigator = GlobalKey<NavigatorState>();
    await pumpInShell(tester, const SizedBox.shrink(),
        navigatorKey: navigator, size: const Size(320, 568));
    final closed = showTpDialog<void>(
      context: navigator.currentContext!,
      builder: (_) => const PrivacyNotice(),
    );
    await tester.pumpAndSettle();

    final title = find.text('Privacy Policy updated');
    expect(Focus.of(tester.element(title)).hasFocus, isTrue);
    expect(
        find.textContaining('No action needed').hitTestable(), findsOneWidget);
    await tester.sendKeyEvent(LogicalKeyboardKey.tab);
    await tester.pumpAndSettle();
    final policy = find.text('Read policy');
    expect(Focus.of(tester.element(policy)).hasFocus, isTrue);
    expect(
        tester.getSemantics(policy),
        isSemantics(
            isLink: true, hasTapAction: true, label: 'Read Privacy Policy'));
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();
    expect(browser.opened, ['https://telepathy.nexus/privacy/policy']);

    await tester.sendKeyEvent(LogicalKeyboardKey.tab);
    await tester.pumpAndSettle();
    expect(Focus.of(tester.element(find.text('Close'))).hasFocus, isTrue);
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();
    expect(title, findsNothing);
    await closed;
  });

  testWidgets('a privacy update shows one notice and keeps the agreement',
      (tester) async {
    const channel = MethodChannel('window_manager');
    final messenger = tester.binding.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(channel, (call) async => null);
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    final app = await MockApp.create('empty');
    await app.preferences.updateAutomaticUpdateChecks(false);
    final terms = Terms(app.options);
    await terms.accept();
    final record = await app.options.getString('termsAcceptance');
    await app.options.setString('privacyNotice', '2025-01-01');
    await tester.pumpWidget(TermsGate(
      options: app.options,
      start: (changed) async => MultiProvider(
          providers: app.providers,
          child: TelepathyApp(privacyChanged: changed)),
    ));
    await settle(tester);
    expect(agree, findsNothing);
    expect(find.text('Privacy Policy updated'), findsOneWidget);
    await tester.tap(find.text('Read policy'));
    await tester.tap(find.text('Close'));
    await tester.pumpAndSettle();
    expect(await terms.status(), TermsStatus.current);
    expect(await app.options.getString('termsAcceptance'), record);
    await openSettings(tester);
    for (final label in [
      'Terms of Service',
      'Privacy Policy',
      'chander@telepathy.nexus'
    ]) {
      expect(tester.getSemantics(find.text(label)),
          isSemantics(isLink: true, hasTapAction: true));
      await tester.tap(find.text(label));
      await tester.pump();
    }
    expect(browser.opened, [
      'https://telepathy.nexus/privacy/policy',
      'https://telepathy.nexus/terms',
      'https://telepathy.nexus/privacy/policy',
      'mailto:chander@telepathy.nexus',
    ]);
  });
}
