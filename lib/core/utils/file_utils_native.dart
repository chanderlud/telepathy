import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:path/path.dart' as p;
import 'package:path_provider/path_provider.dart';
import 'package:telepathy/core/utils/console.dart';

/// Reduces a peer-supplied attachment name to a safe basename.
///
/// Attachment names arrive from the network and must never influence path
/// components outside the Telepathy downloads directory: separators,
/// traversal segments, and control characters are removed, and an unsafe
/// or empty result falls back to a generated name.
@visibleForTesting
String sanitizeFileName(String fileName) {
  // Normalize both separator styles: the sender may be on any platform,
  // while p.basename only understands the local platform's separators.
  final normalized = fileName.replaceAll(r'\', '/');
  final sanitized =
      p.basename(normalized).replaceAll(RegExp(r'[\x00-\x1f]'), '');

  if (sanitized.isEmpty || sanitized == '.' || sanitized == '..') {
    return 'attachment-${DateTime.now().millisecondsSinceEpoch}';
  }

  return sanitized;
}

/// Saves [fileBytes] to a Downloads location for the current platform.
///
/// Native behavior:
/// - Android: Attempts to save under the platform Downloads directory, in a
///   `Telepathy/` subfolder.
/// - iOS: Saves under the app-sandboxed downloads directory returned by
///   `path_provider`.
///
/// Returns the created [File], or `null` if the Downloads directory is
/// unavailable or an error occurs.
Future<File?> saveToDownloads(Uint8List fileBytes, String fileName) async {
  try {
    final Directory? downloadsDirectory = await getDownloadsDirectory();

    if (downloadsDirectory == null) {
      DebugConsole.warn('Unable to get downloads directory');
      return null;
    }

    final subdirectory = Directory('${downloadsDirectory.path}/Telepathy');
    try {
      if (!await subdirectory.exists()) {
        await subdirectory.create(recursive: true);
      }
    } catch (e) {
      DebugConsole.error('Failed to create downloads subdirectory: $e');
      return null;
    }

    final file = File(p.join(subdirectory.path, sanitizeFileName(fileName)));
    try {
      await file.writeAsBytes(fileBytes);
    } catch (e) {
      DebugConsole.error('Failed to write file to downloads: $e');
      return null;
    }

    return file;
  } catch (e) {
    DebugConsole.error('saveToDownloads failed: $e');
    return null;
  }
}
