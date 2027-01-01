import 'dart:async';
import 'dart:io';
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/controllers/chat/chat_controller.dart';
import 'package:telepathy/controllers/state_controller.dart';

import '../../widgets/chat/support/fake_chat_message.dart';
import '../../widgets/home/support/layout_harness.dart' show FakeSoundPlayer;

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('a large chat image decodes to an 800 pixel square preview', () async {
    // A pre-encoded, 1-bit PNG with a white left half and black right half.
    // A full-size RGBA bitmap would be 1.6 GB.
    final Uint8List bytes =
        await File('test/controllers/chat/fixtures/chat-preview-20000.png')
            .readAsBytes();
    final ui.ImmutableBuffer buffer = await ui.ImmutableBuffer.fromUint8List(
      bytes,
    );
    addTearDown(buffer.dispose);
    final ui.ImageDescriptor source = await ui.ImageDescriptor.encoded(buffer);
    addTearDown(source.dispose);
    expect((source.width, source.height), (20000, 20000));

    final StateController calls = StateController();
    addTearDown(calls.dispose);
    final ChatStateController chat =
        ChatStateController(FakeSoundPlayer(), calls);
    addTearDown(chat.dispose);
    chat.messageSent(
      FakeChatMessage(text: 'The preview', time: '09:41'),
      sentText: 'The preview',
      sentAttachments: [('preview.png', bytes, file: null)],
    );

    final Image? preview = chat.messages.single.attachments.single.preview;
    expect(preview, isNotNull);
    final ImageProvider provider = preview!.image;
    addTearDown(() async {
      await provider.evict();
    });
    final ImageStream stream = provider.resolve(ImageConfiguration.empty);
    final Completer<ImageInfo> decoded = Completer<ImageInfo>();
    final ImageStreamListener listener = ImageStreamListener(
      (ImageInfo info, bool _) => decoded.complete(info),
      onError: decoded.completeError,
    );
    stream.addListener(listener);
    addTearDown(() => stream.removeListener(listener));

    final ImageInfo frame = await decoded.future;
    addTearDown(frame.dispose);
    expect((frame.image.width, frame.image.height), (800, 800));
    expect(frame.sizeBytes, 800 * 800 * 4);

    final ByteData? rgba =
        await frame.image.toByteData(format: ui.ImageByteFormat.rawRgba);
    expect(rgba!.getUint32((400 * 800 + 200) * 4), 0xffffffff);
    expect(rgba.getUint32((400 * 800 + 600) * 4), 0x000000ff);
  });
}
