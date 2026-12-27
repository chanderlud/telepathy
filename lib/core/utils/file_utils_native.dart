import 'dart:io';
import 'dart:typed_data';

import 'package:path/path.dart' as p;
import 'package:path_provider/path_provider.dart';
import 'package:telepathy/core/utils/console.dart';
import 'package:telepathy/core/utils/file_name.dart';

/// Where the converted custom ringtone is kept between runs.
Future<File> _ringtoneFile() async {
  final Directory directory = await getApplicationSupportDirectory();
  return File(p.join(directory.path, 'ringtone.sea'));
}

/// The bytes go to a temporary file first, and [beforeReplacing] runs once they
/// are written. An error in either leaves the previous ringtone whole.
Future<void> storeRingtone(Uint8List ringtone,
    {required Future<void> Function() beforeReplacing}) async {
  final File file = await _ringtoneFile();
  final File temporary = File('${file.path}.tmp');
  try {
    await temporary.writeAsBytes(ringtone, flush: true);
    await beforeReplacing();
    await temporary.rename(file.path);
  } catch (_) {
    await _deleteRingtone(temporary);
    rethrow;
  }
}

Future<Uint8List?> readStoredRingtone() async {
  final File file = await _ringtoneFile();
  return await file.exists() ? await file.readAsBytes() : null;
}

/// A failure is only logged, because the preference decides whether a stored
/// ringtone is used.
Future<void> deleteStoredRingtone() async {
  try {
    await _deleteRingtone(await _ringtoneFile());
  } catch (error) {
    DebugConsole.warn('Failed to locate the stored ringtone: $error');
  }
}

Future<void> _deleteRingtone(File file) async {
  try {
    if (await file.exists()) {
      await file.delete();
    }
  } catch (error) {
    DebugConsole.warn('Failed to delete the stored ringtone: $error');
  }
}

/// Saves [fileBytes] in a `Telepathy` folder under Downloads. Never replaces a
/// file, so a taken name gets a number, as in "notes (1).txt". Returns null on
/// any error.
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

/// Creating the file claims its name, so two saves at the same time cannot pick
/// the same one.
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
