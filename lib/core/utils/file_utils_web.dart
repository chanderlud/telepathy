import 'dart:js_interop';
import 'dart:typed_data';

import 'package:telepathy/core/utils/console.dart';
import 'package:telepathy/core/utils/file_name.dart';
import 'package:telepathy/core/utils/io_shim.dart';
import 'package:web/web.dart' as web;

/// Custom ringtones are converted from a file path, which browsers do not
/// provide, so there is never one to store on the web.
Future<void> storeRingtone(Uint8List ringtone,
        {required Future<void> Function() beforeReplacing}) =>
    throw UnsupportedError('Custom ringtones are not supported on web');

Future<Uint8List?> readStoredRingtone() async => null;

Future<void> deleteStoredRingtone() async {}

/// Saves [fileBytes] to the user's Downloads folder (web).
///
/// Web behavior:
/// - Triggers a browser download using a Blob + HTMLAnchorElement.
/// - Returns a [File] with the name of the download. Its content is out of reach.
///
/// Returns `null` on any error.
Future<File?> saveToDownloads(Uint8List fileBytes, String fileName) async {
  try {
    final name = sanitizeFileName(fileName);
    // Convert Dart bytes to a JS Uint8Array (Wasm-friendly).
    final blobParts = ([fileBytes.toJS] as dynamic) as JSArray<web.BlobPart>;

    final blob = web.Blob(
      blobParts,
      web.BlobPropertyBag(type: 'application/octet-stream'),
    );

    final url = web.URL.createObjectURL(blob);

    try {
      final anchor = web.HTMLAnchorElement()
        ..href = url
        ..download = name
        ..style.display = 'none';

      web.document.body?.append(anchor);
      anchor.click();
      anchor.remove();
    } finally {
      web.URL.revokeObjectURL(url);
    }

    return File(name);
  } catch (e) {
    DebugConsole.error('Web download failed: $e');
    return null;
  }
}
