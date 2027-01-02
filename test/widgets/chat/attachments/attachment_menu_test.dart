import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
// The clipboard plugin's in-process test context comes from packages the app
// only reaches through super_clipboard.
// ignore: depend_on_referenced_packages
import 'package:irondash_message_channel/irondash_message_channel.dart';
import 'package:super_clipboard/super_clipboard.dart';
// ignore: depend_on_referenced_packages, implementation_imports
import 'package:super_native_extensions/src/native/context.dart';
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/core/platform/io_shim.dart';
import 'package:telepathy/widgets/chat/attachments/attachment_menu.dart';

import '../../../support/test_page.dart';

/// The right-click menu of a chat attachment, and what its Copy row puts on
/// the clipboard.
void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late _NativeClipboard clipboard;

  setUp(() {
    clipboard = _NativeClipboard()..install();
  });

  // The desktop platforms whose clipboards take the file as a URL.
  const TargetPlatformVariant desktops = TargetPlatformVariant(
      <TargetPlatform>{TargetPlatform.linux, TargetPlatform.macOS});

  /// Opens the menu for an attachment saved as [file], the way the chat does
  /// when the attachment is right-clicked, and chooses Copy.
  Future<void> copyAttachment(WidgetTester tester, File file) async {
    await pumpPageInShell(tester, const SizedBox.expand());
    unawaited(showChatAttachmentMenu(
      tester.element(find.byType(TestPage)),
      globalPosition: const Offset(240, 180),
      file: file,
    ));
    await tester.pumpAndSettle();

    await tester.tap(find.text('Copy'));
    await tester.pumpAndSettle();
    expect(find.text('Copy'), findsNothing, reason: 'Copy closes the menu');
  }

  testWidgets(
      'Copy puts a saved attachment on the clipboard as a file URL, with the '
      'spaces in its name encoded', (WidgetTester tester) async {
    const String path = '/home/ada/Downloads/Telepathy/Trip Photo 2026.png';

    await copyAttachment(tester, File(path));

    expect(find.text('File copied'), findsOneWidget);
    expect(clipboard.items, hasLength(1));
    expect(clipboard.items.single.values, <Object?>[
      'file:///home/ada/Downloads/Telepathy/Trip%20Photo%202026.png',
    ]);
    final Uri? pasted = await clipboard.readFileUri();
    expect(pasted, isNotNull,
        reason: 'the clipboard library only reads file:// URLs back');
    expect(pasted!.toFilePath(), path);
  }, variant: desktops);

  testWidgets('Copy waits for the desktop clipboard to finish', (tester) async {
    final Completer<void> write = Completer<void>();
    clipboard.writing = write.future;
    const String path = '/home/ada/Downloads/Telepathy/notes.txt';

    await copyAttachment(tester, File(path));
    expect(find.text('File copied'), findsNothing);
    expect(clipboard.items, isEmpty);

    write.complete();
    await tester.pumpAndSettle();
    expect(find.text('File copied'), findsOneWidget);
    expect((await clipboard.readFileUri())?.toFilePath(), path);
  }, variant: desktops);

  testWidgets('a name without spaces is copied as the plain file URL',
      (WidgetTester tester) async {
    const String path = '/home/ada/Downloads/Telepathy/notes.txt';

    await copyAttachment(tester, File(path));

    expect(clipboard.items.single.values, <Object?>[
      'file:///home/ada/Downloads/Telepathy/notes.txt',
    ]);
    expect((await clipboard.readFileUri())?.toFilePath(), path);
  }, variant: desktops);

  testWidgets(
      'names with accents and URL punctuation survive the trip through the '
      'clipboard', (WidgetTester tester) async {
    for (final String name in const <String>[
      'design-review-notes-ü.pdf',
      'Q3 report #2 (50% done)?.pdf',
      'お知らせ 2026.txt',
    ]) {
      final String path = '/home/ada/Downloads/Telepathy/$name';

      await copyAttachment(tester, File(path));

      final Uri? pasted = await clipboard.readFileUri();
      expect(pasted?.scheme, 'file', reason: name);
      expect(pasted!.toFilePath(), path, reason: name);
    }
    expect(clipboard.items.single.values, <Object?>[
      'file:///home/ada/Downloads/Telepathy/'
          '%E3%81%8A%E7%9F%A5%E3%82%89%E3%81%9B%202026.txt',
    ]);
  }, variant: desktops);

  testWidgets(
      'a clipboard that refuses the write is reported and leaves the menu '
      'closed', (WidgetTester tester) async {
    clipboard.refuseWrites(PlatformException(
        code: 'clipboard-busy', message: 'the clipboard is held by Files'));
    final int logsBefore = console.logs.length;

    await copyAttachment(
        tester, File('/home/ada/Downloads/Telepathy/notes.txt'));

    expect(find.text('Could not copy file'), findsOneWidget);
    expect(find.text('File copied'), findsNothing);
    expect(clipboard.items, isEmpty);
    expect(
        console.logs.skip(logsBefore).map((Log log) => log.message), <Matcher>[
      allOf(startsWith('Copying attachment to the clipboard failed'),
          contains('the clipboard is held by Files')),
    ]);
  }, variant: desktops);
}

