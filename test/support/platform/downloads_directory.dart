import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:path/path.dart' as p;
import 'package:path_provider_platform_interface/path_provider_platform_interface.dart';

/// Stands in for the platform plugin that locates the Downloads folder, so
/// received files land in a temporary directory instead of the real one.
class TemporaryDownloads extends PathProviderPlatform {
  TemporaryDownloads._(this._root);

  final Directory _root;

  /// What the platform waits for before it answers. A test replaces it to hold
  /// a save open.
  Future<void> available = Future<void>.value();

  /// The folder the app saves received files in.
  Directory get telepathy => Directory(p.join(_root.path, 'Telepathy'));

  /// The names of the saved files, sorted.
  List<String> get savedNames => <String>[
        if (telepathy.existsSync())
          for (final FileSystemEntity entry in telepathy.listSync())
            p.basename(entry.path),
      ]..sort();

  /// Replaces the platform plugin until the running test ends.
  static TemporaryDownloads install() {
    final PathProviderPlatform previous = PathProviderPlatform.instance;
    final TemporaryDownloads downloads = TemporaryDownloads._(
        Directory.systemTemp.createTempSync('telepathy-downloads-'));
    PathProviderPlatform.instance = downloads;
    addTearDown(() {
      PathProviderPlatform.instance = previous;
      downloads._root.deleteSync(recursive: true);
    });
    return downloads;
  }

  @override
  Future<String?> getDownloadsPath() async {
    await available;
    return _root.path;
  }
}
