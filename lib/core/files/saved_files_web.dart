import 'dart:js_interop';
import 'dart:typed_data';

import 'package:flutter/painting.dart' show Rect;
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/core/files/file_name.dart';
import 'package:telepathy/core/platform/io_shim.dart';
import 'package:web/web.dart' as web;

/// A received file on this device.
typedef SavedFile = ({File file, int size, DateTime savedAt});

/// Custom ringtones are converted from a file path, which browsers do not
/// provide, so there is never one to store on the web.
Future<void> storeRingtone(Uint8List ringtone,
        {required Future<void> Function() beforeReplacing}) =>
    throw UnsupportedError('Custom ringtones are not supported on web');

Future<Uint8List?> readStoredRingtone() async => null;

Future<void> deleteStoredRingtone() async {}

/// The returned [File] only names the download. Its content is out of reach.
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

/// The browser owns the files it downloaded, so there are none to list.
Future<List<SavedFile>> listSavedFiles() async => const [];

Future<void> deleteSavedFile(File file) => throw _outOfReach();

Future<bool> openSavedFile(File file) => throw _outOfReach();

Future<void> shareSavedFile(File file, {required Rect origin}) =>
    throw _outOfReach();

Future<void> saveCopyOf(File file) => throw _outOfReach();

UnsupportedError _outOfReach() =>
    UnsupportedError('Downloaded files belong to the browser');
