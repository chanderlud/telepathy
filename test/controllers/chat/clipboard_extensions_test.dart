import 'dart:async';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:super_clipboard/super_clipboard.dart';
import 'package:telepathy/controllers/chat/clipboard_extensions.dart';

import '../../support/platform/fake_clipboard.dart';

class _Progress extends Fake implements ReadProgress {}

/// A clipboard item that has no file, or fails to hand it over with [error].
class _FailingItem extends FakeClipboardItem {
  _FailingItem([this.error]) : super('chart', const {});

  final Object? error;

  @override
  ReadProgress? getFile(
    FileFormat? format,
    AsyncValueChanged<DataReaderFile> onFile, {
    void Function(Object)? onError,
    bool allowVirtualFiles = true,
    bool synthesizeFilesFromURIs = true,
  }) {
    final Object? failure = error;
    if (failure == null) return null;
    scheduleMicrotask(() => onError!(failure));
    return _Progress();
  }
}

void main() {
  final FakeClipboardItem chart =
      FakeClipboardItem.png('chart.png', FakeClipboardFile.of(Uint8List(16)));

  Future<int> size(DataReaderFile file) async => (await file.readAll()).length;

  test('a file is read, and the result is returned', () async {
    expect(await chart.readFile(Formats.png, size), 16);
  });

  test('a format the clipboard does not have gives nothing', () async {
    expect(await _FailingItem().readFile(Formats.png, size), isNull);
  });

  test('a file that cannot be handed over or read is an error', () async {
    await expectLater(
        _FailingItem(StateError('gone')).readFile(Formats.png, size),
        throwsStateError);
    await expectLater(
        chart.readFile<int>(Formats.png, (_) async => throw StateError('cut')),
        throwsStateError);
  });
}
