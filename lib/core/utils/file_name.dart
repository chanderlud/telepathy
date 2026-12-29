import 'dart:convert';

import 'package:flutter/widgets.dart';
import 'package:path/path.dart' as p;

/// The longest name kept, in UTF-8 bytes. File systems allow 255, and the rest
/// leaves room for the number that tells files with one name apart.
const int _maxNameBytes = 200;

/// Characters with no visible form of their own: control characters, line and
/// paragraph separators, and the marks that change text direction, which can
/// make "invoice\u202Efdp.exe" read as "invoiceexe.pdf". The joiners U+200C
/// and U+200D stay, because Persian, Indic scripts and emoji need them.
final RegExp _hidden = RegExp(
    r'[\u0000-\u001F\u007F-\u009F\u061C\u200E\u200F\u2028-\u202E\u2066-\u2069]');

final RegExp _forbiddenOnWindows = RegExp(r'[<>:"|?*]');

/// Names Windows gives to devices, whatever extension follows.
final RegExp _windowsDevice = RegExp(
    r'^(con|prn|aux|nul|conin\$|conout\$|(com|lpt)[0-9¹²³]) *(\.|$)',
    caseSensitive: false);

/// Files that Finder and Windows Explorer leave in folders they show.
final RegExp _folderMetadata =
    RegExp(r'^(\.ds_store|desktop\.ini|thumbs\.db)$', caseSensitive: false);

/// Whether a file called [fileName] belongs to the system and not to the user.
bool isFolderMetadata(String fileName) => _folderMetadata.hasMatch(fileName);

/// Windows drops dots and spaces at the end of a name.
final RegExp _trailingDotsAndSpaces = RegExp(r'[. ]+$');

/// Extensions of programs, scripts, installers, configuration profiles,
/// shortcuts, disk images, web pages and documents with macros.
const Set<String> _runnableExtensions = <String>{
  // Android and iOS
  'aab', 'apk', 'apkm', 'apks', 'ipa', 'mobileconfig', 'xapk',
  // Windows
  'appinstaller', 'appx', 'appxbundle', 'bat', 'chm', 'cmd', 'com', 'cpl',
  'exe', 'hta', 'inf', 'js', 'jse', 'lnk', 'msc', 'msi', 'msix', 'msixbundle',
  'msp', 'pif', 'ps1', 'psm1', 'reg', 'scf', 'scr', 'url', 'vbe', 'vbs',
  'vhd', 'vhdx', 'wsf', 'wsh',
  // macOS
  'afploc', 'app', 'command', 'dmg', 'fileloc', 'ftploc', 'inetloc',
  'mailloc', 'mpkg', 'newsloc', 'pkg', 'scpt', 'terminal', 'tool', 'vncloc',
  'webloc', 'workflow',
  // Linux
  'appimage', 'bash', 'csh', 'deb', 'desktop', 'flatpakref', 'ksh', 'rpm',
  'run', 'sh', 'snap', 'zsh',
  // Anywhere
  'htm', 'html', 'iso', 'jar', 'jnlp', 'mht', 'mhtml', 'php', 'pl', 'py',
  'pyw', 'rb', 'svg', 'xht', 'xhtml',
  'docm', 'dotm', 'potm', 'ppa', 'ppam', 'ppsm', 'pptm', 'pwz', 'wiz', 'wll',
  'xla', 'xlam', 'xll', 'xlsb', 'xlsm', 'xltm',
};

/// Whether [fileName] is one of the image types the chat can preview.
bool isImageName(String fileName) => const <String>{
      '.jpg',
      '.jpeg',
      '.png',
      '.gif',
      '.bmp',
      '.webp',
      '.tiff',
    }.contains(p.extension(fileName).toLowerCase());

/// Whether opening a file called [fileName] can run code or change settings.
bool canRunCode(String fileName) {
  final String extension = p.extension(fileName);
  return extension.isNotEmpty &&
      _runnableExtensions.contains(extension.substring(1).toLowerCase());
}

/// Turns the name a peer gave an attachment into one that is safe to save under
/// and to show on every platform. The extension survives shortening, and a name
/// with nothing left becomes "attachment".
String sanitizeFileName(String fileName) {
  // The sender may be on any platform, so both separators count.
  String name = p.posix
      .basename(fileName.replaceAll(r'\', '/'))
      // The base name of a root is a separator.
      .replaceAll('/', '')
      .replaceAll(_hidden, '')
      .replaceAll(_forbiddenOnWindows, '_')
      .replaceAll(_trailingDotsAndSpaces, '');
  name = _shorten(name).replaceAll(_trailingDotsAndSpaces, '');

  if (name.isEmpty) return 'attachment';
  if (_windowsDevice.hasMatch(name) || isFolderMetadata(name)) {
    return '_$name';
  }
  return name;
}

/// Cuts [name] to [_maxNameBytes] in front of its extension, between
/// characters.
String _shorten(String name) {
  if (utf8.encode(name).length <= _maxNameBytes) return name;

  // An extension that leaves no room for a name is part of the name.
  String extension = p.posix.extension(name);
  if (utf8.encode(extension).length >= _maxNameBytes) extension = '';

  int remaining = _maxNameBytes - utf8.encode(extension).length;
  final String stem = name.substring(0, name.length - extension.length);
  final String kept = stem.characters.takeWhile((String character) {
    remaining -= utf8.encode(character).length;
    return remaining >= 0;
  }).string;
  return '$kept$extension';
}
