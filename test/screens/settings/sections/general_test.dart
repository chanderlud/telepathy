import 'dart:async';
import 'dart:convert';
import 'dart:ui' show PointerDeviceKind, Tristate;

import 'package:flutter/semantics.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:package_info_plus/package_info_plus.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/screens/settings/sections/general.dart';
import 'package:telepathy/ui/ui.dart';

import '../../../support/control_finders.dart';
import '../../../support/test_page.dart';
import '../../../ui/support.dart';

void main() {
  setUpAll(loadNunito);

  setUp(() {
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
    PackageInfo.setMockInitialValues(
      appName: 'Telepathy',
      packageName: 'io.github.chanderlud.telepathy',
      version: '2.8.1',
      buildNumber: '41',
      buildSignature: '',
    );
  });

  tearDown(() {
    SharedPreferencesAsyncPlatform.instance = null;
  });

  for (final width in [350.0, 650.0]) {
    testWidgets('legal links have equal tap heights at width $width',
        (tester) async {
      await _pumpGeneralSettings(tester, width: width);
      await tester.pumpAndSettle();
      double height(String label) =>
          tester.getSemantics(find.text(label)).rect.height;
      final rowHeight = height('Terms of Service');
      expect(rowHeight, greaterThanOrEqualTo(TpDensity.minTouchTarget));
      expect(height('Privacy Policy'), rowHeight);
      expect(height('Contact us'), rowHeight);
      expect(
          find.text('chander@telepathy.nexus').hitTestable(), findsOneWidget);
    });
  }

  final copy = findSemanticsOwner((data) =>
      data.flagsCollection.isButton && data.tooltip == 'Copy email address');

  testWidgets('the copy icon and email link highlight independently',
      (tester) async {
    await _pumpGeneralSettings(tester);
    await tester.pumpAndSettle();
    final email = find.text('chander@telepathy.nexus');
    Color? emailColor() => tester.widget<Text>(email).style?.color;
    Color? copyColor() => tester
        .widget<TpIcon>(
            find.descendant(of: copy, matching: find.byType(TpIcon)))
        .color;
    final idleEmail = emailColor();
    final idleCopy = copyColor();
    final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
    await mouse.addPointer();
    addTearDown(mouse.removePointer);

    await mouse.moveTo(tester.getCenter(email));
    await tester.pumpAndSettle();
    final highlight = emailColor();
    expect(highlight, isNot(idleEmail));
    expect(copyColor(), idleCopy);

    await mouse.moveTo(tester.getCenter(copy));
    await tester.pumpAndSettle();
    expect(emailColor(), idleEmail);
    expect(copyColor(), highlight);
  });

  testWidgets('copy email uses the plain address and reports clipboard errors',
      (tester) async {
    tester.platformDispatcher.textScaleFactorTestValue = 2;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    final messenger = tester.binding.defaultBinaryMessenger;
    final writes = <Object?>[];
    messenger.setMockMethodCallHandler(SystemChannels.platform, (call) async {
      if (call.method == 'Clipboard.setData') {
        if (writes.isNotEmpty) throw PlatformException(code: 'denied');
        writes.add(call.arguments['text']);
      }
      return null;
    });
    addTearDown(() =>
        messenger.setMockMethodCallHandler(SystemChannels.platform, null));

    await _pumpGeneralSettings(tester);
    await tester.ensureVisible(find.text('Contact us'));
    await tester.pumpAndSettle();
    expect(tester.getSemantics(find.text('Contact us')),
        isSemantics(isLink: true, hasTapAction: true));
    await tester.tap(copy);
    await tester.pumpAndSettle();
    expect(writes, ['chander@telepathy.nexus']);
    expect(find.text('Email address copied'), findsOneWidget);

    await tester.pump(TpToast.defaultDuration);
    await tester.pumpAndSettle();
    await tester.tap(copy);
    await tester.pumpAndSettle();
    expect(find.text('Could not copy email address'), findsOneWidget);
    expect(find.text('Email address copied'), findsNothing);
    await tester.pump(TpToast.defaultDuration);
    await tester.pumpAndSettle();
  });

  testWidgets('a failed update check shows a 4 s toast and re-enables checks',
      (WidgetTester tester) async {
    await _pumpGeneralSettings(tester);

    await tester.tap(buttonOf(find.text('Check for updates')));

    const String notice = 'Could not check for updates. Please try again.';
    // The test binding answers every HTTP request with status 400. Real time
    // passes only inside runAsync, and pumping outside it keeps the toast's
    // timer on the test clock.
    for (int i = 0; i < 50 && find.text(notice).evaluate().isEmpty; i++) {
      await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 20)));
      await tester.pump();
    }

    expect(find.text(notice), findsOneWidget);
    expect(find.text('Checking for updates...'), findsNothing);
    expect(tester.getSemantics(buttonOf(find.text('Check for updates'))),
        isEnabledControl(true));

    await tester.pump(const Duration(milliseconds: 3500));
    expect(find.text(notice), findsOneWidget);
    await tester.pump(const Duration(milliseconds: 600));
    await tester.pumpAndSettle();
    expect(find.text(notice), findsNothing);
  });

  group('Check for updates, with the latest release', () {
    /// Presses the button while the release lookup answers with [tag] once
    /// [answer] completes.
    Future<void> check(
        WidgetTester tester, String tag, Completer<void> answer) {
      return http.runWithClient(() async {
        await _pumpGeneralSettings(tester);
        await tester.tap(buttonOf(find.text('Check for updates')));
        await tester.pump();
      },
          () => MockClient((http.Request request) async {
                await answer.future;
                return http.Response(
                    jsonEncode(<String, String>{'tag_name': tag}), 200);
              }));
    }

    testWidgets('newer than the app, announces it',
        (WidgetTester tester) async {
      final Completer<void> answer = Completer<void>();
      await check(tester, 'v2.9.0', answer);
      expect(find.text('Checking for updates...'), findsOneWidget);
      expect(
          tester.getSemantics(buttonOf(find.text('Checking for updates...'))),
          isEnabledControl(false),
          reason: 'one lookup at a time');

      answer.complete();
      await tester.pumpAndSettle();

      expect(find.text('Update Available'), findsOneWidget);
      expect(find.textContaining('2.9.0 is available'), findsOneWidget);
      expect(find.text('Telepathy is up to date.'), findsNothing);
      expect(find.text('Checking for updates...'), findsNothing);
    });

    testWidgets('the same as the app, says it is up to date',
        (WidgetTester tester) async {
      final Completer<void> answer = Completer<void>()..complete();
      await check(tester, 'v2.8.1', answer);
      await tester.pump();

      expect(find.text('Telepathy is up to date.'), findsOneWidget);
      expect(find.text('Update Available'), findsNothing);
      await tester.pump(const Duration(seconds: 4));
      await tester.pumpAndSettle();
      expect(find.text('Telepathy is up to date.'), findsNothing);
    });

    testWidgets('answered after the page closed, shows nothing',
        (WidgetTester tester) async {
      final Completer<void> answer = Completer<void>();
      await check(tester, 'v2.9.0', answer);

      await tester.pumpWidget(const SizedBox.shrink());
      answer.complete();
      await tester.pumpAndSettle();

      expect(tester.takeException(), isNull);
      expect(find.text('Update Available'), findsNothing);
    });
  });

  testWidgets('primary color field rejects invalid hex and applies valid hex',
      (WidgetTester tester) async {
    final interfaceController = await _pumpGeneralSettings(tester);
    final Finder field = textFieldLabelled('Primary Color');

    await tester.enterText(field, '#ff12g4');
    await tester.pump();
    final Text error = tester.widget<Text>(find.text('Invalid hex color'));
    expect(error.style?.color, TpThemeData.dark().colors.dangerText);
    expect(interfaceController.primaryColor, TpColors.defaultAccent.toARGB32());

    await tester.enterText(field, '#ff1e88e5');
    await tester.pump();
    expect(find.text('Invalid hex color'), findsNothing);
    expect(interfaceController.primaryColor, 0xff1e88e5);

    await tester.tap(buttonOf(find.text('Revert primary color to default')));
    await tester.pump();
    expect(interfaceController.primaryColor, TpColors.defaultAccent.toARGB32());
    expect(find.text('#ff5538e5'), findsOneWidget);
  });

  testWidgets('a six-digit color is opaque, and a partly typed one is refused',
      (WidgetTester tester) async {
    final interfaceController = await _pumpGeneralSettings(tester);
    final Finder field = textFieldLabelled('Primary Color');

    await tester.enterText(field, '#1E88e5');
    await tester.pump();
    expect(find.text('Invalid hex color'), findsNothing);
    expect(interfaceController.primaryColor, 0xff1e88e5);

    // Each of these would otherwise be a color with no opacity, or none of
    // the 32 bits a color has.
    for (final String entry in <String>[
      '#1e88e',
      '#f',
      '',
      '#',
      '#ff1e88e5a',
      '-1e88e5',
      '#1e 88e5',
    ]) {
      await tester.enterText(field, entry);
      await tester.pump();
      expect(find.text('Invalid hex color'), findsOneWidget, reason: entry);
      expect(interfaceController.primaryColor, 0xff1e88e5, reason: entry);
    }

    await tester.enterText(field, '#f80');
    await tester.pump();
    expect(find.text('Invalid hex color'), findsNothing);
    expect(interfaceController.primaryColor, 0xffff8800,
        reason: 'three digits are the short form of six');

    await tester.enterText(field, '801e88e5');
    await tester.pump();
    expect(find.text('Invalid hex color'), findsNothing);
    expect(interfaceController.primaryColor, 0x801e88e5,
        reason: 'eight digits carry their own opacity');
  });

  testWidgets('the stored color is shown with all of its eight digits',
      (WidgetTester tester) async {
    for (final (int color, String text) in <(int, String)>[
      (0xff1e88e5, '#ff1e88e5'),
      (0x0a1e88e5, '#0a1e88e5'),
      (0x00000012, '#00000012'),
    ]) {
      await SharedPreferencesAsync().setInt('primaryColor', color);
      await _pumpGeneralSettings(tester);
      expect(
          tester
              .widget<EditableText>(textFieldLabelled('Primary Color'))
              .controller
              .text,
          text);
      await tester.pumpWidget(const SizedBox());
    }
  });

  testWidgets('reverting an invalid primary color clears its error',
      (WidgetTester tester) async {
    final interfaceController = await _pumpGeneralSettings(tester);
    final Finder field = textFieldLabelled('Primary Color');

    // A CSS color name is not a hex value.
    await tester.enterText(field, 'rebeccapurple');
    await tester.pump();
    expect(find.text('Invalid hex color'), findsOneWidget);

    await tester.tap(buttonOf(find.text('Revert primary color to default')));
    await tester.pump();
    expect(find.text('Invalid hex color'), findsNothing,
        reason: 'the field holds the valid default again');
    expect(tester.widget<EditableText>(field).controller.text, '#ff5538e5');
    expect(interfaceController.primaryColor, TpColors.defaultAccent.toARGB32());
  });

  testWidgets('update-on-launch switch is named and persists its value',
      (WidgetTester tester) async {
    await _pumpGeneralSettings(tester);
    final Finder toggle = findSemanticsOwner(
      (SemanticsData data) =>
          data.flagsCollection.isToggled != Tristate.none &&
          data.label == 'Check for updates on launch',
      description: 'update-on-launch switch',
    );
    final PreferencesController preferences =
        Provider.of<PreferencesController>(tester.element(toggle),
            listen: false);
    final bool initial = preferences.automaticUpdateChecks;

    await tester.tap(toggle);
    await tester.pumpAndSettle();

    expect(preferences.automaticUpdateChecks, !initial);
    expect(tester.getSemantics(toggle),
        isSemantics(isToggled: !initial, hasToggledState: true));
    expect(await SharedPreferencesAsync().getBool('automaticUpdateChecks'),
        !initial);
  });
}

Future<InterfaceController> _pumpGeneralSettings(WidgetTester tester,
    {double width = 650}) async {
  final options = SharedPreferencesAsync();
  final interfaceController = InterfaceController(options: options);
  await interfaceController.init();
  final preferencesController = PreferencesController(options: options);
  await preferencesController.init();

  await pumpPageInShell(
    tester,
    SingleChildScrollView(
      child: GeneralSettings(constraints: BoxConstraints(maxWidth: width)),
    ),
    size: const Size(900, 700),
    providers: [
      ChangeNotifierProvider<InterfaceController>.value(
        value: interfaceController,
      ),
      ChangeNotifierProvider<PreferencesController>.value(
        value: preferencesController,
      ),
    ],
  );
  return interfaceController;
}
