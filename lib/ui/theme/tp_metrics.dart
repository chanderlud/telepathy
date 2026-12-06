import 'package:flutter/animation.dart';

/// Corner radii. [lg] is the default for panels, fields, buttons, and
/// dialogs.
class TpRadii {
  const TpRadii();

  double get xs => 2;
  double get sm => 5;
  double get md => 8;
  double get lg => 10;
  double get chip => 14;
  double get pill => 999;
}

/// Spacing scale. [gutter] is the page padding.
class TpSpacing {
  const TpSpacing();

  double get xxs => 2;
  double get xs => 4;
  double get sm => 6;
  double get md => 8;
  double get base => 10;
  double get lg => 12;
  double get xl => 16;
  double get gutter => 20;
  double get xxl => 24;
}

/// Durations and curves. Components should read durations through
/// [TpMotion.scaled] so they collapse to zero when the platform asks for
/// reduced motion.
class TpMotion {
  const TpMotion();

  /// Hover and press feedback.
  Duration get fast => const Duration(milliseconds: 100);

  /// Dialogs, toggles, toasts.
  Duration get base => const Duration(milliseconds: 150);

  /// Page transitions, tab indicators, theme changes.
  Duration get medium => const Duration(milliseconds: 200);

  /// Layout changes.
  Duration get slow => const Duration(milliseconds: 250);

  Curve get standard => Curves.easeInOut;
  Curve get enter => Curves.easeOutCubic;

  /// Returns [duration], or zero when [disableAnimations] is set (pass
  /// MediaQuery.disableAnimationsOf(context)).
  Duration scaled(Duration duration, {required bool disableAnimations}) =>
      disableAnimations ? Duration.zero : duration;
}

/// Keyboard focus ring geometry. The ring is drawn outside the component,
/// [gap] pixels away, and only while keyboard navigation is active.
class TpFocusStyle {
  const TpFocusStyle();

  double get width => 2;
  double get gap => 2;
}
