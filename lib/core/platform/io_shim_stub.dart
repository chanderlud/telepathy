import 'dart:typed_data';

/// `dart:io` stand-ins that only keep shared code compiling on the web.
class Platform {
  static bool get isWindows => false;
  static bool get isMacOS => false;
  static bool get isLinux => false;
  static bool get isAndroid => false;
  static bool get isIOS => false;
}

/// True on the desktop platforms supported by window_manager.
bool get isDesktopPlatform => false;

class Directory {
  final String path;
  Directory(this.path);
}

class File {
  final String path;
  File(this.path);

  Directory get parent => Directory(_dirname(path));

  Future<Uint8List> readAsBytes() {
    throw UnsupportedError('File.readAsBytes is not supported on web');
  }
}

String _dirname(String p) {
  final normalized = p.replaceAll('\\', '/');
  final idx = normalized.lastIndexOf('/');
  if (idx <= 0) return '';
  return normalized.substring(0, idx);
}
