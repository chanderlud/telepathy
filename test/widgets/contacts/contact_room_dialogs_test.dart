import 'dart:async';
import 'dart:convert';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:provider/single_child_widget.dart';
import 'package:telepathy/controllers/profiles_controller.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/utils/dialog_utils.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/contacts/contact_widget.dart';
import 'package:telepathy/widgets/contacts/contacts_list.dart';
import 'package:telepathy/widgets/contacts/room_widget.dart';

import '../../support/control_finders.dart';
import '../../support/fake_contact.dart';
import '../../support/test_page.dart';
import '../home/support/layout_harness.dart';

/// Records the backend calls the contact and room dialogs make. Everything
/// else falls through to the harness fake.
class _RecordingTelepathy extends FakeTelepathy {
  final List<String> stoppedSessions = <String>[];
  int outputVolumeUpdates = 0;

  /// The nickname and volume of each contact version the backend was given.
  final List<(String, double)> updated = <(String, double)>[];

  @override
  void updateContact({required Contact contact}) =>
      updated.add((contact.nickname(), contact.outputVolume()));

  @override
  Future<void> stopSession({required Contact contact}) async {
    stoppedSessions.add(contact.id());
  }

  @override
  void setContactOutputVolume({required Contact contact}) {
    outputVolumeUpdates += 1;
  }
}

/// A contact that keeps the output volume and nickname the dialog writes to
/// it.
class _VolumeContact extends FakeContact {
  _VolumeContact({required super.id, required super.contactNickname})
      : _nickname = contactNickname;

  final List<double> volumes = <double>[];
  String _nickname;

  @override
  double outputVolume() => volumes.isEmpty ? 0.0 : volumes.last;

  @override
  void setOutputVolume({required double decibel}) => volumes.add(decibel);

  @override
  String nickname() => _nickname;

  @override
  void setNickname({required String nickname}) => _nickname = nickname;
}

