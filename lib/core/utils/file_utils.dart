/// Cross-platform file saving helpers, and storage for the custom ringtone.
///
/// This library uses conditional exports to provide a platform-specific
/// implementation of [saveToDownloads] while keeping a stable import path.
///
/// Platform behavior:
/// - Android: Saves to the platform Downloads directory, under `Telepathy/`.
/// - iOS: Saves to an app-sandboxed downloads directory (via `path_provider`).
/// - Web: Triggers a browser download.
///
/// Return value:
/// - Native: Returns a `dart:io` `File` on success and `null` on error.
/// - Web: Returns a `File` that only names the download, and `null` on error.
library;

export 'file_name.dart';
export 'file_utils_web.dart' if (dart.library.io) 'file_utils_native.dart';
