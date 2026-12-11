import 'dart:async';
import 'dart:math' as math;
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/utils/contact_picture.dart';
import 'package:telepathy/core/utils/dialog_utils.dart';
import 'package:telepathy/core/utils/update_checker.dart';
import 'package:telepathy/widgets/contacts/add_entry_dialog.dart';

import 'support/golden_app.dart';

/// A 640 x 480 landscape portrait: a figure against a dusk sky, off the
/// square so the crop shows.
Future<Uint8List> _portraitPng() async {
  const double width = 640, height = 480;
  final ui.PictureRecorder recorder = ui.PictureRecorder();
  final Canvas canvas = Canvas(recorder);
  canvas.drawRect(
    const Rect.fromLTWH(0, 0, width, height),
    Paint()
      ..shader = ui.Gradient.linear(const Offset(0, 0), const Offset(0, height),
          const <Color>[Color(0xFF3E5C8A), Color(0xFFE9B872)]),
  );
  final Paint hair = Paint()..color = const Color(0xFF3A2A22);
  canvas.drawOval(
      Rect.fromCenter(
          center: const Offset(width / 2, height), width: 380, height: 300),
      Paint()..color = const Color(0xFF6D3B47));
  canvas.drawCircle(const Offset(width / 2, height * 0.46), 100, hair);
  canvas.drawCircle(const Offset(width / 2, height * 0.5), 84,
      Paint()..color = const Color(0xFFEFC4A1));
  canvas.drawArc(
      Rect.fromCircle(
          center: const Offset(width / 2, height * 0.44), radius: 92),
      math.pi,
      math.pi,
      true,
      hair);
  final ui.Picture picture = recorder.endRecording();
  final ui.Image image = await picture.toImage(width.toInt(), height.toInt());
  final ByteData png =
      (await image.toByteData(format: ui.ImageByteFormat.png))!;
  picture.dispose();
  image.dispose();
  return png.buffer.asUint8List();
}

