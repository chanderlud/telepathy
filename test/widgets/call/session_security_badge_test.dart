import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/testing/mock_backend.dart' show MockSecurity;
import 'package:telepathy/models/index.dart';
import 'package:telepathy/widgets/common/detail_list.dart';

import '../../support/fake_contact.dart';
import '../home/support/layout_harness.dart';

/// The call card's encryption badge, driven through real session statuses.
void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUpAll(Harness.loadAppFont);

  SessionStatus connected(SessionSecurity security, {bool relayed = false}) =>
      SessionStatus.connected(
          relayed: relayed,
          remoteAddress: relayed ? 'usw1-1' : '192.168.1.42',
          security: security);

  Future<Harness> callWith(SessionSecurity security) async {
    final harness = await Harness.create();
    final contact = FakeContact(id: 'peer-ana', contactNickname: 'Ana Lima');
    harness.addContact(contact);
    harness.stateController
        .updateSession((contact.peerId(), connected(security)));
    harness.startCallWith(contact);
    return harness;
  }

  Future<void> openBadge(WidgetTester tester, String label) async {
    await tester.tap(find.text(label));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 200));
  }

  testWidgets('hybrid session shows the post-quantum badge and its parameters',
      (WidgetTester tester) async {
    final harness = await callWith(MockSecurity.hybrid);
    setCanvasSize(tester, const Size(1280, 720));
    await pumpApp(tester, harness);

    expect(find.text('Post-quantum'), findsOneWidget);
    await openBadge(tester, 'Post-quantum');

    expect(find.text('X25519 + ML-KEM-768 (hybrid)'), findsOneWidget);
    expect(find.text('AES-256-GCM'), findsOneWidget);
    expect(find.text('Ed25519 · matches contact'), findsOneWidget);
    expect(find.text('Direct · 192.168.1.42'), findsOneWidget);
    expect(find.text('Policy: prefer post-quantum'), findsOneWidget);

    // The card sits at the window's left edge; the panel must stay on screen.
    final Rect panel = tester.getRect(find.byType(DetailList));
    expect(panel.left, greaterThanOrEqualTo(0));
    expect(panel.right, lessThanOrEqualTo(1280));

    await tester.tapAt(const Offset(900, 500));
    await tester.pump();
    expect(find.text('AES-256-GCM'), findsNothing,
        reason: 'tapping outside closes the panel');
  });

  testWidgets('classical session is labeled and says why',
      (WidgetTester tester) async {
    final harness = await callWith(MockSecurity.classical);
    setCanvasSize(tester, const Size(1280, 720));
    await pumpApp(tester, harness);

    expect(find.text('Post-quantum'), findsNothing);
    await openBadge(tester, 'Classical');

    expect(find.text('X25519'), findsOneWidget);
    expect(
        find.textContaining(
            "Ana Lima's app didn't offer a post-quantum key exchange"),
        findsOneWidget);
  });

  testWidgets('room badge counts members with post-quantum sessions',
      (WidgetTester tester) async {
    final harness = await Harness.create();
    final ana = FakeContact(id: 'peer-ana', contactNickname: 'Ana Lima');
    final kenji = FakeContact(id: 'peer-kenji', contactNickname: 'Kenji Ōkubo');
    harness
      ..addContact(ana)
      ..addContact(kenji);
    final room = Room(
        id: 'weekly-sync',
        peerIds: ['layout-peer-id', ana.peerId(), kenji.peerId()],
        nickname: 'Weekly sync');
    harness.addRoom(room);
    harness.stateController
      ..updateSession((ana.peerId(), connected(MockSecurity.hybrid)))
      ..updateSession(
          (kenji.peerId(), connected(MockSecurity.classical, relayed: true)))
      ..setPendingRoom(room)
      ..setActiveRoom(room)
      ..setStatus('Active');
    room.online.addAll([ana.peerId(), kenji.peerId()]);
    setCanvasSize(tester, const Size(1280, 720));
    await pumpApp(tester, harness);

    await openBadge(tester, '1 of 2 PQ');
    expect(find.text('1 of 2 post-quantum'), findsOneWidget,
        reason: 'the panel header spells the summary out');
    expect(find.text('Ana Lima'), findsWidgets);
    expect(find.text('Kenji Ōkubo'), findsWidgets);
    expect(find.text('PQ'), findsOneWidget);
    expect(find.text('Classical'), findsOneWidget);
  });
}
