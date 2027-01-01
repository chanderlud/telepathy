import 'dart:convert';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:provider/single_child_widget.dart';
import 'package:telepathy/controllers/profiles/profiles_controller.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/models/index.dart';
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

  /// Lets the profile controller's queue of saves run. It started outside the
  /// test's fake clock, so it moves on only when both clocks run.
  Future<void> letSavesFinish(WidgetTester tester) async {
    for (int turn = 0; turn < 10; turn++) {
      await tester.runAsync(() => Future<void>.delayed(Duration.zero));
      await tester.pump();
    }
  }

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
}
