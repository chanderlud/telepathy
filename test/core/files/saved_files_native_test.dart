import 'dart:convert';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:path/path.dart' as p;
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/core/files/saved_files_native.dart';

import '../../support/platform/downloads_directory.dart';

/// A disk that fills up halfway through a write. A real one needs a mount of
/// its own, which a test cannot make.
final class _FullDisk extends IOOverrides {
  @override
  File createFile(String path) => _FileOnFullDisk(super.createFile(path));
}

class _FileOnFullDisk extends Fake implements File {
  _FileOnFullDisk(this._file);

  final File _file;

  @override
  Future<File> create({bool recursive = false, bool exclusive = false}) async {
    await _file.create(recursive: recursive, exclusive: exclusive);
    return this;
  }

  @override
  Future<File> writeAsBytes(List<int> bytes,
      {FileMode mode = FileMode.write, bool flush = false}) async {
    await _file.writeAsBytes(bytes.sublist(0, bytes.length ~/ 2));
    throw FileSystemException('writeFrom failed', _file.path,
        const OSError('No space left on device', 28));
  }

  @override
  Future<FileSystemEntity> delete({bool recursive = false}) =>
      _file.delete(recursive: recursive);
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late TemporaryDownloads downloads;
  setUp(() => downloads = TemporaryDownloads.install());

  final Uint8List received = utf8.encode('received');

  test('a downloads folder that is not there yet is made', () async {
    downloads.telepathy.parent.deleteSync(recursive: true);

    final File? saved = await saveToDownloads(received, 'notes.txt');

    expect(saved?.readAsBytesSync(), received);
    expect(downloads.savedNames, <String>['notes.txt']);
  });

  test('a file that is already there is never replaced', () async {
    final File existing = File(p.join(downloads.telepathy.path, 'notes.txt'));
    await existing.create(recursive: true);
    await existing.writeAsString('mine');

    final File? first = await saveToDownloads(received, 'notes.txt');
    final File? second = await saveToDownloads(received, 'notes.txt');

    expect(await existing.readAsString(), 'mine');
    expect(p.basename(first!.path), 'notes (1).txt');
    expect(p.basename(second!.path), 'notes (2).txt');
    expect(await second.readAsString(), 'received');
  });

  test('the saved files are listed newest first, without folder metadata',
      () async {
    expect(await listSavedFiles(), isEmpty,
        reason: 'nothing was saved, so there is no folder yet');

    final File? older = await saveToDownloads(received, 'minutes.pdf');
    await saveToDownloads(received, 'pier.png');
    await older!.setLastModified(DateTime(2026, 12, 1));
    await File(p.join(downloads.telepathy.path, '.DS_Store')).create();
    await Directory(p.join(downloads.telepathy.path, 'Old')).create();

    expect([
      for (final (:File file, :int size, savedAt: _) in await listSavedFiles())
        (p.basename(file.path), size),
    ], [
      ('pier.png', received.length),
      ('minutes.pdf', received.length)
    ]);
  });

  test('a name too long for the file system is shortened and saved', () async {
    final File? saved =
        await saveToDownloads(received, '${'budget-' * 600}.pdf');

    expect(downloads.savedNames.single, endsWith('.pdf'));
    expect(await saved!.readAsString(), 'received');
  });

  test('a write that fails leaves no file, and its log omits the name',
      () async {
    final int logged = console.logs.length;

    final File? saved = await IOOverrides.runWithIOOverrides(
        () => saveToDownloads(received, 'medical-results.pdf'), _FullDisk());

    expect(saved, isNull);
    expect(downloads.savedNames, isEmpty);
    final String entry = console.logs.skip(logged).single.message;
    expect(entry, contains('No space left on device'));
    expect(entry, isNot(contains('medical-results')));
  });
}
