import 'dart:async';
import 'dart:typed_data';

import 'package:super_clipboard/super_clipboard.dart';

/// Stands in for one item of the native clipboard reader, with a file for each
/// format the copying application offers.
class FakeClipboardItem implements ClipboardDataReader {
  FakeClipboardItem(this.name, this.files);

  /// An item offered as PNG only.
  FakeClipboardItem.png(String name, FakeClipboardFile file)
      : this(name, {Formats.png: file});

  final String name;
  final Map<DataFormat, FakeClipboardFile> files;

  @override
  List<DataFormat> getFormats(List<DataFormat> allFormats) =>
      files.keys.where(allFormats.contains).toList();

  @override
  Future<String?> getSuggestedName() async => name;

  @override
  ReadProgress? getFile(
    FileFormat? format,
    AsyncValueChanged<DataReaderFile> onFile, {
    void Function(Object)? onError,
    bool allowVirtualFiles = true,
    bool synthesizeFilesFromURIs = true,
  }) {
    unawaited(Future<void>.value(onFile(files[format]!)));
    return _Done();
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

/// A clipboard file that counts the bytes handed out.
class FakeClipboardFile implements DataReaderFile {
  FakeClipboardFile(this.chunks, {this.fileSize});

  FakeClipboardFile.of(Uint8List bytes) : this([bytes], fileSize: bytes.length);

  final List<Uint8List> chunks;

  @override
  final int? fileSize;

  int bytesRead = 0;

  @override
  String? get fileName => null;

  @override
  Stream<Uint8List> getStream() async* {
    for (final Uint8List chunk in chunks) {
      bytesRead += chunk.length;
      yield chunk;
    }
  }

  @override
  Future<Uint8List> readAll() async {
    final BytesBuilder bytes = BytesBuilder(copy: false);
    await getStream().forEach(bytes.add);
    return bytes.takeBytes();
  }

  @override
  void close() {}
}

class _Done implements ReadProgress {
  @override
  void cancel() {}

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}
