import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:provider/single_child_widget.dart';
import 'package:telepathy/controllers/profiles/profiles_controller.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/controllers/statistics_controller.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/core/testing/mock_backend.dart';
import 'package:telepathy/models/room_details.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/call/room_details_widget.dart';
import 'package:telepathy/widgets/contacts/add_entry/add_entry_dialog.dart';

import '../../../support/control_finders.dart';
import '../../../support/fake_contact.dart';
import '../../../support/test_page.dart';
import '../../home/support/layout_harness.dart';

/// The harness fake plus `startSession`. The delays of the full [MockTelepathy]
/// outlive the widget tree and fail the pending-timer check.
class _TestTelepathy extends FakeTelepathy {
  @override
  Future<void> startSession({required Contact contact}) async {}
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUpAll(Harness.loadAppFont);

  List<SingleChildWidget> providersFor(Harness harness) => [
        ChangeNotifierProvider<ProfilesController>.value(
            value: harness.profilesController),
        ChangeNotifierProvider<StatisticsController>(
            create: (_) => StatisticsController()),
        ChangeNotifierProvider<StateController>.value(
            value: harness.stateController),
        Provider<Telepathy>.value(value: _TestTelepathy()),
        Provider<SoundPlayer>.value(value: FakeSoundPlayer()),
      ];

  Widget buildDialogApp(Harness harness) {
    return buildPageInShell(
      const Center(child: AddEntryDialog()),
      bundle: SvgAwareAssetBundle(),
      providers: providersFor(harness),
    );
  }

  void putOnClipboard(String text) {
    final TestDefaultBinaryMessenger messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(
        SystemChannels.platform,
        (call) async => call.method == 'Clipboard.getData'
            ? <String, dynamic>{'text': text}
            : null);
    addTearDown(() =>
        messenger.setMockMethodCallHandler(SystemChannels.platform, null));
  }

  testWidgets('chooser offers contact and room cards', (tester) async {
    final harness = await Harness.create();
    await tester.pumpWidget(buildDialogApp(harness));

    expect(find.text('Add New'), findsOneWidget);
    expect(find.text('Contact'), findsOneWidget);
    expect(find.text('Room'), findsOneWidget);
    expect(find.text('Call one person directly'), findsOneWidget);
    expect(find.text('Group call with several peers'), findsOneWidget);
    expect(svgIcon('Back'), findsNothing);

    await tester.tap(find.text('Room'));
    await tester.pumpAndSettle();
    await tester.tap(svgIcon('Back'));
    await tester.pumpAndSettle();
    expect(find.text('Add New'), findsOneWidget);
  });

  for (final (String card, String field) in <(String, String)>[
    ('Contact', 'Nickname'),
    ('Room', 'Room name'),
  ]) {
    testWidgets('a name can be typed as soon as $card is chosen',
        (tester) async {
      final harness = await Harness.create();
      await tester.pumpWidget(buildDialogApp(harness));
      await tester.tap(find.text(card));
      await tester.pumpAndSettle();

      tester.testTextInput.enterText('Zoë Müller');
      await tester.pump();

      expect(
          tester.widget<EditableText>(textFieldLabelled(field)).controller.text,
          'Zoë Müller');
    });
  }

  testWidgets('Enter on an empty member field says nothing', (tester) async {
    final harness = await Harness.create();
    await tester.pumpWidget(buildDialogApp(harness));
    await tester.tap(find.text('Room'));
    await tester.pumpAndSettle();

    await tester.enterText(textFieldLabelled('Peer ID'), '  ');
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pump();

    expect(find.text('The provided peer ID is invalid'), findsNothing);
  });

