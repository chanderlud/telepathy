import 'dart:io';

import 'package:flutter_test/flutter_test.dart';

void main() {
  test('web loading screen remains branded until Flutter first frame', () {
    final indexHtml = File('web/index.html').readAsStringSync();
    final startupJs = File('web/startup.js').readAsStringSync();
    const firstFrameListener = "window.addEventListener('flutter-first-frame'";
    const startupScript = '<script src="startup.js"';

    expect(indexHtml, contains('<title>Telepathy</title>'));
    expect(indexHtml, contains(startupScript));
    expect(indexHtml, contains('id="telepathy-loader"'));
    expect(indexHtml, contains('role="status"'));
    expect(indexHtml, contains('aria-live="polite"'));
    expect(indexHtml, contains('icons/Icon-512.png'));
    expect(indexHtml, contains('#222425'));
    expect(indexHtml, contains('#5538e5'));
    expect(indexHtml, contains('transition: opacity'));
    expect(startupJs, contains(firstFrameListener));
    expect(startupJs, contains("loader.classList.add('is-hidden')"));
    expect(startupJs, contains('loader.remove()'));

    expect(startupJs.indexOf('document.head.append(bootstrap)'),
        greaterThan(startupJs.indexOf(firstFrameListener)));
  });
}
