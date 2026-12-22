// @dart=3.4

@TestOn('chrome')
library;

import 'dart:async';
import 'dart:js_interop';
import 'dart:js_interop_unsafe';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/utils/file_utils_web.dart';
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
}
