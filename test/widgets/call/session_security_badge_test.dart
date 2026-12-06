import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/testing/mock_backend.dart' show MockSecurity;
import 'package:telepathy/models/index.dart';
import 'package:telepathy/widgets/call/call_details_widget.dart';
import 'package:telepathy/widgets/common/audio_level.dart';

import '../../support/fake_contact.dart';
import '../home/support/layout_harness.dart';

/// Session encryption on the home screen: the call card pill, the contact row
/// shield and refusal pill, and the room member chips, driven through real
/// session statuses.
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

  Future<void> tapAndSettle(WidgetTester tester, Finder finder) async {
    await tester.tap(finder);
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 300));
  }

  Rect cardRect(WidgetTester tester) =>
      tester.getRect(find.byType(CallDetailsWidget));

  testWidgets('call card pill swaps the statistics for the session details',
      (WidgetTester tester) async {
    final harness = await callWith(MockSecurity.hybrid);
    setCanvasSize(tester, const Size(1280, 720));
    await pumpApp(tester, harness);

    expect(find.byType(AudioLevel), findsNWidgets(2));
    await tapAndSettle(
        tester, find.bySemanticsLabel('Encryption: Post-quantum'));

    expect(find.byType(AudioLevel), findsNothing,
        reason: 'the details replace the call statistics');
    final Finder keyExchange = find.text('X25519 + ML-KEM-768');
    expect(keyExchange, findsOneWidget);
    expect(find.text('AES-256-GCM'), findsOneWidget);
    expect(find.text('Ed25519, matches contact'), findsOneWidget);
    expect(find.text('Connection details'), findsOneWidget);
    expect(
        cardRect(tester)
            .contains(tester.getCenter(find.text('Connection details'))),
        isTrue,
        reason: 'the details live inside the call card');

    await tapAndSettle(
        tester, find.bySemanticsLabel('Encryption: Post-quantum'));
    expect(find.byType(AudioLevel), findsNWidgets(2));
    expect(keyExchange, findsNothing);
  });

  testWidgets('classical call is labeled and says why',
      (WidgetTester tester) async {
    final harness = await callWith(MockSecurity.classical);
    setCanvasSize(tester, const Size(1280, 720));
    await pumpApp(tester, harness);

    await tapAndSettle(tester, find.bySemanticsLabel('Encryption: Classical'));
    expect(find.text('X25519'), findsOneWidget);
    expect(
        find.textContaining(
            "Ana Lima's app didn't offer a post-quantum key exchange"),
        findsOneWidget);
  });

  testWidgets('room pill counts members with post-quantum sessions',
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

    expect(find.text('1 of 2 PQ'), findsOneWidget);
    // Room member chips carry a shield per member, which also works on phones.
    expect(find.bySemanticsLabel('Post-quantum encryption'), findsOneWidget);
    expect(find.bySemanticsLabel('Classical encryption'), findsOneWidget);

    await tapAndSettle(tester,
        find.bySemanticsLabel('Encryption: 1 of 2 members post-quantum'));
    expect(find.text('X25519 + ML-KEM-768, AES-256-GCM'), findsOneWidget);
    expect(find.text('X25519, AES-256-GCM'), findsOneWidget);
  });

  testWidgets('contact shield opens the session dialog',
      (WidgetTester tester) async {
    final harness = await Harness.create();
    final ana = FakeContact(id: 'peer-ana', contactNickname: 'Ana Lima');
    harness.addContact(ana);
    harness.stateController
        .updateSession((ana.peerId(), connected(MockSecurity.hybrid)));
    setCanvasSize(tester, const Size(390, 844));
    await pumpApp(tester, harness);

    await tapAndSettle(tester, find.bySemanticsLabel('Encryption details'));
    expect(find.text('Post-quantum'), findsOneWidget);
    expect(find.text('X25519 + ML-KEM-768'), findsOneWidget);
    final Rect dialog = tester.getRect(find.text('Ed25519, matches contact'));
    expect(dialog.left, greaterThanOrEqualTo(0));
    expect(dialog.right, lessThanOrEqualTo(390));

    await tapAndSettle(tester, find.text('Close'));
    expect(find.text('X25519 + ML-KEM-768'), findsNothing);
  });

  testWidgets('refused contact explains the refusal',
      (WidgetTester tester) async {
    final harness = await Harness.create();
    final grace =
        FakeContact(id: 'peer-grace', contactNickname: 'Grace Hopper');
    harness.addContact(grace);
    harness.stateController.updateSession((
      grace.peerId(),
      const SessionStatus.refused(
          refusal: SessionRefusal.notPostQuantum(keyExchange: 'X25519')),
    ));
    setCanvasSize(tester, const Size(1280, 720));
    await pumpApp(tester, harness);

    expect(find.text('Refused'), findsOneWidget);
    await tapAndSettle(
        tester, find.bySemanticsLabel('Session refused. Show why'));
    expect(find.text('Not post-quantum'), findsOneWidget);
    expect(
        find.textContaining(
            "Grace Hopper's app only offered X25519, and your settings require"),
        findsOneWidget);
    expect(find.text('Encryption settings'), findsOneWidget);
  });
}
