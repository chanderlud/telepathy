import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/core/testing/mock_backend.dart';
import 'package:telepathy/widgets/contacts/contacts_list.dart';

import '../../support/control_finders.dart';
import '../../support/platform/microphone_permission.dart';
import '../../support/mock_app.dart';
import '../../widgets/home/support/layout_harness.dart';

/// The scripted scenarios of lib/mock_main.dart, driven through the real UI.
void main() {
  setUpAll(Harness.loadAppFont);
  setUp(() => FakeMicrophonePermission().install());

  Finder inRow(String name, String label) => find.descendant(
      of: find.ancestor(of: find.text(name), matching: find.byType(Row)).first,
      matching: find.bySemanticsLabel(label));

  Future<MockApp> open(WidgetTester tester, String scenario) async {
    final MockApp app = await MockApp.create(scenario);
    await app.pump(tester, size: const Size(1280, 1400));
    return app;
  }

  /// Scrolls the contacts list from its top until the row called [name] is
  /// built. The list snaps to whole rows, so it moves a few rows at a time.
  Future<void> reveal(WidgetTester tester, String name) async {
    final ScrollableState list = tester.state<ScrollableState>(find
        .descendant(
            of: find.byType(ContactsList), matching: find.byType(Scrollable))
        .first);
    for (double offset = 0; find.text(name).hitTestable().evaluate().isEmpty;) {
      list.position.jumpTo(offset);
      await settle(tester);
      expect(offset, lessThanOrEqualTo(list.position.maxScrollExtent),
          reason: '$name is in the list');
      offset += 60;
    }
  }

  testWidgets('a call in the demo connects after a moment and can be ended',
      (WidgetTester tester) async {
    final MockApp app = await open(tester, 'demo');

    await tester.tap(buttonOf(inRow('Ada Lovelace', 'Call icon')));
    await tester.pump(const Duration(milliseconds: 500));
    expect(app.state.callLifecycle, CallLifecycle.connecting);
    await tester.pump(const Duration(milliseconds: 500));
    await settle(tester);
    expect(app.state.activeContact?.nickname(), 'Ada Lovelace');
    expect(app.state.callId, 1);

    await tester.tap(buttonOf(inRow('Ada Lovelace', 'End call icon')));
    await settle(tester, steps: 12);
    expect(app.state.callLifecycle, CallLifecycle.idle);
  });

  testWidgets('a call in the demo that is cancelled never connects',
      (WidgetTester tester) async {
    final MockApp app = await open(tester, 'demo');
    for (final String name in <String>['Grace Hopper', 'Weekend Gaming']) {
      await reveal(tester, name);
      await tester.tap(buttonOf(inRow(name, 'Call icon')));
      await tester.pump(const Duration(milliseconds: 300));
      await tester.tap(buttonOf(inRow(name, 'End call icon')));
      await tester.pump(const Duration(seconds: 1));
      await settle(tester, steps: 12);

      expect(app.state.callLifecycle, CallLifecycle.idle, reason: name);
      expect(find.text('Call failed'), findsNothing);
    }
  });

  testWidgets('the members of a demo room join one after the other',
      (WidgetTester tester) async {
    final MockApp app = await open(tester, 'demo');
    await reveal(tester, 'Weekend Gaming');
    await tester.tap(buttonOf(inRow('Weekend Gaming', 'Call icon')));

    await tester.pump(const Duration(milliseconds: 900));
    await tester.pump();
    expect(app.state.status, 'Waiting for peers');
    expect(app.state.activeRoom?.online, isEmpty);
    await tester.pump(const Duration(milliseconds: 1200));
    expect(app.state.status, 'Active');
    expect(app.state.activeRoom?.online, <String>{MockPeers.ada});
    await tester.pump(const Duration(milliseconds: 1200));
    expect(
        app.state.activeRoom?.online, <String>{MockPeers.ada, MockPeers.grace});
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 3));
  });

  testWidgets('hanging up a demo room stops its members from joining',
      (WidgetTester tester) async {
    final MockApp app = await open(tester, 'demo');
    final room = app.profiles.rooms.values.first;
    final Future<int?> joining = (() {
      final operation = app.telepathy.newStartOperation();
      app.state.setPendingRoom(room, operation);
      return app.telepathy
          .joinRoom(memberStrings: room.peerIds, operation: operation);
    })();
    await tester.pump(const Duration(milliseconds: 900));
    app.state.settleStart(1);
    app.state.endOfCall();
    await tester.pump(const Duration(seconds: 5));

    expect(await joining, 1);
    expect(room.online, isEmpty);
    expect(app.state.callLifecycle, CallLifecycle.idle);
  });

  testWidgets('a retried session and a restarted manager come back',
      (WidgetTester tester) async {
    final MockApp app = await open(tester, 'demo');
    await reveal(tester, 'Margaret Hamilton');
    await tester.tap(
        buttonOf(inRow('Margaret Hamilton', 'Retry the session initiation')));
    await tester.pump();
    expect(app.state.sessions[MockPeers.margaret],
        const SessionStatus.connecting());
    await tester.pump(const Duration(milliseconds: 1500));
    expect(
        app.state.sessions[MockPeers.margaret], isA<SessionStatus_Connected>());

    final Future<void> restart = app.telepathy.restartManager();
    expect(app.state.sessionManagerState, ManagerState.starting);
    await tester.pump(const Duration(milliseconds: 800));
    await restart;
    expect(app.state.sessionManagerState, ManagerState.active);
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 2));
  });

  testWidgets('the room-active scenario opens in a room with two members',
      (WidgetTester tester) async {
    final MockApp app = await open(tester, 'room-active');
    expect(app.state.activeRoom?.nickname, 'Weekend Gaming');
    expect(find.text('3/3 online'), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 2));
  });
}