  testWidgets('add contact validates duplicates inline and adds the contact',
      (tester) async {
    final harness = await Harness.create();
    harness.addContact(
        FakeContact(id: 'peer-existing', contactNickname: 'Existing'));

    await tester.pumpWidget(buildDialogApp(harness));
    await tester.tap(find.text('Contact'));
    await tester.pumpAndSettle();

    // submit stays disabled until both fields have text
    final submit = buttonOf(find.text('Add Contact'));
    expect(tester.getSemantics(submit), isEnabledControl(false));

    await tester.enterText(textFieldLabelled('Nickname'), 'New Friend');
    await tester.enterText(textFieldLabelled('Peer ID'), 'peer-existing');
    await tester.pump();
    expect(tester.getSemantics(submit), isEnabledControl(true),
        reason: 'both fields have text');

    await tester.tap(submit);
    await tester.pumpAndSettle();

    expect(
        find.text('A contact for this peer ID already exists'), findsOneWidget);
    expect(harness.profilesController.contacts, hasLength(1));

    // fixing the peer id clears the error and submits successfully
    await tester.enterText(textFieldLabelled('Peer ID'), 'peer-new');
    await tester.tap(submit);
    await tester.pumpAndSettle();

    expect(harness.profilesController.contacts, hasLength(2));
    expect(harness.profilesController.contacts.values.last.nickname(),
        'New Friend');
  });

  testWidgets('add room builds members as chips and creates the room',
      (tester) async {
    final harness = await Harness.create();
    harness.addContact(FakeContact(id: 'peer-ada', contactNickname: 'Ada'));

    await tester.pumpWidget(buildDialogApp(harness));
    await tester.tap(find.text('Room'));
    await tester.pumpAndSettle();

    // nickname-only keeps submit disabled: members are required
    await tester.enterText(textFieldLabelled('Room name'), 'Study Group');
    await tester.pump();
    final submit = buttonOf(find.text('Create Room'));
    expect(tester.getSemantics(submit), isEnabledControl(false));

    // add a member by peer id; it shows up as a removable chip
    await tester.enterText(textFieldLabelled('Peer ID'), 'peer-bob');
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pump();

    expect(find.text('peer-bob'), findsOneWidget);
    expect(tester.getSemantics(submit), isEnabledControl(true),
        reason: 'a name and one member make the room valid');

    // a second member can be removed again through its named chip button
    await tester.enterText(textFieldLabelled('Peer ID'), 'peer-zoë');
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pump();
    expect(find.text('peer-zoë'), findsOneWidget);
    await tester.tap(buttonOf(find.bySemanticsLabel('Remove peer-zoë')));
    await tester.pump();
    expect(find.text('peer-zoë'), findsNothing);
    expect(find.text('peer-bob'), findsOneWidget);

    await tester.tap(submit);
    await tester.pumpAndSettle();

    expect(harness.profilesController.rooms, hasLength(1));
    final Room room = harness.profilesController.rooms.values.single;
    expect(room.nickname, 'Study Group');
    // the local profile is always added as a member
    expect(room.peerIds, containsAll(['peer-bob', 'layout-peer-id']));
    expect(room.peerIds, isNot(contains('peer-zoë')));
  });

