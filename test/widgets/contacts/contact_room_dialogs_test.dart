import 'dart:async';
import 'dart:convert';
import 'dart:io';

// The file type the picker's platform interface hands out; the app reaches
// it only through file_picker.
// ignore: depend_on_referenced_packages
import 'package:cross_file/cross_file.dart';
import 'package:file_picker/file_picker.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart'
    show FlutterSecureStorage;
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:provider/single_child_widget.dart';
import 'package:telepathy/controllers/profiles_controller.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/utils/dialog_utils.dart';
import 'package:telepathy/core/utils/contact_picture.dart';
import 'package:telepathy/models/index.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/contacts/contact_widget.dart';
import 'package:telepathy/widgets/contacts/contacts_list.dart';
import 'package:telepathy/widgets/contacts/room_widget.dart';

import '../../support/control_finders.dart';
import '../../support/fake_contact.dart';
import '../../support/test_page.dart';
import '../../support/test_pictures.dart';
import '../home/support/layout_harness.dart';

/// Records the backend calls the contact and room dialogs make. Everything
/// else falls through to the harness fake.
class _RecordingTelepathy extends FakeTelepathy {
  final List<String> stoppedSessions = <String>[];
  int outputVolumeUpdates = 0;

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

/// Stands in for the platform picker, which has no implementation in widget
/// tests. It records what was asked for and answers with [answer].
class _Picker extends FilePickerPlatform {
  _Picker(this.answer);

  final Future<PlatformFile?> answer;
  FileType? requestedType;
  String? dialogTitle;

  @override
  Future<PlatformFile?> pickFile({
    String? dialogTitle,
    String? initialDirectory,
    FileType type = FileType.any,
    List<String>? allowedExtensions,
    Function(FilePickerStatus)? onFileLoading,
    int compressionQuality = 0,
    AndroidOptions androidOptions = const AndroidOptions(),
    DarwinOptions darwinOptions = const DarwinOptions(),
    WindowsOptions windowsOptions = const WindowsOptions(),
    LinuxOptions linuxOptions = const LinuxOptions(),
    WebOptions webOptions = const WebOptions(),
  }) {
    requestedType = type;
    this.dialogTitle = dialogTitle;
    return answer;
  }
}

/// A picked file, the way the web and mobile pickers report one: bytes
/// with a name and no path. A null [bytes] fails the read, like a file
/// that was moved or locked after it was picked.
final class _PickedFile extends PlatformFile {
  _PickedFile(this.name, this.bytes);

  @override
  final String name;

  final Uint8List? bytes;

  @override
  Uri get uri => Uri.parse('content://media/external/images/media/2041');

  @override
  XFile get xFile => throw UnsupportedError('The file is not on disk');

  @override
  int? lengthSync() => bytes?.length;

  @override
  Future<int?> length() async => bytes?.length;

  @override
  Future<Uint8List> readAsBytes() async =>
      bytes ??
      (throw const FileSystemException(
          'Permission denied', '/home/grace/Pictures/portrait.jpg'));

  @override
  Stream<Uint8List> readAsByteStream() =>
      Stream<Uint8List>.fromFuture(readAsBytes());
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

  /// What the app does when [caller] rings and the user accepts (the
  /// acceptCall callback in lib/main.dart): the prompt opens on the root
  /// navigator, above whatever is showing, and the accepted call starts
  /// connecting.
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

      // Esc closes the dialog like Save, and the change is saved.
      int saves = 0;
      harness.profilesController.addListener(() => saves++);
      await pressEscape(tester);
      expect(find.text('Edit Contact'), findsNothing);
      expect(saves, greaterThan(0), reason: 'closing saves the contacts');
      expect(grace.volumes.last, closeTo(7.5, 0.01));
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
      expect(
          harness.stateController
              .handleConnectedEvent(harness.stateController.currentCallAttempt),
          isTrue);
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

