import 'dart:io';
import 'dart:typed_data';

import 'package:file_picker/file_picker.dart';
import 'package:flutter/foundation.dart' show defaultTargetPlatform;
import 'package:flutter/services.dart' show MethodChannel;
import 'package:flutter/painting.dart' show Rect;
import 'package:path/path.dart' as p;
import 'package:path_provider/path_provider.dart';
import 'package:telepathy/core/utils/console.dart';
import 'package:telepathy/core/utils/file_name.dart';
import 'package:telepathy/ui/foundation/tp_platform.dart';
import 'package:url_launcher/url_launcher.dart';

/// Implemented by MainActivity on Android and AppDelegate on iOS.
const MethodChannel _files = MethodChannel('telepathy/files');

/// A received file on this device.
typedef SavedFile = ({File file, int size, DateTime savedAt});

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

/// The folder for received files, or null when the platform has no Downloads.
Future<Directory?> _receivedFilesDirectory() async {
  final Directory? downloads = await getDownloadsDirectory();
  return downloads == null
      ? null
      : Directory(p.join(downloads.path, 'Telepathy'));
}

/// Saves [fileBytes] in a `Telepathy` folder under Downloads. Never replaces a
/// file, so a taken name gets a number, as in "notes (1).txt". Returns null on
/// any error.
Future<File?> saveToDownloads(Uint8List fileBytes, String fileName) async {
  try {
    final Directory? directory = await _receivedFilesDirectory();

    if (directory == null) {
      DebugConsole.warn('Unable to get downloads directory');
      return null;
    }

    await directory.create(recursive: true);
    final File file =
        await _createUnused(directory, sanitizeFileName(fileName));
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

/// Files that Finder and Windows Explorer leave in folders they show.
const Set<String> _folderMetadata = {'.DS_Store', 'desktop.ini', 'Thumbs.db'};

/// The files in the folder that [saveToDownloads] uses, newest first.
Future<List<SavedFile>> listSavedFiles() async {
  final Directory? directory = await _receivedFilesDirectory();
  if (directory == null || !await directory.exists()) return const [];

  final List<({File file, FileStat stat})> found = [
    await for (final FileSystemEntity entry in directory.list())
      if (entry is File && !_folderMetadata.contains(p.basename(entry.path)))
        (file: entry, stat: await entry.stat()),
  ];
  found.sort((a, b) => b.stat.modified.compareTo(a.stat.modified));
  return [
    for (final (:file, :stat) in found)
      (file: file, size: stat.size, savedAt: stat.modified),
  ];
}

/// A file that is already gone counts as deleted.
Future<void> deleteSavedFile(File file) async {
  try {
    await file.delete();
  } on PathNotFoundException {
    return;
  }
}

/// Opens [file] in another app, or in the system's viewer on iOS. Returns false
/// when nothing on this device can open it.
Future<bool> openSavedFile(File file) async {
  if (tpIsDesktop(defaultTargetPlatform)) {
    return launchUrl(Uri.file(file.path));
  }
  return await _files
          .invokeMethod<bool>('open', <String, Object>{'path': file.path}) ??
      false;
}

/// Opens the share sheet of a phone or tablet. An iPad points it at [origin],
/// in logical pixels.
Future<void> shareSavedFile(File file, {required Rect origin}) =>
    _files.invokeMethod<void>('share', <String, Object>{
      'path': file.path,
      'x': origin.left,
      'y': origin.top,
      'width': origin.width,
      'height': origin.height,
    });

/// Lets the user pick where a copy of [file] goes, in the system's own screen.
Future<void> saveCopyOf(File file) async {
  await FilePicker.saveFile(
    fileName: p.basename(file.path),
    bytes: await file.readAsBytes(),
  );
}
