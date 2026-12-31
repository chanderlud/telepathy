import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:provider/single_child_widget.dart';
import 'package:telepathy/controllers/profiles/profiles_controller.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/calls/accept_call_prompt.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/contacts/contact_widget.dart';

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
