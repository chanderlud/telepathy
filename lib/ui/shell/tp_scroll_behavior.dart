import 'package:flutter/widgets.dart';

/// App-wide scrolling: a slim 6 px scrollbar thumb on desktop, no
/// overscroll glow or stretch, and the platform's default physics.
class TpScrollBehavior extends ScrollBehavior {
  const TpScrollBehavior();

  @override
  Widget buildOverscrollIndicator(
          BuildContext context, Widget child, ScrollableDetails details) =>
      child;

  @override
  Widget buildScrollbar(
      BuildContext context, Widget child, ScrollableDetails details) {
    switch (getPlatform(context)) {
      case TargetPlatform.linux:
      case TargetPlatform.macOS:
      case TargetPlatform.windows:
        return RawScrollbar(
          controller: details.controller,
          thickness: 6,
          radius: const Radius.circular(3),
          thumbColor: const Color(0x52FFFFFF),
          crossAxisMargin: 2,
          mainAxisMargin: 2,
          child: child,
        );
      case TargetPlatform.android:
      case TargetPlatform.fuchsia:
      case TargetPlatform.iOS:
        return child;
    }
  }
}
