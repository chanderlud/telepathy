import 'dart:io';

import 'package:flutter_test/flutter_test.dart';

void main() {
  test('web loading screen remains branded until Flutter first frame', () {
    final indexHtml = File('web/index.html').readAsStringSync();
    final startupJs = File('web/startup.js').readAsStringSync();
    const firstFrameListener = "window.addEventListener('flutter-first-frame'";
    const startupScript = '<script src="startup.js"></script>';
    const bootstrapScript =
        '<script src="flutter_bootstrap.js" async></script>';

    expect(indexHtml, contains('<title>Telepathy</title>'));
    expect(indexHtml, contains(bootstrapScript));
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

    final startupScriptIndex = indexHtml.indexOf(startupScript);
    final bootstrapScriptIndex = indexHtml.indexOf(bootstrapScript);
    expect(startupScriptIndex, greaterThanOrEqualTo(0));
    expect(bootstrapScriptIndex, greaterThan(startupScriptIndex));
  });
}
