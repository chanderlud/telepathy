import 'package:flutter/widgets.dart';

class AppConstants {
  static const double pagePadding = 20.0;
  static const double cardRadius = 10.0;
  static const double wideLayoutBreakpoint = 600.0;
  static const double compactHeightBreakpoint = 680.0;

  /// Below this height the call controls, or the chat above the on-screen keyboard,
  /// no longer fit under the contacts.
  static const double shortHeightBreakpoint = 600.0;

  /// From this width the contacts and the call controls fit beside each other.
  static const double sideBySideMinWidth = 520.0;
  static const double topSectionMaxHeightWide = 275.0;

  /// Must fit the compact call details, which are the title, both levels and
  /// the stats row, without the loss chart.
  static const double topSectionMaxHeightWideCompact = 225.0;
  static const double topSectionMaxHeightNarrowCompact = 170.0;
  static const double topSectionMaxHeightNarrow = 250.0;

  static const EdgeInsets pageInsets = EdgeInsets.all(pagePadding);
  static const EdgeInsets cardInsets =
      EdgeInsets.symmetric(vertical: 15.0, horizontal: 20.0);
}