  testWidgets('add room adds the contact picked in the Contact select',
      (tester) async {
    final harness = await Harness.create();
    harness.addContact(FakeContact(
        id: 'contact-ada',
        peerId: 'peer-ada',
        contactNickname: 'Ada Lovelace'));
    harness.addContact(FakeContact(
        id: 'contact-grace',
        peerId: 'peer-grace',
        contactNickname: 'Grace Hopper'));

    await tester.pumpWidget(buildDialogApp(harness));
    await tester.tap(find.text('Room'));
    await tester.pumpAndSettle();

    final Finder dialog = find.byType(AddEntryDialog);
    final Finder addContact =
        buttonOf(find.bySemanticsLabel('Add contact to room'));

    // The select starts on the first contact; open it and pick the second.
    expect(find.descendant(of: dialog, matching: find.text('Ada Lovelace')),
        findsOneWidget);
    expect(find.text('Grace Hopper'), findsNothing);
    await tester.tap(find.bySemanticsLabel('Contact'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Grace Hopper'));
    await tester.pumpAndSettle();
    expect(find.text('Grace Hopper'), findsOneWidget,
        reason: 'the menu closed and the trigger shows the choice');

    await tester.tap(addContact);
    await tester.pump();
    expect(find.bySemanticsLabel('Remove Grace Hopper'), findsOneWidget,
        reason: 'the picked contact became a member chip');
    expect(find.bySemanticsLabel('Remove Ada Lovelace'), findsNothing);

    // The added contact leaves the select, which falls back to the next
    // remaining contact instead of adding Grace a second time.
    await tester.tap(addContact);
    await tester.pump();
    expect(find.text('This peer ID is already in the room'), findsNothing);
    expect(find.bySemanticsLabel('Remove Ada Lovelace'), findsOneWidget);
    expect(find.bySemanticsLabel('Contact'), findsNothing,
        reason: 'with every contact added the select is hidden');

    await tester.enterText(textFieldLabelled('Room name'), 'Compilers 101');
    await tester.pump();
    await tester.tap(buttonOf(find.text('Create Room')));
    await tester.pumpAndSettle();
    expect(harness.profilesController.rooms.values.single.peerIds,
        containsAll(['peer-ada', 'peer-grace', 'layout-peer-id']));
  });

  testWidgets('add room reports invalid clipboard contents inline',
      (tester) async {
    final harness = await Harness.create();

    await tester.pumpWidget(buildDialogApp(harness));
    await tester.tap(find.text('Room'));
    await tester.pumpAndSettle();

    putOnClipboard('not room details');

    await tester.tap(find.text('Paste room details'));
    await tester.pumpAndSettle();

    expect(
        find.text('Clipboard text is not valid room details'), findsOneWidget);
  });

  for (final (String card, Finder Function() paste)
      in <(String, Finder Function())>[
    ('Contact', () => buttonOf(find.bySemanticsLabel('Paste peer ID'))),
    ('Room', () => find.text('Paste room details')),
  ]) {
    testWidgets(
        'a clipboard that answers after the ${card.toLowerCase()} form '
        'closed is ignored', (tester) async {
      final harness = await Harness.create();
      final clipboard = Completer<Map<String, dynamic>?>();
      final TestDefaultBinaryMessenger messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      messenger.setMockMethodCallHandler(
          SystemChannels.platform,
          (call) async =>
              call.method == 'Clipboard.getData' ? clipboard.future : null);
      addTearDown(() =>
          messenger.setMockMethodCallHandler(SystemChannels.platform, null));

      await tester.pumpWidget(buildDialogApp(harness));
      await tester.tap(find.text(card));
      await tester.pumpAndSettle();
      await tester.tap(paste());
      await tester.pump();

      // The dialog goes away while the system still reads the clipboard.
      await tester.pumpWidget(buildPageInShell(
        const Center(child: Text('Telepathy home')),
        bundle: SvgAwareAssetBundle(),
        providers: providersFor(harness),
      ));
      clipboard.complete(<String, dynamic>{'text': 'peer-late'});
      await tester.pumpAndSettle();

      expect(find.text('Telepathy home'), findsOneWidget);
      expect(harness.profilesController.contacts, isEmpty);
      expect(harness.profilesController.rooms, isEmpty);
    });
  }

  testWidgets('room details that are too large are refused before they show',
      (tester) async {
    final harness = await Harness.create();
    await tester.pumpWidget(buildDialogApp(harness));
    await tester.tap(find.text('Room'));
    await tester.pumpAndSettle();

    Future<void> paste(String name, int members) async {
      putOnClipboard(serializeRoomDetails(
          name, [for (int i = 0; i < members; i++) 'peer-$i']));
      await tester.ensureVisible(find.text('Paste room details'));
      await tester.tap(find.text('Paste room details'));
      await tester.pumpAndSettle();
    }

    String shownName() => tester
        .widget<EditableText>(textFieldLabelled('Room name'))
        .controller
        .text;

    await paste('Town hall', Room.maxMembers);
    expect(find.text('A room can have at most 256 members, including you'),
        findsOneWidget);
    expect(find.byType(TpChip), findsNothing);
    expect(shownName(), isEmpty);

    await paste('x' * (Room.maxNameLength + 1), 2);
    expect(find.text('A room name can have at most 256 characters'),
        findsOneWidget);
    expect(find.byType(TpChip), findsNothing);
    expect(shownName(), isEmpty);

    // With the local user this is exactly the limit.
    await paste('Town hall', Room.maxMembers - 1);
    expect(find.byType(TpChip), findsNWidgets(Room.maxMembers - 1));
    expect(shownName(), 'Town hall');

    await tester.ensureVisible(textFieldLabelled('Peer ID'));
    await tester.enterText(textFieldLabelled('Peer ID'), 'peer-latecomer');
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pumpAndSettle();
    expect(find.text('A room can have at most 256 members, including you'),
        findsOneWidget);
    expect(find.byType(TpChip), findsNWidgets(Room.maxMembers - 1));
  });

  testWidgets('a room name typed past the limit is refused', (tester) async {
    final harness = await Harness.create();
    await tester.pumpWidget(buildDialogApp(harness));
    await tester.tap(find.text('Room'));
    await tester.pumpAndSettle();
    await tester.enterText(textFieldLabelled('Peer ID'), 'peer-bob');
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.enterText(
        textFieldLabelled('Room name'), 'x' * (Room.maxNameLength + 1));
    await tester.pump();

    await tester.tap(find.text('Create Room'));
    await tester.pumpAndSettle();

    expect(find.text('A room name can have at most 256 characters'),
        findsOneWidget);
    expect(harness.profilesController.rooms, isEmpty);
  });

  /// Opens [card] in a dialog the way the list header does.
  testWidgets('a member with a very long name can be taken out of a room again',
      (WidgetTester tester) async {
    final Harness harness = await Harness.create();
    final String name = 'Ada Lovelace, Countess of ' * 8;
    harness.addContact(FakeContact(id: 'peer-ada', contactNickname: name));
    await tester.pumpWidget(buildDialogApp(harness));
    await tester.tap(find.text('Room'));
    await tester.pumpAndSettle();
    expect(tester.takeException(), isNull, reason: 'the select has the name');

    await tester.tap(buttonOf(find.bySemanticsLabel('Add contact to room')));
    await tester.pump();
    expect(tester.takeException(), isNull, reason: 'the chip has the name');
    final Finder remove = buttonOf(find.bySemanticsLabel('Remove $name'));
    expect(tester.getRect(remove).right,
        lessThanOrEqualTo(tester.getRect(find.byType(TpDialog)).right));

    await tester.tap(remove);
    await tester.pump();
    expect(remove, findsNothing);
  });

  Future<Harness> openInDialog(WidgetTester tester, String card) async {
    final harness = await Harness.create();
    await tester.pumpWidget(buildPageInShell(
      Builder(
        builder: (BuildContext context) => TpButton(
          label: 'Add',
          onPressed: () => showTpDialog<void>(
              context: context, builder: (_) => const AddEntryDialog()),
        ),
      ),
      bundle: SvgAwareAssetBundle(),
      providers: providersFor(harness),
    ));
    await tester.tap(find.text('Add'));
    await tester.pumpAndSettle();
    await tester.tap(find.text(card));
    await tester.pumpAndSettle();
    return harness;
  }

  testWidgets('a contact is stored without outer spaces, and the dialog closes',
      (tester) async {
    final Harness harness = await openInDialog(tester, 'Contact');
    final Finder submit = buttonOf(find.text('Add Contact'));
    // The name field has the keyboard as soon as the form opens.
    tester.testTextInput.enterText('  Inês Álvarez ');
    await tester.pump();
    await tester.enterText(textFieldLabelled('Peer ID'), '   ');
    await tester.pump();
    expect(tester.getSemantics(submit), isEnabledControl(false));
    await tester.enterText(textFieldLabelled('Peer ID'), ' peer-ines ');
    await tester.enterText(textFieldLabelled('Nickname'), '  ');
    await tester.pump();
    expect(tester.getSemantics(submit), isEnabledControl(false));
    await tester.enterText(textFieldLabelled('Nickname'), '  Inês Álvarez ');
    await tester.pump();
    await tester.tap(submit);
    await tester.pumpAndSettle();

    final Contact contact = harness.profilesController.contacts.values.single;
    expect(contact.nickname(), 'Inês Álvarez');
    expect(contact.peerId(), 'peer-ines');
    expect(find.byType(AddEntryDialog), findsNothing);
  });

  testWidgets('a room is stored without outer spaces, and the dialog closes',
      (tester) async {
    final Harness harness = await openInDialog(tester, 'Room');
    final Finder submit = buttonOf(find.text('Create Room'));
    tester.testTextInput.enterText('   ');
    await tester.enterText(textFieldLabelled('Peer ID'), '  ');
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pump();
    expect(find.bySemanticsLabel(RegExp('^Remove')), findsNothing,
        reason: 'a blank ID is no member');

    // A real peer ID has 64 characters, and the chip shows both its ends.
    const String peer =
        'd75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a';
    await tester.enterText(textFieldLabelled('Peer ID'), peer);
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.enterText(textFieldLabelled('Peer ID'), 'sixteen-letters!');
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.enterText(textFieldLabelled('Peer ID'), 'seventeen-letters');
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pump();
    expect(find.text('d75a9801…07511a'), findsOneWidget);
    expect(find.text('sixteen-letters!'), findsOneWidget);
    expect(find.text('seventee…etters'), findsOneWidget);
    expect(tester.getSemantics(submit), isEnabledControl(false),
        reason: 'the name is blank');

    final String longest = 'x' * Room.maxNameLength;
    await tester.enterText(textFieldLabelled('Room name'), ' $longest ');
    await tester.pump();
    await tester.tap(submit);
    await tester.pumpAndSettle();

    final Room room = harness.profilesController.rooms.values.single;
    expect(room.nickname, longest);
    expect(room.peerIds, <String>[
      peer,
      'sixteen-letters!',
      'seventeen-letters',
      'layout-peer-id'
    ]);
    expect(find.byType(AddEntryDialog), findsNothing);
  });

  testWidgets('pasted room details with the longest name are taken',
      (tester) async {
    await openInDialog(tester, 'Room');
    final String longest = 'x' * Room.maxNameLength;
    putOnClipboard(
        serializeRoomDetails(longest, <String>['peer-a', 'layout-peer-id']));
    await tester.tap(find.text('Paste room details'));
    await tester.pumpAndSettle();

    expect(find.text(longest), findsOneWidget);
    expect(find.text('peer-a'), findsOneWidget);
    expect(find.text('layout-peer-id'), findsNothing,
        reason: 'the user is a member anyway');
  });

  group('add contact', () {
    String peerIdShown(WidgetTester tester) => tester
        .widget<EditableText>(textFieldLabelled('Peer ID'))
        .controller
        .text;

    Future<Harness> openForm(WidgetTester tester) async {
      final harness = await Harness.create(
        contactFactory: ({required nickname, required peerId}) =>
            peerId == 'peer-refused'
                ? throw const DartError(message: 'not a peer ID')
                : FakeContact(id: peerId, contactNickname: nickname),
      );
      await tester.pumpWidget(buildDialogApp(harness));
      await tester.tap(find.text('Contact'));
      await tester.pumpAndSettle();
      return harness;
    }

    testWidgets('refuses the own peer ID and one the backend rejects',
        (tester) async {
      final harness = await openForm(tester);
      final submit = buttonOf(find.text('Add Contact'));

      await tester.enterText(textFieldLabelled('Nickname'), 'Myself');
      await tester.enterText(textFieldLabelled('Peer ID'), 'layout-peer-id');
      await tester.pump();
      await tester.tap(submit);
      await tester.pump();
      expect(find.text('You cannot add yourself as a contact'), findsOneWidget);

      await tester.enterText(textFieldLabelled('Peer ID'), 'peer-refused');
      await tester.pump();
      expect(find.text('You cannot add yourself as a contact'), findsNothing,
          reason: 'typing clears the last error');
      await tester.tap(submit);
      await tester.pump();
      expect(find.text('Invalid peer ID'), findsOneWidget);
      expect(harness.profilesController.contacts, isEmpty);
      expect(textFieldLabelled('Peer ID'), findsOneWidget,
          reason: 'the form stays open for a correction');
    });

    testWidgets('takes the peer ID from the clipboard without its spaces',
        (tester) async {
      await openForm(tester);
      await tester.enterText(textFieldLabelled('Nickname'), 'Myself');
      await tester.enterText(textFieldLabelled('Peer ID'), 'layout-peer-id');
      await tester.pump();
      await tester.tap(buttonOf(find.text('Add Contact')));
      await tester.pump();
      expect(find.text('You cannot add yourself as a contact'), findsOneWidget);

      putOnClipboard('  peer-pasted\n');
      await tester.tap(buttonOf(find.bySemanticsLabel('Paste peer ID')));
      await tester.pumpAndSettle();

      expect(peerIdShown(tester), 'peer-pasted');
      expect(find.text('You cannot add yourself as a contact'), findsNothing);

      putOnClipboard('   ');
      await tester.tap(buttonOf(find.bySemanticsLabel('Paste peer ID')));
      await tester.pumpAndSettle();
      expect(peerIdShown(tester), 'peer-pasted',
          reason: 'a blank clipboard leaves the field alone');
    });

    for (final String field in <String>['Nickname', 'Peer ID']) {
      testWidgets(
          'Enter in the ${field.toLowerCase()} field adds the contact '
          'once both fields have text', (tester) async {
        final harness = await openForm(tester);
        final String other = field == 'Nickname' ? 'Peer ID' : 'Nickname';

        await tester.enterText(textFieldLabelled(field), 'peer-ada');
        await tester.pump();
        await tester.testTextInput.receiveAction(TextInputAction.done);
        await tester.pumpAndSettle();
        expect(harness.profilesController.contacts, isEmpty,
            reason: 'the other field is still empty');

        await tester.enterText(textFieldLabelled(other), 'peer-ada');
        await tester.enterText(textFieldLabelled(field), 'peer-ada');
        await tester.pump();
        await tester.testTextInput.receiveAction(TextInputAction.done);
        await tester.pumpAndSettle();
        expect(harness.profilesController.contacts.keys, <String>['peer-ada']);
      });
    }
  });

  testWidgets('add room explains each member it refuses', (tester) async {
    final harness = await Harness.create(
        peerIdValidator: (String peerId) => !peerId.contains('?'));
    await tester.pumpWidget(buildDialogApp(harness));
    await tester.tap(find.text('Room'));
    await tester.pumpAndSettle();

    Future<void> addMember(String peerId) async {
      await tester.enterText(textFieldLabelled('Peer ID'), peerId);
      await tester.testTextInput.receiveAction(TextInputAction.done);
      await tester.pump();
    }

    await addMember('peer-bob');
    expect(find.byType(TpChip), findsOneWidget);

    await addMember(' peer-bob ');
    expect(find.text('This peer ID is already in the room'), findsOneWidget);
    await addMember('layout-peer-id');
    expect(
        find.text('You are always a member of your own rooms'), findsOneWidget);
    await addMember('peer?');
    expect(find.text('The provided peer ID is invalid'), findsOneWidget);
    expect(find.byType(TpChip), findsOneWidget);

    putOnClipboard('  ');
    await tester.tap(find.text('Paste room details'));
    await tester.pumpAndSettle();
    expect(find.text('Clipboard does not contain any text'), findsOneWidget);

    putOnClipboard(
        serializeRoomDetails('Retro', <String>['peer-ada', 'peer?']));
    await tester.tap(find.text('Paste room details'));
    await tester.pumpAndSettle();
    expect(
        find.text('Room details contain an invalid peer ID'), findsOneWidget);
    expect(find.text('peer-bob'), findsOneWidget,
        reason: 'refused details leave the form as it was');
    expect(find.text('peer-ada'), findsNothing);
  });

  testWidgets('add room takes a refusal back once the members change',
      (tester) async {
    final harness = await Harness.create();
    harness.addContact(FakeContact(
        id: 'contact-ada',
        peerId: 'peer-ada',
        contactNickname: 'Ada Lovelace'));
    await tester.pumpWidget(buildDialogApp(harness));
    await tester.tap(find.text('Room'));
    await tester.pumpAndSettle();
    final Finder refusal = find.text('This peer ID is already in the room');

    Future<void> addMember(String peerId) async {
      await tester.enterText(textFieldLabelled('Peer ID'), peerId);
      await tester.testTextInput.receiveAction(TextInputAction.done);
      await tester.pump();
    }

    Future<void> addTwice(String peerId) async {
      await addMember(peerId);
      await addMember(peerId);
      expect(refusal, findsOneWidget);
    }

    await addTwice('peer-bob');
    // Typing takes it back too, so this member comes from the select.
    await tester.tap(buttonOf(find.bySemanticsLabel('Add contact to room')));
    await tester.pump();
    expect(find.bySemanticsLabel('Remove Ada Lovelace'), findsOneWidget);
    expect(refusal, findsNothing);

    await addTwice('peer-zoë');
    await tester.tap(buttonOf(find.bySemanticsLabel('Remove peer-zoë')));
    await tester.pump();
    expect(refusal, findsNothing);

    await addTwice('peer-inês');
    putOnClipboard(serializeRoomDetails('Retro', <String>['peer-ada']));
    await tester.tap(find.text('Paste room details'));
    await tester.pumpAndSettle();
    expect(refusal, findsNothing);
    expect(find.byType(TpChip), findsOneWidget);
  });

  testWidgets('add room refuses the members of a room that exists',
      (tester) async {
    final harness = await Harness.create();
    harness.addRoom(Room(
      id: 'peer-bob|layout-peer-id',
      peerIds: const <String>['peer-bob', 'layout-peer-id'],
      nickname: 'Retro',
    ));
    await tester.pumpWidget(buildDialogApp(harness));
    await tester.tap(find.text('Room'));
    await tester.pumpAndSettle();

    await tester.enterText(textFieldLabelled('Room name'), 'Retro again');
    await tester.enterText(textFieldLabelled('Peer ID'), 'peer-bob');
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pump();
    await tester.tap(find.text('Create Room'));
    await tester.pumpAndSettle();

    expect(find.text('It appears this room already exists'), findsOneWidget);
    expect(harness.profilesController.rooms, hasLength(1));
    expect(find.text('Create Room'), findsOneWidget);
  });

  testWidgets('add room finds a room that is stored under an older key',
      (tester) async {
    final harness = await Harness.create();
    harness.profilesController.rooms['room-of-an-older-version'] = Room(
      id: 'peer-bob|layout-peer-id',
      peerIds: const <String>['peer-bob', 'layout-peer-id'],
      nickname: 'Retro',
    );
    await tester.pumpWidget(buildDialogApp(harness));
    await tester.tap(find.text('Room'));
    await tester.pumpAndSettle();

    await tester.enterText(textFieldLabelled('Room name'), 'Retro again');
    await tester.enterText(textFieldLabelled('Peer ID'), 'peer-bob');
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pump();
    await tester.tap(find.text('Create Room'));
    await tester.pumpAndSettle();

    expect(find.text('It appears this room already exists'), findsOneWidget);
  });

  testWidgets('room details shows members grouped by online state',
      (tester) async {
    final harness = await Harness.create();
    const self = 'layout-peer-id';
    final room = Room(
      id: 'room-1',
      peerIds: const [self, 'peer-ada', 'peer-grace', 'peer-offline'],
      nickname: 'Weekend Gaming',
    );
    harness.addRoom(room);
    harness.addContact(FakeContact(id: 'peer-ada', contactNickname: 'Ada'));
    harness.addContact(FakeContact(id: 'peer-grace', contactNickname: 'Grace'));
    harness
        .addContact(FakeContact(id: 'peer-offline', contactNickname: 'Oscar'));

    harness.stateController.setPendingRoom(room);
    harness.stateController.promotePendingCall();
    harness.stateController.roomJoin('peer-ada');
    harness.stateController.roomJoin('peer-grace');

    await pumpPageInShell(
      tester,
      const RoomDetailsWidget(),
      bundle: SvgAwareAssetBundle(),
      providers: providersFor(harness),
    );
    await tester.pumpAndSettle();

    expect(find.text('Weekend Gaming'), findsOneWidget);
    expect(find.text('3/4 online'), findsOneWidget);
    expect(find.text('Offline'), findsOneWidget);
    expect(find.text('You'), findsOneWidget);
    expect(find.text('Ada'), findsOneWidget);
    expect(find.text('Grace'), findsOneWidget);
    expect(find.text('Oscar'), findsOneWidget);
  });
}
