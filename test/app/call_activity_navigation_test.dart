import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/app/app.dart';
import 'package:telepathy/screens/settings/view.dart';

import '../support/control_finders.dart';
import '../support/fake_contact.dart';
import '../support/mock_app.dart';
import '../support/platform/microphone_permission.dart';

void main() {
  testWidgets('tapping an iOS call activity opens that call on the Call tab',
      (WidgetTester tester) async {
    final mobile = FakeMicrophonePermission()..install();
    final app = await MockApp.create('empty');
    await app.options.setBool('automaticUpdateChecks', false);
    await app.preferences.init();
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = narrowCanvas;
    addTearDown(tester.view.reset);
    await tester.pumpWidget(MultiProvider(
      providers: app.providers,
      child: const TelepathyApp(),
    ));
    await tester.pumpAndSettle();
    await tester.tap(find.bySemanticsLabel('Chat'));
    await tester.pumpAndSettle();
    expect(tester.getSemantics(find.bySemanticsLabel('Chat')),
        isSemantics(label: 'Chat', isSelected: true));

    final navigator = navigatorKey.currentState!;
    unawaited(navigator
        .push(SettingsPage.route(initialSection: SettingsSection.networking)));
    await tester.pumpAndSettle();
    await tester.enterText(textFieldLabelled('Listen Port'), '40199');
    await tester.pumpAndSettle();
    expect(find.text('Save Changes'), findsOneWidget);

    final contact = FakeContact(id: 'ines', contactNickname: 'Inês Álvarez');
    app.state.setPendingContact(contact);
    expect(
        await app.state.mobileCall.start(() => app.state.hangUp(app.telepathy)),
        isTrue);
    final generation = mobile.calls.single.arguments as int;
    app.state.handleConnectedEvent();
    await tester.pumpAndSettle();

    await mobile.showCall(generation - 1);
    await tester.pumpAndSettle();
    expect(find.byType(SettingsPage), findsOneWidget);
    expect(find.text('Unsaved Changes'), findsNothing);

    await mobile.showCall(generation);
    await tester.pumpAndSettle();
    expect(find.text('Unsaved Changes'), findsOneWidget);
    await tester.tap(find.text('Cancel'));
    await tester.pumpAndSettle();
    expect(find.text('40199'), findsOneWidget);

    await mobile.showCall(generation);
    await tester.pumpAndSettle();
    await tester.tap(find.text('Leave'));
    await tester.pumpAndSettle();
    expect(find.byType(SettingsPage), findsNothing);
    expect(tester.getSemantics(find.bySemanticsLabel('Call')),
        isSemantics(label: 'Call', isSelected: true));
    expect(find.bySemanticsLabel('Mute microphone'), findsOneWidget);

    expect(await app.state.hangUp(app.telepathy), isTrue);
    await tester.pump(const Duration(seconds: 1));
  }, variant: const TargetPlatformVariant({TargetPlatform.iOS}));
}
