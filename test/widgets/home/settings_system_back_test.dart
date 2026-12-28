import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/screens/settings/header.dart';
import 'package:telepathy/screens/settings/view.dart';

import '../../support/mock_app.dart';
import '../../support/control_finders.dart';
import 'support/layout_harness.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUpAll(Harness.loadAppFont);

  final TargetPlatformVariant android =
      TargetPlatformVariant.only(TargetPlatform.android);

  /// Boots the app and opens Settings from the gear button.
  Future<void> openSettingsPage(WidgetTester tester) async {
    final MockApp app = await MockApp.create('demo');
    await app.pump(tester);
    await openSettings(tester);
    expect(find.byType(SettingsPage), findsOneWidget);
  }

  Future<void> showNetworking(WidgetTester tester) async {
    await tester.tap(find.text('Networking'));
    await settle(tester);
    expect(find.text('Use Custom Relays'), findsOneWidget);
  }

  /// Types a listen port into the Networking form without saving it.
  Future<void> typeListenPort(WidgetTester tester, String port) async {
    await tester.enterText(textFieldLabelled('Listen Port'), port);
    await tester.pump();
    expect(buttonOf(find.text('Save Changes')), findsOneWidget,
        reason: 'the form has unsaved changes');
  }

  /// Delivers the system back button to the app.
  Future<void> pressSystemBack(WidgetTester tester) async {
    await tester.binding.handlePopRoute();
    await settle(tester);
  }

  void expectSettingsOpen() {
    expect(find.byType(SettingsPage), findsOneWidget);
    expect(find.text('Ada Lovelace'), findsNothing,
        reason: 'the home page is covered by Settings');
  }

  void expectBackOnHome() {
    expect(find.byType(SettingsPage), findsNothing);
    expect(find.text('Ada Lovelace'), findsOneWidget,
        reason: 'the home page is showing again');
  }

  testWidgets(
      'system back with an unsaved listen port asks first, and Cancel keeps '
      'the page and the change', (WidgetTester tester) async {
    await openSettingsPage(tester);
    await showNetworking(tester);
    await typeListenPort(tester, '40199');

    await pressSystemBack(tester);

    expectSettingsOpen();
    expect(find.text('Unsaved Changes'), findsOneWidget);
    expect(
        find.text('You have unsaved changes. Are you sure you want to leave?'),
        findsOneWidget);

    await tester.tap(buttonOf(find.text('Cancel')));
    await settle(tester);

    expect(find.text('Unsaved Changes'), findsNothing);
    expectSettingsOpen();
    expect(
        tester
            .widget<EditableText>(textFieldLabelled('Listen Port'))
            .controller
            .text,
        '40199',
        reason: 'the unsaved port is still in the form');
    expect(buttonOf(find.text('Save Changes')), findsOneWidget);
  }, variant: android);

  testWidgets(
      'system back with an unsaved relay asks first, and Leave closes '
      'Settings', (WidgetTester tester) async {
    await openSettingsPage(tester);
    await showNetworking(tester);
    await tester.tap(toggleIn(find.ancestor(
      of: find.text('Use Custom Relays'),
      matching: find.byType(Row),
    )));
    await settle(tester);
    await tester.enterText(
        textFieldLabelled('Relay URLs'), 'https://relay.telepathy.example');
    await tester.pump();
    expect(buttonOf(find.text('Save Changes')), findsOneWidget,
        reason: 'the form has unsaved changes');

    await pressSystemBack(tester);

    expect(find.text('Unsaved Changes'), findsOneWidget);
    expectSettingsOpen();

    await tester.tap(buttonOf(find.text('Leave')));
    await settle(tester);

    expect(find.text('Unsaved Changes'), findsNothing);
    expectBackOnHome();
  }, variant: android);

  testWidgets(
      'on a phone-sized screen system back asks first, and Leave closes '
      'Settings', (WidgetTester tester) async {
    final MockApp app = await MockApp.create('demo');
    await app.pump(tester, size: narrowCanvas);
    await openSettings(tester);
    // The section menu is behind the hamburger button at this width.
    await tester.tap(svgAsset('HamburgerClosed.svg'));
    await settle(tester);
    await showNetworking(tester);
    await typeListenPort(tester, '40199');

    await pressSystemBack(tester);

    expectSettingsOpen();
    expect(find.text('Unsaved Changes'), findsOneWidget);

    await tester.tap(buttonOf(find.text('Leave')));
    await settle(tester);

    expect(find.text('Unsaved Changes'), findsNothing);
    expectBackOnHome();
  }, variant: android);

  testWidgets(
      'system back on the open confirmation closes only the confirmation',
      (WidgetTester tester) async {
    await openSettingsPage(tester);
    await showNetworking(tester);
    await typeListenPort(tester, '40199');

    await pressSystemBack(tester);
    expect(find.text('Unsaved Changes'), findsOneWidget);

    await pressSystemBack(tester);

    expect(find.text('Unsaved Changes'), findsNothing);
    expectSettingsOpen();
    expect(buttonOf(find.text('Save Changes')), findsOneWidget,
        reason: 'the change is still unsaved');
  }, variant: android);

  testWidgets('system back on an unchanged Networking form leaves at once',
      (WidgetTester tester) async {
    await openSettingsPage(tester);
    await showNetworking(tester);

    await pressSystemBack(tester);

    expect(find.text('Unsaved Changes'), findsNothing);
    expectBackOnHome();
  }, variant: android);

  testWidgets(
      'system back leaves at once after an edit was typed back to the saved '
      'value', (WidgetTester tester) async {
    await openSettingsPage(tester);
    await showNetworking(tester);
    await typeListenPort(tester, '40199');
    await tester.enterText(textFieldLabelled('Listen Port'), '40142');
    await tester.pump();
    expect(find.text('Save Changes'), findsNothing,
        reason: 'the form matches what is saved again');

    await pressSystemBack(tester);

    expect(find.text('Unsaved Changes'), findsNothing);
    expectBackOnHome();
  }, variant: android);

  testWidgets('system back on another section leaves at once',
      (WidgetTester tester) async {
    await openSettingsPage(tester);
    await tester.tap(find.text('Audio & Video'));
    await settle(tester);
    expect(find.text('Audio Options'), findsOneWidget);

    await pressSystemBack(tester);

    expect(find.text('Unsaved Changes'), findsNothing);
    expectBackOnHome();
  }, variant: android);

  testWidgets(
      'unsaved changes left behind in Networking do not hold back another '
      'section', (WidgetTester tester) async {
    await openSettingsPage(tester);
    await showNetworking(tester);
    await typeListenPort(tester, '40199');

    // Switching sections asks once; Leave drops the edit with the section.
    await tester.tap(find.text('Audio & Video'));
    await settle(tester);
    await tester.tap(buttonOf(find.text('Leave')));
    await settle(tester);
    expect(find.text('Audio Options'), findsOneWidget);

    await pressSystemBack(tester);

    expect(find.text('Unsaved Changes'), findsNothing);
    expectBackOnHome();
  }, variant: android);

  testWidgets('another section asks first too, and Cancel stays',
      (WidgetTester tester) async {
    await openSettingsPage(tester);
    await showNetworking(tester);
    await typeListenPort(tester, '40199');

    await tester.tap(find.text('General'));
    await settle(tester);
    expect(find.text('Unsaved Changes'), findsOneWidget);
    await tester.tap(find.text('Cancel'));
    await settle(tester);
    expect(find.text('Use Custom Relays'), findsOneWidget);

    await tester.tap(find.text('General'));
    await settle(tester);
    await tester.tap(find.text('Leave'));
    await settle(tester);
    expect(find.text('Primary Color'), findsOneWidget);
    expect(find.text('Use Custom Relays'), findsNothing);
  });

  testWidgets('leaving twice at once closes only Settings',
      (WidgetTester tester) async {
    await openSettingsPage(tester);
    await showNetworking(tester);
    await typeListenPort(tester, '40199');
    final Route<Object?> route =
        ModalRoute.of(tester.element(find.byType(SettingsPage)))!;

    await pressSystemBack(tester);
    route.navigator!.removeRoute(route);
    await settle(tester);
    await tester.tap(find.text('Leave'));
    await settle(tester);

    expect(tester.takeException(), isNull);
    expect(find.text('Ada Lovelace'), findsOneWidget,
        reason: 'the home page is not popped as well');
  }, variant: android);

  testWidgets('an answer that comes after Settings is gone changes nothing',
      (WidgetTester tester) async {
    await openSettingsPage(tester);
    await showNetworking(tester);
    await typeListenPort(tester, '40199');
    final Element page = tester.element(find.byType(SettingsPage));
    final Route<Object?> route = ModalRoute.of(page)!;

    await tester.tap(find.text('General'));
    await settle(tester);
    route.navigator!.removeRoute(route);
    await settle(tester);
    await tester.tap(find.text('Leave'));
    await settle(tester);

    expect(tester.takeException(), isNull);
    expect(find.text('Ada Lovelace'), findsOneWidget);
  });

  testWidgets(
      'the header back button still asks first with an unsaved listen port',
      (WidgetTester tester) async {
    await openSettingsPage(tester);
    await showNetworking(tester);
    await typeListenPort(tester, '40199');
    final Finder headerBack = buttonOf(find.descendant(
      of: find.byType(SettingsHeader),
      matching: find.bySemanticsLabel('Close Settings'),
    ));

    await tester.tap(headerBack);
    await settle(tester);
    expect(find.text('Unsaved Changes'), findsOneWidget);
    await tester.tap(buttonOf(find.text('Cancel')));
    await settle(tester);
    expectSettingsOpen();

    await tester.tap(headerBack);
    await settle(tester);
    await tester.tap(buttonOf(find.text('Leave')));
    await settle(tester);
    expectBackOnHome();
  }, variant: android);

  // A reused or deep-linked Settings page can be the app's only route.
  // Popping it would leave an empty navigator.
  group('a Settings page with nothing below it', () {
    /// What the app has asked the platform to do.
    late List<String> platformCalls;

    setUp(() {
      platformCalls = <String>[];
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(SystemChannels.platform,
              (MethodCall call) async {
        platformCalls.add(call.method);
        return null;
      });
    });

    tearDown(() {
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(SystemChannels.platform, null);
    });

    Future<void> openAlone(WidgetTester tester) async {
      final MockApp app = await MockApp.create('demo');
      await app.pump(tester,
          home: const SettingsPage(
              constraints: BoxConstraints.tightFor(width: 1000, height: 700)));
      expect(find.byType(SettingsPage), findsOneWidget);
    }

    testWidgets(
        'system back leaves the page in place and hands the back to the '
        'platform', (WidgetTester tester) async {
      await openAlone(tester);
      await showNetworking(tester);

      await pressSystemBack(tester);

      expect(find.byType(SettingsPage), findsOneWidget);
      expect(platformCalls, contains('SystemNavigator.pop'),
          reason: 'the app keeps the platform back behavior of a first route');
    }, variant: android);

    testWidgets(
        'with an unsaved change it asks first, and Leave hands the back to '
        'the platform', (WidgetTester tester) async {
      await openAlone(tester);
      await showNetworking(tester);
      await typeListenPort(tester, '40199');

      await pressSystemBack(tester);

      expect(find.text('Unsaved Changes'), findsOneWidget);
      expect(platformCalls, isNot(contains('SystemNavigator.pop')),
          reason: 'nothing leaves while the question is open');
      await tester.tap(buttonOf(find.text('Leave')));
      await settle(tester);
      expect(find.byType(SettingsPage), findsOneWidget);
      expect(platformCalls, contains('SystemNavigator.pop'));
    }, variant: android);
  });
}
