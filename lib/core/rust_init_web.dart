import 'dart:js_interop';

import 'package:flutter_rust_bridge/flutter_rust_bridge_for_generated.dart'
    as frb show ExternalLibrary;
import 'package:flutter_rust_bridge/flutter_rust_bridge_for_generated_web.dart'
    show ExternalLibrary;
import 'package:telepathy/core/rust/frb_generated.dart';

@JS('initializeTelepathyWasm')
external JSPromise<JSAny?> _initializeTelepathyWasm();

Future<void> initRust() async {
  // The default bridge loader evaluates JavaScript, which the web CSP blocks.
  await _initializeTelepathyWasm().toDart;
  const library = ExternalLibrary(debugInfo: 'pkg/telepathy_core');
  // The analyzer resolves the conditional bridge type to its native variant.
  await RustLib.init(externalLibrary: library as frb.ExternalLibrary);
}