/// Dialog goldens, each opened over the demo home screen.
void main() {
  goldenTest('dialog, add entry chooser', (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    await app.pump(tester);
    await tester.tap(svgAsset('Plus.svg'));
    await settle(tester);
    expect(find.text('Add New'), findsOneWidget);
    await expectGolden(tester, 'dialog_add_entry_chooser');
  });

  goldenTest('dialog, add contact form', (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    await app.pump(tester);
    await tester.tap(svgAsset('Plus.svg'));
    await settle(tester);
    await tester.tap(find.text('Contact'));
    await settle(tester);
    expect(find.text('Add Contact'), findsWidgets);
    await expectGolden(tester, 'dialog_add_contact');
  });

  goldenTest('dialog, add contact duplicate peer error',
      (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    await app.pump(tester);
    await tester.tap(svgAsset('Plus.svg'));
    await settle(tester);
    await tester.tap(find.text('Contact'));
    await settle(tester);
    final Finder fields = find.descendant(
        of: find.byType(AddEntryDialog), matching: find.byType(EditableText));
    await tester.enterText(fields.at(0), 'Grace (work laptop)');
    await tester.enterText(fields.at(1), 'mock-peer-grace');
    await settle(tester, steps: 2);
    await tester.tap(find.text('Add Contact').last);
    await settle(tester, steps: 3);
    expect(
        find.text('A contact for this peer ID already exists'), findsOneWidget);
    await expectGolden(tester, 'dialog_add_contact_error');
  });

  goldenTest('dialog, add room form', (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    await app.pump(tester);
    await tester.tap(svgAsset('Plus.svg'));
    await settle(tester);
    await tester.tap(find.text('Room'));
    await settle(tester);
    expect(find.text('Add Room'), findsOneWidget);
    await expectGolden(tester, 'dialog_add_room');
  });

  goldenTest('dialog, add room form with members', (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    await app.pump(tester);
    await tester.tap(svgAsset('Plus.svg'));
    await settle(tester);
    await tester.tap(find.text('Room'));
    await settle(tester);
    final Finder dialog = find.byType(AddEntryDialog);
    final Finder fields =
        find.descendant(of: dialog, matching: find.byType(EditableText));
    final Finder addButtons =
        find.descendant(of: dialog, matching: svgAsset('Plus.svg'));
    await tester.enterText(fields.at(0), 'Friday Retro · Q4');
    await tester.enterText(fields.at(1),
        'k51qzi5uqu5dlvj2baxnqndepeb86cbk3ng7n3i46uzyxzyqj2xjonzl');
    await tester.tap(addButtons.first);
    await settle(tester, steps: 2);
    // Adds the contact selected in the dropdown, Ada Lovelace.
    await tester.tap(addButtons.last);
    await settle(tester, steps: 3);
    expect(find.text('k51qzi5u…xjonzl'), findsOneWidget);
    // Ada is now a member chip, and the picker moves on to the next contact
    // that can still be added.
    expect(find.descendant(of: dialog, matching: find.text('Ada Lovelace')),
        findsOneWidget);
    expect(find.descendant(of: dialog, matching: find.text('Grace Hopper')),
        findsOneWidget);
    await expectGolden(tester, 'dialog_add_room_members');
  });

  goldenTest('dialog, edit contact', (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    await app.pump(tester);
    await tester.tap(find.text('Ada Lovelace'));
    await settle(tester);
    expect(find.text('Edit Contact'), findsOneWidget);
    await expectGolden(tester, 'dialog_edit_contact');
  });

  goldenTest('dialog, edit contact with a picture',
      (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    final Contact ada = app.profiles.contacts.values
        .firstWhere((Contact c) => c.nickname() == 'Ada Lovelace');
    final Uint8List picture = (await tester
        .runAsync(() async => prepareContactPicture(await _portraitPng())))!;
    await tester.runAsync(() => app.profiles.setContactPicture(ada, picture));
    await app.pump(tester);
    // Decode the picture before the capture so both avatars paint it.
    await tester.runAsync(() => precacheImage(
        MemoryImage(picture), tester.element(find.text('Ada Lovelace'))));
    await tester.tap(find.text('Ada Lovelace'));
    await settle(tester);
    expect(find.text('Change Picture'), findsOneWidget);
    await expectGolden(tester, 'dialog_edit_contact_picture');
  });

  goldenTest('dialog, edit room', (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    await app.pump(tester);
    await tester.tap(find.text('Team Standup'));
    await settle(tester);
    expect(find.text('Edit Room'), findsOneWidget);
    await expectGolden(tester, 'dialog_edit_room');
  });

  goldenTest('dialog, error', (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    await app.pump(tester);
    showErrorDialog(
      app.navigatorContext(tester),
      'Screenshare Unavailable',
      'Install FFmpeg to share your screen.',
    );
    await settle(tester);
    expect(find.text('Close'), findsOneWidget);
    await expectGolden(tester, 'dialog_error');
  });

  goldenTest('dialog, update available', (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    await app.pump(tester);
    unawaited(showUpdateAvailableDialog(
      app.navigatorContext(tester),
      AvailableUpdate(
        version: '0.9.0',
        releaseUrl: Uri.parse(
            'https://github.com/chanderlud/telepathy/releases/tag/v0.9.0'),
      ),
    ));
    await settle(tester);
    expect(find.text('View Release'), findsOneWidget);
    await expectGolden(tester, 'dialog_update_available');
  });

  goldenTest('dialog, accept incoming call', (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    await app.pump(tester);
    final Future<bool> answer = acceptCallPrompt(
      app.navigatorContext(tester),
      app.contactNamed('Grace Hopper'),
      Completer<void>().future,
    );
    await settle(tester);
    expect(find.text('Accept call from Grace Hopper?'), findsOneWidget);
    await expectGolden(tester, 'dialog_accept_call');
    // Answer so the prompt's ten-second timeout is cancelled.
    await tester.tap(find.text('Deny'));
    await settle(tester, steps: 3);
    expect(await answer, isFalse);
  });

  goldenTest('dialog, unsaved changes confirmation',
      (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    await app.pump(tester);
    unawaited(unsavedConfirmation(app.navigatorContext(tester)));
    await settle(tester);
    expect(find.text('Unsaved Changes'), findsOneWidget);
    await expectGolden(tester, 'dialog_unsaved_changes');
  });
}
