import 'package:flutter/foundation.dart';

/// Whether [platform] is a desktop platform: Linux, macOS or Windows.
bool tpIsDesktop(TargetPlatform platform) => switch (platform) {
      TargetPlatform.linux ||
      TargetPlatform.macOS ||
      TargetPlatform.windows =>
        true,
      _ => false,
    };

/// Whether [platform] is one of Apple's: iOS or macOS.
bool tpIsApple(TargetPlatform platform) =>
    platform == TargetPlatform.iOS || platform == TargetPlatform.macOS;
