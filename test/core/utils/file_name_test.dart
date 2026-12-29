import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/utils/file_name.dart';

const String _family = '\u{1F469}\u200D\u{1F469}\u200D\u{1F467}';

void main() {
  /// Checks what each peer name on the left is saved and shown as.
  void expectNames(Map<String, String> names) {
    names.forEach((String peerName, String expected) {
      expect(sanitizeFileName(peerName), expected,
          reason: 'for ${jsonEncode(peerName)}');
    });
  }

  test('ordinary names are kept', () {
    expectNames({
      'notes.txt': 'notes.txt',
      'photo.jpeg': 'photo.jpeg',
      'console.log': 'console.log',
      'archive.tar.gz': 'archive.tar.gz',
      '.bashrc': '.bashrc',
    });
  });

  test('letters, joiners and emoji are kept', () {
    expectNames({
      'お知らせ.txt': 'お知らせ.txt',
      'naïve-file.png': 'naïve-file.png',
      'می\u200Cخواهم.txt': 'می\u200Cخواهم.txt',
      'क्\u200Dष.txt': 'क्\u200Dष.txt',
      '$_family.png': '$_family.png',
    });
  });

  test('folders are removed, whichever separator the sender uses', () {
    expectNames({
      '../../.bashrc': '.bashrc',
      'x/../../../.ssh/authorized_keys': 'authorized_keys',
      'a/b/c.png': 'c.png',
      r'a\b\c.png': 'c.png',
      '/etc/passwd': 'passwd',
      r'C:\Users\alice\evil.cmd': 'evil.cmd',
    });
  });

  test('control characters and text direction marks are removed', () {
    expectNames({
      'injected\u0000x.txt': 'injectedx.txt',
      'new\nline\u007F\u0085.txt': 'newline.txt',
      'line\u2028and\u2029paragraph.txt': 'lineandparagraph.txt',
    });
    for (final String mark in [
      '\u061C', '\u200E', '\u200F', //
      '\u202A', '\u202B', '\u202C', '\u202D', '\u202E', //
      '\u2066', '\u2067', '\u2068', '\u2069', //
    ]) {
      expectNames({'invoice${mark}fdp.exe': 'invoicefdp.exe'});
    }
  });

  test('characters Windows forbids are replaced', () {
    expectNames({
      'report?.txt': 'report_.txt',
      'a<b>c"d|e*f.txt': 'a_b_c_d_e_f.txt',
      // On Windows these would name a stream of existing.txt.
      r'existing.txt::$DATA': r'existing.txt__$DATA',
      'existing.txt:audit': 'existing.txt_audit',
    });
  });

  test('names Windows reserves for devices are prefixed', () {
    expectNames({
      'CON': '_CON',
      'nul.tar.gz': '_nul.tar.gz',
      'Com1.txt': '_Com1.txt',
      'lpt².txt': '_lpt².txt',
      'aux .txt': '_aux .txt',
      'n\u0000ul': '_nul',
    });
  });

  test('dots and spaces at the end are removed', () {
    expectNames({
      'report.txt. . ': 'report.txt',
      'draft...': 'draft',
    });
  });

  test('a name with nothing left becomes "attachment"', () {
    expectNames({
      '': 'attachment',
      '.': 'attachment',
      '..': 'attachment',
      ' . ': 'attachment',
      '\u202E': 'attachment',
      '/': 'attachment',
      '//': 'attachment',
      r'\': 'attachment',
    });
  });

  test('a file cannot pose as one the system keeps in a folder', () {
    expectNames({
      '.DS_Store': '_.DS_Store',
      '.ds_store': '_.ds_store',
      'Desktop.INI': '_Desktop.INI',
      'thumbs.db': '_thumbs.db',
      'desktop.ini.txt': 'desktop.ini.txt',
    });
  });

  test('long names are shortened to 200 bytes in front of the extension', () {
    expectNames({
      '${'a' * 196}.txt': '${'a' * 196}.txt',
      '${'a' * 251}.txt': '${'a' * 196}.txt',
      // 18 bytes each, and a family is never split.
      '${_family * 20}.png': '${_family * 10}.png',
      'a.${'b' * 300}': 'a.${'b' * 198}',
      '${'c' * 199} ${'d' * 50}': 'c' * 199,
    });
  });

  test('an extension of the whole length counts as part of the name', () {
    expectNames({
      // The dot and 199 letters are 200 bytes, which leaves no room for a name.
      'a.${'b' * 199}': 'a.${'b' * 198}',
      // One byte less does.
      'ab.${'c' * 198}': 'a.${'c' * 198}',
      // Exactly 200 bytes is not long.
      '${'é' * 98}.txt': '${'é' * 98}.txt',
    });
  });

  test('programs, scripts, installers and web pages can run code', () {
    for (final String name in [
      'telepathy.apk',
      'Setup.EXE',
      'invoice.pdf.scr',
      'install.sh',
      'work.mobileconfig',
      'login.html',
      'budget.xlsm',
      'budget.xlsb',
      'prices.XLL',
      'letters.wll',
      // Files of macOS that open what they point to, which can be a program.
      'photos.fileloc',
      'photos.inetloc',
      'photos.webloc',
      'share.afploc',
      'share.ftploc',
      'share.vncloc',
      'post.mailloc',
      'post.newsloc',
    ]) {
      expect(canRunCode(name), isTrue, reason: name);
    }
    for (final String name in [
      'minutes.pdf',
      'pier.png',
      'budget.xlsx',
      'apk',
      'README',
      'お知らせ.txt',
      '',
    ]) {
      expect(canRunCode(name), isFalse, reason: name);
    }
  });
}
