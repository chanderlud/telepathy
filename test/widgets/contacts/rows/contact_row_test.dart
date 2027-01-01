import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:provider/single_child_widget.dart';
import 'package:telepathy/controllers/profiles/profiles_controller.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/contacts/contact_widget.dart';
import 'package:telepathy/widgets/contacts/contacts_list.dart';
import 'package:telepathy/widgets/contacts/room_widget.dart';

import '../../../support/control_finders.dart';
import '../../../support/fake_contact.dart';
import '../../../support/test_page.dart';
import '../../home/support/layout_harness.dart';
import 'support/recording_telepathy.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUpAll(Harness.loadAppFont);

  late Harness harness;

  late RecordingTelepathy telepathy;

  setUp(() async {
    harness = await Harness.create();
    telepathy = RecordingTelepathy();
  });

  List<SingleChildWidget> providers() => [
        ChangeNotifierProvider<StateController>.value(
            value: harness.stateController),
        ChangeNotifierProvider<ProfilesController>.value(
            value: harness.profilesController),
        Provider<Telepathy>.value(value: telepathy),
        Provider<SoundPlayer>.value(value: FakeSoundPlayer()),
      ];

  Future<void> pumpRow(WidgetTester tester, Widget row) {
    return pumpPageInShell(
      tester,
      Align(
          alignment: Alignment.topCenter,
          child: SizedBox(height: 60, child: row)),
      bundle: SvgAwareAssetBundle(),
      providers: providers(),
    );
  }

  Future<void> pressEscape(WidgetTester tester) async {
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();
  }

  group('a call button', () {
    late FakeContact ada;
    late Room room;
    Finder call() => buttonOf(find.bySemanticsLabel('Call icon'));

    setUp(() {
      ada = FakeContact(id: 'peer-ada', contactNickname: 'Ada Lovelace');
      harness.addContact(ada);
      harness.stateController.updateSession((
        ada.peerId(),
        const SessionStatus.connected(
            relayed: false, remoteAddress: '203.0.113.7:41000'),
      ));
      room = Room(
          id: 'room-retro',
          peerIds: const ['layout-peer-id', 'peer-ada'],
          nickname: 'Friday Retro');
      harness.addRoom(room);
    });

    for (final String kind in <String>['contact', 'room']) {
      Widget row() => kind == 'contact'
          ? ContactWidget(contact: ada)
          : RoomWidget(room: room);

      testWidgets('of a $kind says why it cannot call during an audio test',
          (WidgetTester tester) async {
        await pumpRow(tester, row());
        harness.stateController.setInAudioTest(true);

        await tester.tap(call());
        await tester.pumpAndSettle();

        expect(find.text('Call failed'), findsOneWidget);
        expect(find.text('Cannot make a call while in an audio test'),
            findsOneWidget);
        expect(harness.stateController.hasLiveCall, isFalse);
      });

      testWidgets('of a $kind ignores a press right after a call ended',
          (WidgetTester tester) async {
        await pumpRow(tester, row());
        harness.stateController.setPendingContact(ada);
        harness.stateController.endOfCall();
        await tester.pump();
        expect(harness.stateController.callEndedRecently, isTrue);

        await tester.tap(call());
        await tester.pumpAndSettle();

        expect(harness.stateController.hasLiveCall, isFalse,
            reason: 'the press was meant for the End button that was there');
        expect(find.text('Call failed'), findsNothing);
        await tester.pump(const Duration(seconds: 1));
      });
    }
  });

  group('a contact row', () {
    late FakeContact ada;

    setUp(() {
      ada = FakeContact(id: 'peer-ada', contactNickname: 'Ada Lovelace');
      harness.addContact(ada);
    });

    /// What the row offers and tells, by the names a screen reader gives.
    Set<String> shown(WidgetTester tester) => <String>{
          for (final String label in <String>[
            'Retry the session initiation',
            'Connecting',
            'Offline icon',
            'Call icon',
            'End call icon',
          ])
            if (find.bySemanticsLabel(label).evaluate().isNotEmpty) label,
        };

    testWidgets('offers what fits the state of its session and call',
        (WidgetTester tester) async {
      await pumpRow(tester, ContactWidget(contact: ada));
      Future<void> session(SessionStatus status) async {
        harness.stateController.updateSession((ada.peerId(), status));
        await tester.pump();
      }

      expect(shown(tester), <String>{'Offline icon'},
          reason: 'nobody tried to reach it yet');
      await session(const SessionStatus.inactive());
      expect(shown(tester),
          <String>{'Offline icon', 'Retry the session initiation'});
      await session(const SessionStatus.connecting());
      expect(shown(tester), <String>{'Connecting'});
      await session(const SessionStatus.connected(
          relayed: true, remoteAddress: 'relay.example'));
      expect(shown(tester), <String>{'Call icon'});
      expect(find.text('relayed relay.example'), findsOneWidget);
      await session(const SessionStatus.connected(
          relayed: false, remoteAddress: '203.0.113.7:41000'));
      expect(find.text('direct 203.0.113.7:41000'), findsOneWidget);

      harness.stateController.setPendingContact(ada);
      await tester.pump();
      expect(shown(tester), <String>{'End call icon'});
      harness.stateController.promotePendingCall();
      await tester.pump();
      expect(shown(tester), <String>{'End call icon'});
    });

    testWidgets('stands out while a call with it is placed or active',
        (WidgetTester tester) async {
      Color border() => ((tester
                  .widget<AnimatedContainer>(find.byType(AnimatedContainer))
                  .decoration! as BoxDecoration)
              .border! as Border)
          .top
          .color;
      await pumpRow(tester, ContactWidget(contact: ada));
      final Color rest = border();
      harness.stateController.setPendingContact(ada);
      await tester.pump();
      final Color live = border();
      expect(live, isNot(rest));
      harness.stateController.promotePendingCall();
      await tester.pump();
      expect(border(), live);
      harness.stateController.endOfCall();
      await tester.pump();
      expect(border(), rest);

      final Room room = Room(
          id: 'room-retro',
          peerIds: const <String>['layout-peer-id', 'peer-ada'],
          nickname: 'Friday Retro');
      harness.addRoom(room);
      await pumpRow(tester, RoomWidget(room: room));
      await tester.pumpAndSettle();
      expect(border(), rest);
      expect(shown(tester), <String>{'Call icon'});
      harness.stateController.setPendingRoom(room);
      await tester.pump();
      expect(border(), live);
      expect(shown(tester), <String>{'End call icon'});
      harness.stateController.promotePendingCall();
      await tester.pump();
      expect(border(), live);
      expect(shown(tester), <String>{'End call icon'});
      await tester.pump(const Duration(seconds: 1));
    });

    testWidgets('of a room shows a room that takes its place',
        (WidgetTester tester) async {
      Room roomNamed(String name) => Room(
          id: 'room-$name',
          peerIds: const <String>['layout-peer-id', 'peer-ada'],
          nickname: name);
      final ValueNotifier<Room> room = ValueNotifier<Room>(roomNamed('Retro'));
      addTearDown(room.dispose);
      await pumpRow(
        tester,
        ValueListenableBuilder<Room>(
          valueListenable: room,
          builder: (_, Room shown, __) => RoomWidget(room: shown),
        ),
      );
      room.value = roomNamed('Standup');
      await tester.pump();
      await tester.tap(find.text('Standup'));
      await tester.pumpAndSettle();
      expect(
          tester
              .widget<EditableText>(textFieldLabelled('Nickname'))
              .controller
              .text,
          'Standup');
    });

    testWidgets('shows a contact that takes its place',
        (WidgetTester tester) async {
      final FakeContact zoe =
          FakeContact(id: 'peer-zoe', contactNickname: 'Zoë Müller');
      final ValueNotifier<Contact> contact = ValueNotifier<Contact>(ada);
      addTearDown(contact.dispose);
      await pumpRow(
        tester,
        ValueListenableBuilder<Contact>(
          valueListenable: contact,
          builder: (_, Contact shown, __) => ContactWidget(contact: shown),
        ),
      );
      contact.value = zoe;
      await tester.pump();
      await tester.tap(find.text('Zoë Müller'));
      await tester.pumpAndSettle();
      expect(
          tester
              .widget<EditableText>(textFieldLabelled('Nickname'))
              .controller
              .text,
          'Zoë Müller');
    });
  });

  testWidgets(
      'the named add button opens the add dialog; Back returns to the '
      'chooser and Esc closes it', (WidgetTester tester) async {
    await pumpPageInShell(
      tester,
      const ContactsList(contacts: <Contact>[], rooms: <Room>[]),
      bundle: SvgAwareAssetBundle(),
      providers: providers(),
    );

    await tester.tap(buttonOf(find.bySemanticsLabel('Add contact or room')));
    await tester.pumpAndSettle();
    expect(find.text('Add New'), findsOneWidget);

    await tester.tap(find.text('Room'));
    await tester.pumpAndSettle();
    expect(find.text('Add Room'), findsOneWidget);

    final Finder back = find.byWidgetPredicate(
        (Widget widget) => widget is TpIconButton && widget.tooltip == 'Back');
    expect(
        tester.getSemantics(
            find.descendant(of: back, matching: find.byType(TpPressable))),
        isSemantics(tooltip: 'Back', isButton: true));
    await tester.tap(back);
    await tester.pumpAndSettle();
    expect(find.text('Add New'), findsOneWidget);

    await pressEscape(tester);
    expect(find.text('Add New'), findsNothing);
  });
}