/// Stands in for the native half of the clipboard plugin. Under `flutter test`
/// the plugin routes its message channels to an in-process context, which this
/// answers on.
class _NativeClipboard {
  final Map<int, Map<String, Object?>> _registered =
      <int, Map<String, Object?>>{};
  List<Map<String, Object?>> _items = const <Map<String, Object?>>[];
  int _nextProviderId = 1;
  PlatformException? _refusal;
  Future<void>? writing;

  /// The items on the clipboard, each as its data keyed by platform format.
  List<Map<String, Object?>> get items => _items;

  /// Makes writes fail with [refusal], the way the library reports errors.
  void refuseWrites(PlatformException refusal) => _refusal = refusal;

  /// Routes the plugin's native channels to this clipboard.
  void install() {
    final MockMessageChannelContext native =
        superNativeExtensionsContext as MockMessageChannelContext;
    native
      ..registerMockMethodCallHandler('DataProviderManager', _dataProviders)
      ..registerMockMethodCallHandler('ClipboardWriter', _writer);
  }

  /// What the clipboard library reads back from the only item as a file URI
  /// on the current platform, or null when it finds none.
  Future<Uri?> readFileUri() async {
    final Map<String, Object?> item = _items.single;
    final PlatformCodec<Uri> codec = Formats.fileUri.codec;
    for (final PlatformFormat format in codec.decodingFormats) {
      if (item.containsKey(format)) {
        return codec.decode(_ItemData(item), format);
      }
    }
    return null;
  }

  Object? _dataProviders(MethodCall call) {
    switch (call.method) {
      case 'registerDataProvider':
        final Map<Object?, Object?> provider =
            call.arguments as Map<Object?, Object?>;
        final int id = _nextProviderId++;
        _registered[id] = <String, Object?>{
          for (final Map<Object?, Object?> representation
              in (provider['representations']! as Iterable<Object?>)
                  .cast<Map<Object?, Object?>>())
            representation['format']! as String: representation['data'],
        };
        return id;
      case 'unregisterDataProvider':
        _registered.remove(call.arguments);
        return null;
    }
    throw PlatformException(code: 'unexpected-call', message: call.method);
  }

  Future<Object?> _writer(MethodCall call) async {
    await writing;
    if (call.method != 'writeToClipboard') {
      throw PlatformException(code: 'unexpected-call', message: call.method);
    }
    final PlatformException? refusal = _refusal;
    if (refusal != null) {
      throw refusal;
    }
    _items = <Map<String, Object?>>[
      for (final Object? id in call.arguments as Iterable<Object?>)
        _registered[id]!,
    ];
    return null;
  }
}

/// One clipboard item as the clipboard library's readers see it.
class _ItemData extends PlatformDataProvider {
  _ItemData(this._item);

  final Map<String, Object?> _item;

  @override
  List<PlatformFormat> getAllFormats() => _item.keys.toList();

  @override
  Future<Object?> getData(PlatformFormat format) async => _item[format];
}
