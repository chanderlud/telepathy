import 'dart:io';

import 'package:flutter_rust_bridge/flutter_rust_bridge_for_generated.dart'
    show ExternalLibrary;
import 'package:telepathy/core/rust/frb_generated.dart';

/// Loads the host debug build of `telepathy_core` so a test calls the real
/// Rust code over FFI. Build it first with
/// `cargo build --manifest-path rust/Cargo.toml -p telepathy_core --lib`.
///
/// `RustLib` can be initialized once per isolate, so call this from
/// `setUpAll` and pair it with `tearDownAll(RustLib.dispose)`.
Future<void> initNativeRustLib() async {
  final String fileName = switch (Platform.operatingSystem) {
    'linux' => 'libtelepathy_core.so',
    'macos' => 'libtelepathy_core.dylib',
    'windows' => 'telepathy_core.dll',
    final String os => throw UnsupportedError('no telepathy_core build on $os'),
  };
  final File library = File('rust/target/debug/$fileName');
  if (!library.existsSync()) {
    throw StateError(
      '${library.path} is missing. Build it with '
      '"cargo build --manifest-path rust/Cargo.toml -p telepathy_core --lib" '
      'before running these tests.',
    );
  }
  await RustLib.init(
    externalLibrary: ExternalLibrary.open(library.absolute.path),
  );
}
