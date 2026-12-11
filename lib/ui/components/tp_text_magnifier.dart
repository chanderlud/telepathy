import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// Magnifies the active end of a text selection on Android and iOS.
const TextMagnifierConfiguration tpTextMagnifierConfiguration =
    TextMagnifierConfiguration(
  magnifierBuilder: _buildMagnifier,
  shouldDisplayHandlesInMagnifier: false,
);

Widget? _buildMagnifier(BuildContext context, MagnifierController controller,
    ValueNotifier<MagnifierInfo> info) {
  if (kIsWeb ||
      (defaultTargetPlatform != TargetPlatform.android &&
          defaultTargetPlatform != TargetPlatform.iOS)) {
    return null;
  }
  return ValueListenableBuilder<MagnifierInfo>(
    valueListenable: info,
    builder: (BuildContext context, MagnifierInfo info, Widget? child) {
      final TpThemeData theme = context.tp;
      final MediaQueryData media = MediaQuery.of(context);
      final Rect bounds = (media.padding + media.viewInsets)
          .deflateRect(Offset.zero & media.size);
      if (bounds.isEmpty) return const SizedBox.shrink();
      final Rect caret = info.caretRect;
      // The lens magnifies a little more than one line, so a line shows in
      // full at any text size. The screen bounds limit it.
      const double scale = 1.5;
      final Size size = BoxConstraints.loose(bounds.size).constrain(
          Size(108, (caret.height * scale + 4).clamp(44.0, double.infinity)));
      final double gap = theme.space.md;
      final double above = caret.top - gap - size.height;
      final Rect lens = MagnifierController.shiftWithinBounds(
        rect: Rect.fromLTWH(
            caret.center.dx - size.width / 2,
            above >= bounds.top ? above : caret.bottom + gap,
            size.width,
            size.height),
        bounds: bounds,
      );
      return Positioned.fromRect(
        rect: lens,
        child: IgnorePointer(
          child: RawMagnifier(
            size: size,
            magnificationScale: scale,
            focalPointOffset: caret.center - lens.center,
            decoration: MagnifierDecoration(
              shape: RoundedRectangleBorder(
                borderRadius: BorderRadius.circular(theme.radii.lg),
                side: BorderSide(color: theme.colors.borderMuted),
              ),
            ),
            child: ColoredBox(
                color: theme.colors.bgOverlay.withValues(alpha: 0.15)),
          ),
        ),
      );
    },
  );
}
