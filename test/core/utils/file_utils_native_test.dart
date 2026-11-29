import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/utils/file_utils_native.dart';

void main() {
  group('sanitizeFileName', () {
    test('plain names are preserved', () {
      expect(sanitizeFileName('notes.txt'), 'notes.txt');
      expect(sanitizeFileName('photo.jpeg'), 'photo.jpeg');
    });

    test('traversal segments are removed', () {
      expect(sanitizeFileName('../../.bashrc'), '.bashrc');
      expect(sanitizeFileName('x/../../../.ssh/authorized_keys'),
          'authorized_keys');
    });

    test('path separators in names do not survive', () {
      expect(sanitizeFileName('a/b/c.png'), 'c.png');
      expect(sanitizeFileName(r'a\b\c.png'), 'c.png');
    });

    test('empty and dot-only names fall back to a generated name', () {
      expect(sanitizeFileName(''), startsWith('attachment-'));
      expect(sanitizeFileName('.'), startsWith('attachment-'));
      expect(sanitizeFileName('..'), startsWith('attachment-'));
    });

    test('control characters are stripped', () {
      expect(sanitizeFileName('injected\u0000x.txt'), 'injectedx.txt');
      expect(sanitizeFileName('quote"\nnewline.txt'), 'quote"newline.txt');
    });

    test('unicode names are preserved', () {
      expect(sanitizeFileName('お知らせ.txt'), 'お知らせ.txt');
      expect(sanitizeFileName('naïve-file.png'), 'naïve-file.png');
    });

    test('absolute paths are reduced to their basename', () {
      expect(sanitizeFileName('/etc/passwd'), 'passwd');
      expect(sanitizeFileName(r'C:\Users\alice\evil.cmd'), 'evil.cmd');
    });
  });
}
