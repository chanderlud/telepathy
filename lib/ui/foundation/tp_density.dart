import 'package:flutter/foundation.dart';

/// Size adjustment for interactive components, mirroring the visual density
/// levels the app used under Material so layouts keep their dimensions.
enum TpDensity {
  standard(0),
  comfortable(-4),
  compact(-8);

  const TpDensity(this.adjustment);

  /// Pixels added to minimum sizes and vertical padding.
  final double adjustment;

  /// Compact on desktop, standard on touch platforms.
  static TpDensity get platformDefault =>
      usesTouchTargets ? TpDensity.standard : TpDensity.compact;

  /// Whether the current platform pads interactive components to a
  /// [minTouchTarget] layout size.
  static bool get usesTouchTargets => switch (defaultTargetPlatform) {
        TargetPlatform.android ||
        TargetPlatform.iOS ||
        TargetPlatform.fuchsia =>
          true,
        TargetPlatform.linux ||
        TargetPlatform.macOS ||
        TargetPlatform.windows =>
          false,
      };

  /// Minimum layout size of interactive components on touch platforms.
  static const double minTouchTarget = 48;
}
