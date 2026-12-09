import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/testing/mock_backend.dart';
import 'package:telepathy/core/rust/types.dart';

import 'support/golden_app.dart';

/// Goldens for a live direct call: call details and controls, and the chat
/// with a realistic conversation and a focused input.
void main() {
  goldenTest('call, active direct call, wide', (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    app.startCallWith(app.contactNamed('Ada Lovelace'));
    app.reportStatistics();
    await app.pump(tester);
    expect(find.text('Input level'), findsOneWidget);
    expect(svgAsset('PhoneOff.svg'), findsWidgets);
    await expectGolden(tester, 'call_active_1280x800');
  });

  goldenTest('call, active direct call, narrow', (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    app.startCallWith(app.contactNamed('Ada Lovelace'));
    app.reportStatistics();
    await app.pump(tester, size: narrowCanvas);
    expect(svgAsset('PhoneOff.svg'), findsWidgets);
    await expectGolden(tester, 'call_active_400x800');
  });

  goldenTest('call, muted and deafened controls', (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    app.startCallWith(app.contactNamed('Ada Lovelace'));
    app.state.mute();
    app.state.deafen();
    await app.pump(tester);
    expect(svgAsset('MicrophoneOff.svg'), findsOneWidget);
    expect(svgAsset('SpeakerOff.svg'), findsOneWidget);
    await expectGolden(tester, 'call_muted_deafened');
  });

  goldenTest('chat, conversation with attachments and focused input',
      (WidgetTester tester) async {
    final GoldenApp app = await GoldenApp.create('demo');
    final Contact ada = app.contactNamed('Ada Lovelace');
    app.startCallWith(ada);

    final Uint8List screenshot = (await tester.runAsync(_renderScreenshot))!;
    // Registers the image the way a received attachment is, so the chat
    // renders it with the production decode settings.
    app.chat.addAttachmentMemory('overlay-hdr.png', screenshot,
        generation: app.chat.callGeneration);
    final String imageKey = app.chat.attachments.single.$1;
    app.chat.attachments.clear();
    app.chat.files['meeting-notes-2026-12-04.pdf'] = (null, null);

    const String me = MockPeers.self;
    final String them = ada.peerId();
    app.chat.messages.addAll(<GoldenChatMessage>[
      GoldenChatMessage(
          text: 'Hey! Are we still on for the design review at 15:00?',
          senderPeerId: them,
          time: '14:02'),
      GoldenChatMessage(
          text: 'Yes, I’ll share my screen once everyone’s in.',
          senderPeerId: me,
          time: '14:03'),
      GoldenChatMessage(
          text: 'Zoë, Łukasz and Ångström are joining too. Привет от команды!',
          senderPeerId: them,
          time: '14:05'),
      GoldenChatMessage(
          // Kept to one line: longer messages overflow the bubble today
          // (message_item.dart lays SelectableText out unbounded in a Row).
          text: 'Heads-up: overlay colours on Windows still look washed out '
              'with HDR enabled, notes and a screenshot are attached.',
          senderPeerId: me,
          time: '14:06'),
      GoldenChatMessage(
          text: '',
          senderPeerId: me,
          time: '14:06',
          attachments: <(String, Uint8List)>[
            ('meeting-notes-2026-12-04.pdf', Uint8List(0)),
          ]),
      GoldenChatMessage(
          text: 'Thanks, looking now…',
          senderPeerId: them,
          time: '14:07',
          attachments: <(String, Uint8List)>[(imageKey, Uint8List(0))]),
    ]);
    app.chat.attachments.add(('quarterly-roadmap.pdf', Uint8List(16)));
    app.chat.messageInput.text = 'Sounds good, see you at 15:00 — bring tea!';

    await app.pump(tester);
    final Image preview = app.chat.files[imageKey]!.$2!;
    await tester.runAsync(
        () => precacheImage(preview.image, tester.element(appSurface)));
    await tester.tap(find.byType(EditableText).last);
    await settle(tester, steps: 4);

    expect(
        find.text('Attachment: meeting-notes-2026-12-04.pdf'), findsOneWidget);
    expect(find.text('quarterly-roadmap.pdf'), findsOneWidget);
    await expectGolden(tester, 'chat_conversation');
  });
}

/// A 640x360 stand-in for a screenshot: panels and text bars like a
/// settings window, drawn with the engine so it is a real decodable PNG.
Future<Uint8List> _renderScreenshot() async {
  final ui.PictureRecorder recorder = ui.PictureRecorder();
  final Canvas canvas = Canvas(recorder);
  const Rect bounds = Rect.fromLTWH(0, 0, 640, 360);
  canvas.drawRect(bounds, Paint()..color = const Color(0xFF222425));
  canvas.drawRect(const Rect.fromLTWH(0, 0, 160, 360),
      Paint()..color = const Color(0xFF191919));
  for (int i = 0; i < 5; i++) {
    canvas.drawRRect(
      RRect.fromRectAndRadius(
          Rect.fromLTWH(16, 70.0 + i * 36, 128, 24), const Radius.circular(5)),
      Paint()
        ..color = i == 4 ? const Color(0xFF5538E5) : const Color(0xFF2E3032),
    );
  }
  canvas.drawRRect(
    RRect.fromRectAndRadius(
        const Rect.fromLTWH(200, 60, 400, 120), const Radius.circular(10)),
    Paint()
      ..shader = ui.Gradient.linear(
          const Offset(200, 60), const Offset(600, 180), <Color>[
        const Color(0xFFFFC107),
        const Color(0xFFDC2626),
      ]),
  );
  canvas.drawRect(const Rect.fromLTWH(200, 210, 260, 16),
      Paint()..color = const Color(0xFFBDBDBD));
  canvas.drawRect(const Rect.fromLTWH(200, 240, 320, 16),
      Paint()..color = const Color(0xFF80848E));
  final ui.Image image = await recorder.endRecording().toImage(640, 360);
  final ByteData? png = await image.toByteData(format: ui.ImageByteFormat.png);
  image.dispose();
  return png!.buffer.asUint8List();
}