/// Contact and room rows, their edit and delete dialogs, the room-details
/// toast, and the add-entry dialog opened from the list header.
void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUpAll(Harness.loadAppFont);

  late Harness harness;
  late _RecordingTelepathy telepathy;

  setUp(() async {
    harness = await Harness.create();
    telepathy = _RecordingTelepathy();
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

  /// The prompt opens on the root navigator, above whatever is showing.
  Future<void> acceptIncomingCallFrom(
      WidgetTester tester, Contact caller) async {
    final NavigatorState navigator =
        tester.state<NavigatorState>(find.byType(Navigator));
    final Future<bool> answer =
        acceptCallPrompt(navigator.context, caller, Completer<void>().future);
    await tester.pumpAndSettle();
    await tester.tap(buttonOf(find.text('Accept')));
    await tester.pumpAndSettle();
    expect(await answer, isTrue);
    harness.stateController.setStatus('Connecting');
    harness.stateController.setPendingContact(caller);
    await tester.pump();
  }

  /// Lets the profile controller's queue of saves run. It started outside the
  /// test's fake clock, so it moves on only when both clocks run.
  Future<void> letSavesFinish(WidgetTester tester) async {
    for (int turn = 0; turn < 10; turn++) {
      await tester.runAsync(() => Future<void>.delayed(Duration.zero));
      await tester.pump();
    }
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
      expect(find.text('relayed'), findsOneWidget);
      expect(find.text('relay.example'), findsOneWidget);
      await session(const SessionStatus.connected(
          relayed: false, remoteAddress: '203.0.113.7:41000'));
      expect(find.text('direct'), findsOneWidget);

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

  group('contact edit dialog', () {
    late _VolumeContact grace;

    setUp(() {
      grace = _VolumeContact(
          id: 'peer-grace-hopper', contactNickname: 'Grace Hopper (ENIAC)');
      harness.addContact(grace);
    });

    testWidgets('the volume slider drives the backend and Save closes it',
        (WidgetTester tester) async {
      await pumpRow(tester, ContactWidget(contact: grace));

      await tester.tap(find.text('Grace Hopper (ENIAC)'));
      await tester.pumpAndSettle();
      expect(find.text('Edit Contact'), findsOneWidget);

      final Finder slider = find.byType(TpSlider);
      expect(slider, findsOneWidget);
      expect(
          tester.getSemantics(slider),
          isSemantics(
              label: 'Output volume', value: '0.00 db', isSlider: true));

      // Tap three quarters along the -15..15 dB track.
      final Rect track = tester.getRect(slider);
      await tester
          .tapAt(Offset(track.left + track.width * 0.75, track.center.dy));
      await tester.pumpAndSettle();

      expect(grace.volumes.last, closeTo(7.5, 0.01));
      expect(telepathy.outputVolumeUpdates, greaterThan(0),
          reason: 'each change is pushed to the live session');
      expect(tester.getSemantics(slider), isSemantics(value: '7.50 db'));
      await letSavesFinish(tester);
      expect(telepathy.updated.last.$2, closeTo(7.5, 0.01),
          reason: 'the new volume is saved while the editor is still open');

      // Esc closes the dialog like Save, and the changes are saved.
      await tester.enterText(find.byType(TpTextField), 'Rear Admiral Hopper');
      int saves = 0;
      harness.profilesController.addListener(() => saves++);
      await pressEscape(tester);
      expect(find.text('Edit Contact'), findsNothing);
      expect(saves, greaterThan(0), reason: 'closing saves the contacts');
      // The controller's queue started outside this test's fake clock, so it
      // moves on only when both clocks run.
      for (int turn = 0; turn < 10; turn++) {
        await tester.runAsync(() => Future<void>.delayed(Duration.zero));
        await tester.pump();
      }
      expect(telepathy.updated.last.$1, 'Rear Admiral Hopper',
          reason: 'the backend names the contact in its call messages');
      expect(telepathy.updated.last.$2, closeTo(7.5, 0.01));
      expect(
          harness.profilesController.contacts, contains('peer-grace-hopper'));

      await tester.tap(find.text('Grace Hopper (ENIAC)'));
      await tester.pumpAndSettle();
      await tester.tap(buttonOf(find.text('Save')));
      await tester.pumpAndSettle();
      expect(find.text('Edit Contact'), findsNothing);
    });

    testWidgets('delete asks first: Esc keeps the contact, Delete removes it',
        (WidgetTester tester) async {
      await pumpRow(tester, ContactWidget(contact: grace));

      await tester.tap(find.text('Grace Hopper (ENIAC)'));
      await tester.pumpAndSettle();
      await tester.tap(buttonOf(find.bySemanticsLabel('Delete contact icon')));
      await tester.pumpAndSettle();

      expect(find.text('Are you sure you want to delete this contact?'),
          findsOneWidget);
      expect(buttonOf(find.text('Cancel')), findsOneWidget);

      await pressEscape(tester);
      expect(find.text('Are you sure you want to delete this contact?'),
          findsNothing);
      expect(find.text('Edit Contact'), findsOneWidget,
          reason: 'cancelling the confirmation keeps editing');
      expect(
          harness.profilesController.contacts, contains('peer-grace-hopper'));
      expect(telepathy.stoppedSessions, isEmpty);

      await tester.tap(buttonOf(find.bySemanticsLabel('Delete contact icon')));
      await tester.pumpAndSettle();
      await tester.tap(buttonOf(find.text('Delete')));
      await tester.pumpAndSettle();

      expect(harness.profilesController.contacts,
          isNot(contains('peer-grace-hopper')));
      expect(telepathy.stoppedSessions, ['peer-grace-hopper']);
      expect(find.text('Edit Contact'), findsNothing);
    });

    testWidgets('Cancel on the confirmation keeps the contact',
        (WidgetTester tester) async {
      await pumpRow(tester, ContactWidget(contact: grace));
      await tester.tap(find.text(grace.nickname()));
      await tester.pumpAndSettle();
      await tester.tap(find.bySemanticsLabel('Delete contact icon'));
      await tester.pumpAndSettle();
      await tester.tap(buttonOf(find.text('Cancel')));
      await tester.pumpAndSettle();

      expect(telepathy.stoppedSessions, isEmpty);
      expect(harness.profilesController.contacts.values, contains(grace));
      expect(find.text('Edit Contact'), findsOneWidget);
    });

    testWidgets(
        'Delete is refused when a call from the contact was accepted over '
        'the open confirmation', (WidgetTester tester) async {
      await pumpRow(tester, ContactWidget(contact: grace));

      await tester.tap(find.text('Grace Hopper (ENIAC)'));
      await tester.pumpAndSettle();
      await tester.tap(buttonOf(find.bySemanticsLabel('Delete contact icon')));
      await tester.pumpAndSettle();
      expect(find.text('Are you sure you want to delete this contact?'),
          findsOneWidget);

      await acceptIncomingCallFrom(tester, grace);
      expect(find.text('Are you sure you want to delete this contact?'),
          findsOneWidget,
          reason: 'the confirmation is still open under the answered prompt');

      await tester.tap(buttonOf(find.text('Delete')));
      await tester.pumpAndSettle();

      expect(harness.profilesController.contacts, contains('peer-grace-hopper'),
          reason: 'the contact on the call is kept');
      expect(telepathy.stoppedSessions, isEmpty,
          reason: 'the session carrying the call must not be stopped');
      expect(harness.stateController.pendingContact, same(grace));
      expect(find.text('Cannot delete a contact while a call is being placed'),
          findsOneWidget);
      expect(find.text('Are you sure you want to delete this contact?'),
          findsNothing);

      await tester.tap(buttonOf(find.text('Close')));
      await tester.pumpAndSettle();
      expect(find.text('Edit Contact'), findsOneWidget,
          reason: 'the refused delete keeps editing');

      // Run out the prompt's 10 s answer timeout.
      await tester.pump(const Duration(seconds: 10));
    });

    testWidgets(
        'renaming is refused once a call from the contact was accepted '
        'over the open editor', (WidgetTester tester) async {
      await pumpRow(tester, ContactWidget(contact: grace));

      await tester.tap(find.text('Grace Hopper (ENIAC)'));
      await tester.pumpAndSettle();

      await acceptIncomingCallFrom(tester, grace);

      final Finder nickname = textFieldLabelled('Nickname');
      expect(tester.widget<EditableText>(nickname).readOnly, isTrue,
          reason: 'the editor was built before the call and must still lock');

      // A read-only field takes no typing, so call the change callback the
      // field would call, as a platform text change could.
      tester
          .widget<TpTextField>(
              find.ancestor(of: nickname, matching: find.byType(TpTextField)))
          .onChanged!('Amazing Grace');
      await tester.pumpAndSettle();

      expect(grace.nickname(), 'Grace Hopper (ENIAC)',
          reason: 'the contact on the call keeps its name');
    });

    testWidgets(
        'Delete is refused once the call accepted over the open '
        'confirmation has connected', (WidgetTester tester) async {
      await pumpRow(tester, ContactWidget(contact: grace));

      await tester.tap(find.text('Grace Hopper (ENIAC)'));
      await tester.pumpAndSettle();
      await tester.tap(buttonOf(find.bySemanticsLabel('Delete contact icon')));
      await tester.pumpAndSettle();

      await acceptIncomingCallFrom(tester, grace);
      // The backend reports the call as connected.
      expect(harness.stateController.handleConnectedEvent(), isTrue);
      await tester.pump();
      expect(harness.stateController.isActiveContact(grace), isTrue);

      await tester.tap(buttonOf(find.text('Delete')));
      await tester.pumpAndSettle();

      expect(harness.profilesController.contacts, contains('peer-grace-hopper'),
          reason: 'the contact on the call is kept');
      expect(telepathy.stoppedSessions, isEmpty,
          reason: 'the session carrying the call must not be stopped');
      expect(harness.stateController.isActiveContact(grace), isTrue);
      expect(find.text('Cannot delete a contact while in an active call'),
          findsOneWidget);

      await tester.tap(buttonOf(find.text('Close')));
      await tester.pumpAndSettle();
      expect(find.text('Edit Contact'), findsOneWidget);

      await tester.pump(const Duration(seconds: 10));
    });

    testWidgets(
        'a call from someone else accepted over the open confirmation does '
        'not stop the delete', (WidgetTester tester) async {
      final FakeContact ada =
          FakeContact(id: 'peer-ada-lovelace', contactNickname: 'Ada Lovelace');
      harness.addContact(ada);
      await pumpRow(tester, ContactWidget(contact: grace));

      await tester.tap(find.text('Grace Hopper (ENIAC)'));
      await tester.pumpAndSettle();
      await tester.tap(buttonOf(find.bySemanticsLabel('Delete contact icon')));
      await tester.pumpAndSettle();

      await acceptIncomingCallFrom(tester, ada);

      await tester.tap(buttonOf(find.text('Delete')));
      await tester.pumpAndSettle();

      expect(harness.profilesController.contacts,
          isNot(contains('peer-grace-hopper')));
      expect(
          harness.profilesController.contacts, contains('peer-ada-lovelace'));
      expect(telepathy.stoppedSessions, ['peer-grace-hopper']);
      expect(harness.stateController.pendingContact, same(ada),
          reason: 'the call with Ada goes on');
      expect(find.text('Edit Contact'), findsNothing);

      await tester.pump(const Duration(seconds: 10));
    });

    testWidgets('typing in the nickname field renames the contact as it goes',
        (WidgetTester tester) async {
      await pumpRow(tester, ContactWidget(contact: grace));

      await tester.tap(find.text('Grace Hopper (ENIAC)'));
      await tester.pumpAndSettle();

      final Finder field = textFieldLabelled('Nickname');
      expect(tester.widget<EditableText>(field).controller.text,
          'Grace Hopper (ENIAC)',
          reason: 'the field starts with the current nickname');

      await tester.enterText(field, 'Amazing Grace 🐞');
      await tester.pump();
      expect(grace.nickname(), 'Amazing Grace 🐞',
          reason: 'each keystroke is written to the contact');

      await tester.tap(buttonOf(find.text('Save')));
      await tester.pumpAndSettle();
      expect(find.text('Edit Contact'), findsNothing);
      expect(grace.nickname(), 'Amazing Grace 🐞');
    });

    testWidgets('a nickname field left blank keeps the name',
        (WidgetTester tester) async {
      await pumpRow(tester, ContactWidget(contact: grace));
      await tester.tap(find.text('Grace Hopper (ENIAC)'));
      await tester.pumpAndSettle();
      final Finder field = textFieldLabelled('Nickname');

      for (final String blank in <String>['', '   ', '\u3000\t']) {
        await tester.enterText(field, blank);
        await tester.pump();
        expect(grace.nickname(), 'Grace Hopper (ENIAC)',
            reason: 'a contact always has a name to show and to ring with');
      }

      await tester.tap(buttonOf(find.text('Save')));
      await tester.pumpAndSettle();
      expect(find.text('Grace Hopper (ENIAC)'), findsOneWidget);
      expect(telepathy.updated.map(((String, double) saved) => saved.$1),
          everyElement('Grace Hopper (ENIAC)'));

      await tester.tap(find.text('Grace Hopper (ENIAC)'));
      await tester.pumpAndSettle();
      expect(tester.widget<EditableText>(field).controller.text,
          'Grace Hopper (ENIAC)',
          reason: 'the next edit starts from the name in use');
    });

    testWidgets('Esc and a click outside close the dialog and keep the edit',
        (WidgetTester tester) async {
      await pumpRow(tester, ContactWidget(contact: grace));
      int saves = 0;
      harness.profilesController.addListener(() => saves++);

      await tester.tap(find.text('Grace Hopper (ENIAC)'));
      await tester.pumpAndSettle();
      await tester.enterText(textFieldLabelled('Nickname'), 'Grace Brewster');
      await tester.pump();
      await pressEscape(tester);
      expect(find.text('Edit Contact'), findsNothing);
      expect(grace.nickname(), 'Grace Brewster');
      expect(saves, greaterThan(0));

      final int savesBefore = saves;
      // The row may show either name, depending on when it rebuilt.
      await tester.tap(find.textContaining('Grace').first);
      await tester.pumpAndSettle();
      expect(find.text('Edit Contact'), findsOneWidget);
      await tester.tapAt(const Offset(4, 4));
      await tester.pumpAndSettle();
      expect(find.text('Edit Contact'), findsNothing);
      expect(saves, greaterThan(savesBefore));
    });
  });

  group('room row', () {
    late Room room;

    setUp(() {
      room = Room(
        id: 'room-retro',
        peerIds: const ['layout-peer-id', 'peer-ada', 'peer-ñandú'],
        nickname: 'Friday Retro · Q4',
      );
      harness.addRoom(room);
    });

    testWidgets('copy puts the room on the clipboard and shows a 1 s toast',
        (WidgetTester tester) async {
      final List<String> copied = <String>[];
      tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
          SystemChannels.platform, (MethodCall call) async {
        if (call.method == 'Clipboard.setData') {
          copied.add(
              (call.arguments as Map<Object?, Object?>)['text']! as String);
        }
        return null;
      });
      addTearDown(() => tester.binding.defaultBinaryMessenger
          .setMockMethodCallHandler(SystemChannels.platform, null));

      await pumpRow(tester, RoomWidget(room: room));
      await tester
          .tap(buttonOf(find.bySemanticsLabel('Copy room details icon')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 200));

      expect(copied, [room.toShareableFormat()]);
      expect(find.text('Room details copied'), findsOneWidget);
      expect(find.text('Edit Room'), findsNothing,
          reason: 'the copy button does not open the row dialog');

      await tester.pump(const Duration(milliseconds: 600));
      expect(find.text('Room details copied'), findsOneWidget,
          reason: 'the toast stays up for its full second');

      await tester.pump(const Duration(milliseconds: 400));
      await tester.pumpAndSettle();
      expect(find.text('Room details copied'), findsNothing);
    });

    testWidgets('a copy the system refuses is reported',
        (WidgetTester tester) async {
      tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
          SystemChannels.platform, (MethodCall call) async {
        if (call.method == 'Clipboard.setData') {
          throw PlatformException(code: 'clipboard', message: 'no clipboard');
        }
        return null;
      });
      addTearDown(() => tester.binding.defaultBinaryMessenger
          .setMockMethodCallHandler(SystemChannels.platform, null));

      await pumpRow(tester, RoomWidget(room: room));
      await tester
          .tap(buttonOf(find.bySemanticsLabel('Copy room details icon')));
      await tester.pumpAndSettle();

      expect(find.text('Copy failed'), findsOneWidget);
      expect(find.text('Failed to copy room details to clipboard'),
          findsOneWidget);
      expect(find.text('Room details copied'), findsNothing);
    });

    testWidgets('delete asks first: Cancel keeps the room, Delete removes it',
        (WidgetTester tester) async {
      await pumpRow(tester, RoomWidget(room: room));

      await tester.tap(find.text('Friday Retro · Q4'));
      await tester.pumpAndSettle();
      expect(find.text('3 members'), findsOneWidget);
      await tester.tap(buttonOf(find.bySemanticsLabel('Delete room icon')));
      await tester.pumpAndSettle();

      await tester.tap(buttonOf(find.text('Cancel')));
      await tester.pumpAndSettle();
      expect(find.text('Are you sure you want to delete this room?'),
          findsNothing);
      expect(find.text('Edit Room'), findsOneWidget,
          reason: 'cancelling the confirmation keeps editing');
      expect(harness.profilesController.rooms, contains('room-retro'));

      await tester.tap(buttonOf(find.bySemanticsLabel('Delete room icon')));
      await tester.pumpAndSettle();
      await tester.tap(buttonOf(find.text('Delete')));
      await tester.pumpAndSettle();

      expect(harness.profilesController.rooms, isNot(contains('room-retro')));
      expect(find.text('Edit Room'), findsNothing);
    });

    testWidgets('a new nickname is only applied when Save is pressed',
        (WidgetTester tester) async {
      await pumpRow(tester, RoomWidget(room: room));

      await tester.tap(find.text('Friday Retro · Q4'));
      await tester.pumpAndSettle();
      final Finder field = textFieldLabelled('Nickname');
      expect(tester.widget<EditableText>(field).controller.text,
          'Friday Retro · Q4');

      await tester.enterText(field, 'Retro (renamed)');
      await tester.pump();
      expect(room.nickname, 'Friday Retro · Q4',
          reason: 'typing alone does not rename the room');

      await tester.tap(buttonOf(find.text('Save')));
      await tester.pumpAndSettle();
      expect(find.text('Edit Room'), findsNothing);
      expect(room.nickname, 'Retro (renamed)');
      expect(find.text('Retro (renamed)'), findsOneWidget,
          reason: 'the row shows the new name');

      await letSavesFinish(tester);
      final String? stored = await tester.runAsync<String?>(() =>
          const FlutterSecureStorage().read(key: 'layout-test-profile-rooms'));
      expect(jsonDecode(stored!)['room-retro']['nickname'], 'Retro (renamed)',
          reason: 'the new name is there after a restart');
    });

    testWidgets('a room keeps its name when the new one is blank or too long',
        (WidgetTester tester) async {
      await pumpRow(tester, RoomWidget(room: room));
      await tester.tap(find.text('Friday Retro · Q4'));
      await tester.pumpAndSettle();
      final Finder field = textFieldLabelled('Nickname');

      Future<void> refuse(String name, String reason) async {
        await tester.enterText(field, name);
        await tester.tap(buttonOf(find.text('Save')));
        await tester.pumpAndSettle();
        expect(find.text(reason), findsOneWidget);
        expect(room.nickname, 'Friday Retro · Q4');
        await tester.tap(buttonOf(find.text('Close')));
        await tester.pumpAndSettle();
        expect(find.text('Edit Room'), findsOneWidget,
            reason: 'the editor stays open for another name');
      }

      await refuse('', 'A room needs a name');
      await refuse(' \u3000 ', 'A room needs a name');
      await refuse('é' * (Room.maxNameLength + 1),
          'A room name can have at most 256 characters');

      // What the add form accepts: the longest name, without the spaces
      // around it.
      final String longest = 'é' * Room.maxNameLength;
      await tester.enterText(field, '  $longest ');
      await tester.tap(buttonOf(find.text('Save')));
      await tester.pumpAndSettle();
      expect(find.text('Edit Room'), findsNothing);
      expect(room.nickname, longest);
    });

    testWidgets('the edit dialog names members who are contacts',
        (WidgetTester tester) async {
      // The contact's id differs from its peer id, as a stored contact's does.
      harness.addContact(FakeContact(
          id: 'contact-ada',
          peerId: 'peer-ada',
          contactNickname: 'Ada Lovelace'));

      await pumpRow(tester, RoomWidget(room: room));

      await tester.tap(find.text('Friday Retro · Q4'));
      await tester.pumpAndSettle();

      expect(find.text('Ada Lovelace'), findsOneWidget,
          reason: 'a member who is a contact is named, not "Anonymous"');
      expect(find.text('Anonymous'), findsOneWidget,
          reason: 'a member who is not a contact stays anonymous');
      expect(find.text('You'), findsOneWidget);
    });

    testWidgets('Esc closes the dialog and drops an unsaved rename',
        (WidgetTester tester) async {
      await pumpRow(tester, RoomWidget(room: room));

      await tester.tap(find.text('Friday Retro · Q4'));
      await tester.pumpAndSettle();
      await tester.enterText(textFieldLabelled('Nickname'), 'Never saved');
      await tester.pump();
      await pressEscape(tester);

      expect(find.text('Edit Room'), findsNothing);
      expect(room.nickname, 'Friday Retro · Q4');

      await tester.tap(find.text('Friday Retro · Q4'));
      await tester.pumpAndSettle();
      expect(
          tester
              .widget<EditableText>(textFieldLabelled('Nickname'))
              .controller
              .text,
          'Friday Retro · Q4',
          reason: 'the next edit starts from the saved name');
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
