import 'dart:async';

import 'package:super_clipboard/super_clipboard.dart';

extension ReadFileX on DataReader {
  /// Returns null when the clipboard has no file in [format]. The file can only
  /// be read before [read] completes.
  Future<T?> readFile<T>(
    FileFormat format,
    Future<T> Function(DataReaderFile file) read,
  ) {
    final c = Completer<T?>();
    final progress = getFile(format, (file) async {
      try {
        c.complete(await read(file));
      } catch (e) {
        c.completeError(e);
      }
    }, onError: (e) {
      c.completeError(e);
    });
    if (progress == null) {
      c.complete(null);
    }
    return c.future;
  }
}
