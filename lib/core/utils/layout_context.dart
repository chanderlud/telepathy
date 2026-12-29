import 'package:flutter/widgets.dart';
import 'package:telepathy/core/constants/app_constants.dart';

extension LayoutContext on BuildContext {
  bool get isWideLayout =>
      MediaQuery.sizeOf(this).width > AppConstants.wideLayoutBreakpoint;

  bool get isCompactControls =>
      MediaQuery.sizeOf(this).height < AppConstants.compactHeightBreakpoint;

  bool get isCompactWide => isWideLayout && isCompactControls;

  /// Whether the window has room beside the contacts and too little below them, as
  /// on a phone in landscape. The on-screen keyboard does not count, or the layout
  /// would change under the text field it is for.
  bool get isShortWide {
    final Size window = MediaQuery.sizeOf(this);
    return window.width >= AppConstants.wideLayoutBreakpoint &&
        window.height < AppConstants.shortHeightBreakpoint;
  }

  bool get isCompactContacts => isCompactControls && !isWideLayout;
}