  group('contact picture', () {
    const String pictureKey =
        'layout-test-profile-contact-picture-peer-grace-hopper';
    late _VolumeContact grace;
    late FilePickerPlatform realPicker;

    setUp(() {
      grace = _VolumeContact(
          id: 'peer-grace-hopper', contactNickname: 'Grace Hopper (ENIAC)');
      harness.addContact(grace);
      realPicker = FilePickerPlatform.instance;
      addTearDown(() => FilePickerPlatform.instance = realPicker);
    });

    /// Opens the edit dialog from Grace's row with [picker] answering.
    Future<void> openEditor(WidgetTester tester, _Picker picker) async {
      FilePickerPlatform.instance = picker;
      await pumpRow(tester, ContactWidget(contact: grace));
      await tester.tap(find.text('Grace Hopper (ENIAC)'));
      await tester.pumpAndSettle();
    }

    /// Lets the picked file's decode, which runs on the engine, finish.
    Future<void> waitFor(WidgetTester tester, bool Function() done) async {
      for (int i = 0; i < 200 && !done(); i++) {
        await tester.runAsync(
            () => Future<void>.delayed(const Duration(milliseconds: 5)));
        await tester.pump();
      }
      expect(done(), isTrue);
      await tester.pumpAndSettle();
    }

    Uint8List? pictureOf(TpAvatar avatar) =>
        (avatar.image as MemoryImage?)?.bytes;

    VoidCallback? onPressedOf(WidgetTester tester, String label) => tester
        .widget<TpButton>(find.ancestor(
            of: find.text(label), matching: find.byType(TpButton)))
        .onPressed;

    Future<String?> savedPicture(WidgetTester tester) =>
        tester.runAsync<String?>(
            () => const FlutterSecureStorage().read(key: pictureKey));

    testWidgets(
        'a chosen photo is cropped, saved and shown in the dialog and the row, '
        'and Remove Picture takes it away', (WidgetTester tester) async {
      final Uint8List photo =
          (await tester.runAsync(() => centredSubjectPng(1200, 800)))!;
      final _Picker picker = _Picker(Future<PlatformFile?>.value(
          _PickedFile('IMG_2041 Grace at the console.png', photo)));
      await openEditor(tester, picker);

      expect(find.bySemanticsLabel('No contact picture'), findsOneWidget);
      expect(find.text('Remove Picture'), findsNothing);

      await tester.tap(buttonOf(find.text('Choose Picture')));
      await waitFor(tester,
          () => harness.profilesController.contactPicture(grace.id()) != null);

      expect(picker.requestedType, FileType.image);
      expect(picker.dialogTitle, 'Choose a picture for Grace Hopper (ENIAC)');
      final Uint8List stored =
          harness.profilesController.contactPicture(grace.id())!;
      final DecodedPicture decoded =
          (await tester.runAsync(() => DecodedPicture.decode(stored)))!;
      expect((decoded.width, decoded.height), (128, 128));
      expect(await savedPicture(tester), base64Encode(stored));

      expect(find.bySemanticsLabel('Contact picture'), findsOneWidget);
      expect(find.text('Change Picture'), findsOneWidget);
      final List<TpAvatar> avatars =
          tester.widgetList<TpAvatar>(find.byType(TpAvatar)).toList();
      expect(avatars.map((TpAvatar a) => a.radius), <double>[17, 32],
          reason: 'the row and the dialog');
      for (final TpAvatar avatar in avatars) {
        expect(pictureOf(avatar), same(stored));
      }

      await tester.tap(buttonOf(find.text('Remove Picture')));
      await tester.pumpAndSettle();

      expect(harness.profilesController.contactPicture(grace.id()), isNull);
      expect(await savedPicture(tester), isNull);
      expect(find.bySemanticsLabel('No contact picture'), findsOneWidget);
      expect(find.text('Choose Picture'), findsOneWidget);
      for (final TpAvatar avatar
          in tester.widgetList<TpAvatar>(find.byType(TpAvatar))) {
        expect(pictureOf(avatar), isNull);
      }
    });

    testWidgets('hovering a row with a picture shows the edit icon over it',
        (WidgetTester tester) async {
      final Uint8List picture = (await tester.runAsync(() async =>
          prepareContactPicture(await centredSubjectPng(300, 300))))!;
      await tester.runAsync(
          () => harness.profilesController.setContactPicture(grace, picture));
      await pumpRow(tester, ContactWidget(contact: grace));

      TpAvatar rowAvatar() => tester.widget<TpAvatar>(find.byType(TpAvatar));
      expect(pictureOf(rowAvatar()), same(picture));
      expect(rowAvatar().child, isNull, reason: 'the picture stands alone');

      final TestGesture mouse =
          await tester.createGesture(kind: PointerDeviceKind.mouse);
      addTearDown(mouse.removePointer);
      await mouse.addPointer(location: Offset.zero);
      await mouse.moveTo(tester.getCenter(find.text('Grace Hopper (ENIAC)')));
      await tester.pumpAndSettle();

      expect(pictureOf(rowAvatar()), same(picture));
      expect((rowAvatar().child! as TpIcon).asset, TpIcons.edit);
    });

    testWidgets('a file that is not a picture is refused with an explanation',
        (WidgetTester tester) async {
      await openEditor(
          tester,
          _Picker(Future<PlatformFile?>.value(_PickedFile('Rechnung März.pdf',
              Uint8List.fromList(utf8.encode('%PDF-1.7\n'))))));

      await tester.tap(buttonOf(find.text('Choose Picture')));
      await waitFor(
          tester, () => find.text('Picture not changed').evaluate().isNotEmpty);

      expect(find.text('Telepathy could not read that file as a picture.'),
          findsOneWidget);
      expect(harness.profilesController.contactPicture(grace.id()), isNull);
      expect(await savedPicture(tester), isNull);

      await tester.tap(buttonOf(find.text('Close')));
      await tester.pumpAndSettle();
      expect(find.text('Edit Contact'), findsOneWidget);
      expect(onPressedOf(tester, 'Choose Picture'), isNotNull,
          reason: 'another file can be chosen');
    });

    testWidgets('a picked file that cannot be read is reported',
        (WidgetTester tester) async {
      await openEditor(
          tester,
          _Picker(
              Future<PlatformFile?>.value(_PickedFile('portrait.jpg', null))));

      await tester.tap(buttonOf(find.text('Choose Picture')));
      await waitFor(
          tester, () => find.text('Picture not changed').evaluate().isNotEmpty);

      expect(find.text('Telepathy could not open or save that picture.'),
          findsOneWidget);
      expect(harness.profilesController.contactPicture(grace.id()), isNull);
    });

    testWidgets(
        'the picture buttons wait while the picker is open, and closing it '
        'without a file changes nothing', (WidgetTester tester) async {
      // Made in the test body so it completes in the test's zone.
      final Completer<PlatformFile?> open = Completer<PlatformFile?>();
      await openEditor(tester, _Picker(open.future));

      await tester.tap(buttonOf(find.text('Choose Picture')));
      await tester.pump();
      expect(onPressedOf(tester, 'Choose Picture'), isNull);

      open.complete(null);
      await tester.pumpAndSettle();

      expect(onPressedOf(tester, 'Choose Picture'), isNotNull);
      expect(find.text('Picture not changed'), findsNothing);
      expect(harness.profilesController.contactPicture(grace.id()), isNull);
      expect(find.bySemanticsLabel('No contact picture'), findsOneWidget);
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
