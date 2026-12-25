import 'dart:io';
import 'dart:typed_data';

import 'package:path/path.dart' as p;
import 'package:path_provider/path_provider.dart';
import 'package:telepathy/core/utils/console.dart';
import 'package:telepathy/core/utils/file_name.dart';

/// Saves [fileBytes] to a Downloads location for the current platform.
///
/// Native behavior:
/// - Android: Attempts to save under the platform Downloads directory, in a
///   `Telepathy/` subfolder.
/// - iOS: Saves under the app-sandboxed downloads directory returned by
///   `path_provider`.
///
/// Never replaces a file: when the name is taken, the new file gets a number,
/// as in "notes (1).txt".
///
/// Returns the created [File], or null if the Downloads directory is
/// unavailable or an error occurs.
Future<File?> saveToDownloads(Uint8List fileBytes, String fileName) async {
  try {
    final Directory? downloadsDirectory = await getDownloadsDirectory();

    if (downloadsDirectory == null) {
      DebugConsole.warn('Unable to get downloads directory');
      return null;
    }

    final Directory subdirectory =
        await Directory(p.join(downloadsDirectory.path, 'Telepathy'))
            .create(recursive: true);
    final File file =
        await _createUnused(subdirectory, sanitizeFileName(fileName));
    try {
      return await file.writeAsBytes(fileBytes);
    } catch (_) {
      await file.delete();
      rethrow;
    }
  } on FileSystemException catch (e) {
    // The path stays out of the log, because it holds a name the peer chose.
    DebugConsole.error(
        'Failed to save an attachment: ${e.osError ?? e.message}');
    return null;
  } catch (e) {
    DebugConsole.error('Failed to save an attachment: $e');
    return null;
  }
}

/// Creates an empty file called [name] in [directory], with a number added
/// when that name is taken. Creating it claims the name, so two saves at the
/// same time cannot pick the same file.
Future<File> _createUnused(Directory directory, String name) async {
  final String stem = p.basenameWithoutExtension(name);
  final String extension = p.extension(name);
  String candidate = name;
  for (int copy = 1;; copy++) {
    try {
      return await File(p.join(directory.path, candidate))
          .create(exclusive: true);
    } on PathExistsException {
      candidate = '$stem ($copy)$extension';
    }
  }
}
