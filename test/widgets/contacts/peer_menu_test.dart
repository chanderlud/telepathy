import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/profiles/profiles_controller.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/controllers/statistics_controller.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/screens/settings/sections/blocked_peers.dart';
import 'package:telepathy/widgets/call/room_details_widget.dart';
import 'package:telepathy/widgets/contacts/add_entry/add_entry_dialog.dart';
import 'package:telepathy/widgets/contacts/contact_widget.dart';
import 'package:telepathy/widgets/contacts/room_widget.dart';

import '../../support/control_finders.dart';
import '../../support/fake_contact.dart';
import '../../support/test_page.dart';
import '../home/support/layout_harness.dart';

class _Telepathy extends FakeTelepathy {
  final List<String> calls = <String>[];

  @override
  Future<void> blockPeer({required String peerId}) async =>
      calls.add('block $peerId');

  @override
  void unblockPeer({required String peerId}) => calls.add('unblock $peerId');

  @override
  void updateContact({required Contact contact}) =>
      calls.add('update ${contact.peerId()}');

  @override
  Future<void> startSession({required Contact contact}) async =>
      calls.add('start ${contact.peerId()}');
}

const String _self = 'layout-peer-id';

/// Blocking and unblocking from every place that offers it.
void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUpAll(Harness.loadAppFont);

  late Harness harness;
  late _Telepathy telepathy;

  setUp(() async {
    telepathy = _Telepathy();
    harness = await Harness.create(telepathy: telepathy);
  });

  Future<void> pumpPage(WidgetTester tester, Widget child) => pumpPageInShell(
        tester,
        Align(alignment: Alignment.topCenter, child: child),
        size: const Size(900, 800),
        bundle: SvgAwareAssetBundle(),
        providers: [
          ChangeNotifierProvider<StateController>.value(
              value: harness.stateController),
          ChangeNotifierProvider<ProfilesController>.value(
              value: harness.profilesController),
          ChangeNotifierProvider<StatisticsController>(
              create: (_) => StatisticsController()),
          Provider<Telepathy>.value(value: telepathy),
          Provider<SoundPlayer>.value(value: FakeSoundPlayer()),
        ],
      );

  Future<void> tap(WidgetTester tester, Finder target) async {
    await tester.tap(target);
    // The controller's queue started outside this test's fake clock, so it moves
    // on only when both clocks run.
    for (int turn = 0; turn < 10; turn++) {
      await tester.runAsync(() => Future<void>.delayed(Duration.zero));
      await tester.pump();
    }
    await tester.pumpAndSettle();
  }

  Room addRoom(List<String> others) {
    final Room room = Room(
      id: 'room-retro',
      nickname: 'Friday Retro',
      peerIds: <String>[_self, ...others],
    );
    harness.addRoom(room);
    return room;
  }

  void block(String peerId, [String? nickname]) =>
      harness.profilesController.blocked[peerId] = nickname;

  testWidgets('a contact is blocked during a call with them',
      (WidgetTester tester) async {
    final FakeContact grace = FakeContact(
        id: 'contact-grace',
        peerId: 'peer-grace',
        contactNickname: 'Grace Hopper');
    harness.addContact(grace);
    harness.startCallWith(grace);
    await pumpPage(
        tester, SizedBox(height: 60, child: ContactWidget(contact: grace)));

    await tap(tester, find.text('Grace Hopper'));
    await tap(tester, buttonOf(svgIcon('More')));
    await tap(tester, find.text('Block'));
    expect(find.text('Block Grace Hopper?'), findsOneWidget);
    expect(find.textContaining('Your current call will end.'), findsOneWidget);

    await tap(tester, buttonOf(find.text('Cancel')));
    expect(telepathy.calls, isEmpty);
    expect(harness.stateController.isCallActive, isTrue);

    await tap(tester, buttonOf(svgIcon('More')));
    await tap(tester, find.text('Block'));
    await tap(tester, buttonOf(find.text('Block')));

    expect(telepathy.calls.first, 'block peer-grace');
    expect(telepathy.calls, isNot(contains('update peer-grace')));
    expect(harness.profilesController.contacts, isEmpty);
    expect(harness.stateController.callLifecycle, CallLifecycle.idle);
    expect(find.text('Edit Contact'), findsNothing);
    await tester.pump(const Duration(seconds: 1));
  });

  testWidgets('blocking someone in a room who is not a contact leaves it',
      (WidgetTester tester) async {
    final Room room = addRoom(<String>['peer-of-a-stranger']);
    harness.stateController
      ..setPendingRoom(room)
      ..promotePendingCall()
      ..roomJoin('peer-of-a-stranger');
    await pumpPage(tester, const RoomDetailsWidget());

    await tap(tester, find.text('You'));
    expect(find.text('Block'), findsNothing);
    await tap(tester, find.text('Anonymous'));
    await tap(tester, find.text('Block'));
    // The room calls everyone unknown "Anonymous", which would not say who it is.
    expect(find.text('Block peer-of-…ranger?'), findsOneWidget);
    await tap(tester, buttonOf(find.text('Block')));

    expect(telepathy.calls, <String>['block peer-of-a-stranger']);
    expect(harness.stateController.callLifecycle, CallLifecycle.idle);
    expect(harness.profilesController.rooms['room-retro']?.peerIds,
        <String>[_self, 'peer-of-a-stranger']);
    await tester.pump(const Duration(seconds: 1));
  });

  testWidgets('a room with a blocked member offers to unblock them',
      (WidgetTester tester) async {
    block('peer-ada', 'Ada Lovelace');
    final Room room = addRoom(<String>['peer-ada', 'peer-grace']);
    await pumpPage(tester, SizedBox(height: 60, child: RoomWidget(room: room)));

    await tap(tester, buttonOf(svgIcon('Phone')));
    expect(
        find.text('You blocked Ada Lovelace. Unblock them to join this room.'),
        findsOneWidget);
    expect(harness.stateController.pendingRoom, isNull);
    await tap(tester, buttonOf(find.text('Cancel')));
    expect(harness.profilesController.blocked, contains('peer-ada'));

    await tap(tester, buttonOf(svgIcon('Phone')));
    await tap(tester, buttonOf(find.text('Unblock')));
    expect(telepathy.calls, <String>['unblock peer-ada']);
    expect(harness.profilesController.blocked, isEmpty);
  });

  testWidgets('a blocked peer is unblocked before it becomes a contact',
      (WidgetTester tester) async {
    block('peer-ada', 'Ada Lovelace');
    await pumpPage(tester, const AddEntryDialog());
    await tap(tester, find.text('Contact'));
    await tester.enterText(textFieldLabelled('Nickname'), 'Ada');
    await tester.enterText(textFieldLabelled('Peer ID'), 'peer-ada');
    await tester.pump();

    await tap(tester, buttonOf(find.text('Add Contact')));
    await tap(tester, buttonOf(find.text('Cancel')));
    expect(harness.profilesController.contacts, isEmpty);

    await tap(tester, buttonOf(find.text('Add Contact')));
    await tap(tester, buttonOf(find.text('Unblock')));
    expect(harness.profilesController.contacts, contains('peer-ada'));
    expect(telepathy.calls.first, 'unblock peer-ada');
    expect(telepathy.calls, contains('start peer-ada'));
  });

  testWidgets('a blocked peer is unblocked before it becomes a room member',
      (WidgetTester tester) async {
    block('peer-ada', 'Ada Lovelace');
    await pumpPage(tester, const AddEntryDialog());
    await tap(tester, find.text('Room'));
    await tester.enterText(textFieldLabelled('Peer ID'), 'peer-ada');
    await tester.pump();

    final Finder add = buttonOf(find.bySemanticsLabel('Add peer ID'));
    await tap(tester, add);
    await tap(tester, buttonOf(find.text('Cancel')));
    expect(find.bySemanticsLabel('Remove peer-ada'), findsNothing);

    await tap(tester, add);
    await tap(tester, buttonOf(find.text('Unblock')));
    expect(find.bySemanticsLabel('Remove peer-ada'), findsOneWidget);
    expect(telepathy.calls, <String>['unblock peer-ada']);
  });

  testWidgets('settings list the blocked peers and unblock them',
      (WidgetTester tester) async {
    block('peer-ada', 'Ada Lovelace');
    block('peer-of-a-stranger');
    await pumpPage(tester, const BlockedPeersSettings());
    expect(find.text('Ada Lovelace'), findsOneWidget);
    expect(find.text('Anonymous'), findsOneWidget);
    expect(find.text('peer-of-…ranger'), findsOneWidget);

    await tap(tester, buttonOf(find.text('Unblock')).first);
    await tap(tester, buttonOf(find.text('Unblock')).last);

    expect(telepathy.calls, <String>['unblock peer-ada']);
    expect(find.text('Ada Lovelace'), findsNothing);
    expect(find.text('Anonymous'), findsOneWidget);
  });
}
