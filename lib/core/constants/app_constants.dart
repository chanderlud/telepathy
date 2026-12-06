// ignore: deprecated_member_use
import 'package:flutter/material.dart';

/// Global UI/layout defaults shared across the app.
class AppConstants {
  static const double pagePadding = 20.0;
  static const double cardRadius = 10.0;
  static const double wideLayoutBreakpoint = 600.0;
  static const double compactHeightBreakpoint = 680.0;
  static const double topSectionMaxHeightWide = 275.0;

  /// Compact wide cap. Must fit the compact call-details layout (title +
  /// input/output levels + stats row, without the loss chart) — see
  /// `CallDetailsWidget`.
  static const double topSectionMaxHeightWideCompact = 225.0;
  static const double topSectionMaxHeightNarrowCompact = 170.0;
  static const double topSectionMaxHeightNarrow = 250.0;

  static const EdgeInsets pageInsets = EdgeInsets.all(pagePadding);
  static const EdgeInsets cardInsets =
      EdgeInsets.symmetric(vertical: 15.0, horizontal: 20.0);
}
