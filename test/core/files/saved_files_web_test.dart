// @dart=3.4

@TestOn('chrome')
library;

import 'dart:async';
import 'dart:js_interop';
import 'dart:js_interop_unsafe';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/core/files/saved_files_web.dart';
import 'package:telepathy/core/platform/io_shim_stub.dart';
import 'package:telepathy/core/platform/shell_runner_web.dart';
import 'package:web/web.dart' as web;

@JS('HTMLAnchorElement.prototype')
external JSObject get _anchorPrototype;

void main() {
  test('a download is offered under the sanitized name', () async {
    final observedName = Completer<String>();
    final originalClick = _anchorPrototype['click'];

    // Observe the real anchor without allowing the browser to write a download.
    _anchorPrototype['click'] = (() {}).toJS;

    void observeMutations(
      JSArray<web.MutationRecord> records,
      web.MutationObserver _,
    ) {
      for (final record in records.toDart) {
        for (var i = 0; i < record.addedNodes.length; i++) {
          final node = record.addedNodes.item(i)!;
          // This Chrome-only test selects Dart 3.4 for JS interop type checks.
          // ignore: sdk_version_since
          if (node.isA<web.HTMLAnchorElement>() && !observedName.isCompleted) {
            final anchor = node as web.HTMLAnchorElement;
            observedName.complete(anchor.download);
          }
        }
      }
    }

    final observer = web.MutationObserver(
      // This Chrome-only test selects Dart 3.4 for Function.toJS above.
      // ignore: sdk_version_since
      observeMutations.toJS,
    );

    observer.observe(
      web.document.body!,
      web.MutationObserverInit(childList: true),
    );

    addTearDown(() {
      observer.disconnect();
      _anchorPrototype['click'] = originalClick;
    });

    await saveToDownloads(
      Uint8List.fromList(const [1, 2, 3]),
      'x/../../../re\u0001port.txt',
    );
    final downloadName = await observedName.future.timeout(
      const Duration(seconds: 5),
    );

    expect(downloadName, 'report.txt');
  });

  test('a download names its file, and leaves no link and no blob behind',
      () async {
    final originalClick = _anchorPrototype['click'];
    addTearDown(() => _anchorPrototype['click'] = originalClick);
    String? href;
    _anchorPrototype['click'] = (() {
      href =
          (web.document.body!.lastElementChild! as web.HTMLAnchorElement).href;
    }).toJS;

    final file = await saveToDownloads(Uint8List.fromList([1]), 'notes.txt');

    expect(file?.path, 'notes.txt');
    expect(href, startsWith('blob:'));
    expect(web.document.querySelector('a[download="notes.txt"]'), isNull);
    await expectLater(web.window.fetch(href!.toJS).toDart, throwsA(anything),
        reason: 'the blob is released once the download has started');
  });

  test('a download the browser refuses is logged and gives no file', () async {
    final originalClick = _anchorPrototype['click'];
    addTearDown(() => _anchorPrototype['click'] = originalClick);
    _anchorPrototype['click'] = null;
    console.logs.clear();

    expect(await saveToDownloads(Uint8List(1), 'notes.txt'), isNull);
    expect(console.logs.single.message, startsWith('Web download failed'));
  });

  test('there is no custom ringtone to store or to find', () async {
    expect(await readStoredRingtone(), isNull);
    expect(() => storeRingtone(Uint8List(1), beforeReplacing: () async {}),
        throwsUnsupportedError);
  });

  test('no native platform is reported, and no shell command runs', () async {
    expect(isDesktopPlatform, isFalse);
    expect(<bool>[
      Platform.isWindows,
      Platform.isMacOS,
      Platform.isLinux,
      Platform.isAndroid,
      Platform.isIOS,
    ], everyElement(isFalse));

    console.logs.clear();
    await TelepathyShellRunner().run('xdg-open .');
    await TelepathyShellRunner().runArguments('xdg-open', <String>['.']);
    expect(console.logs, hasLength(2));
  });

  test('the folder of a file is the part before its last separator', () {
    expect(File('downloads/2026/notes.txt').parent.path, 'downloads/2026');
    expect(File(r'C:\Users\Zoë\notes.txt').parent.path, 'C:/Users/Zoë');
    expect(File('/notes.txt').parent.path, '');
    expect(File('notes.txt').parent.path, '');
    expect(() => File('notes.txt').readAsBytes(), throwsUnsupportedError);
  });
}
