import 'package:flutter/widgets.dart';

/// Gap between an anchor and the menu it opens.
const double _kMenuAnchorGap = 4;

/// Distance a menu keeps from the edges of the overlay.
const double _kMenuScreenPadding = 8;

/// Places a menu below its anchor (or at a pointer position), flipping
/// above or to the left when it would leave the overlay.
class TpMenuLayout extends SingleChildLayoutDelegate {
  TpMenuLayout({
    required this.anchorRect,
    required this.position,
    required this.matchAnchorWidth,
    required this.padding,
  });

  final Rect anchorRect;
  final Offset? position;
  final bool matchAnchorWidth;
  final EdgeInsets padding;

  Rect _bounds(Size size) => Rect.fromLTRB(
        padding.left + _kMenuScreenPadding,
        padding.top + _kMenuScreenPadding,
        size.width - padding.right - _kMenuScreenPadding,
        size.height - padding.bottom - _kMenuScreenPadding,
      );

  @override
  BoxConstraints getConstraintsForChild(BoxConstraints constraints) {
    final Rect bounds = _bounds(constraints.biggest);
    final double maxWidth = bounds.width.clamp(0, double.infinity);
    final double maxHeight = bounds.height.clamp(0, double.infinity);
    if (matchAnchorWidth) {
      final double width = anchorRect.width.clamp(0, maxWidth);
      return BoxConstraints(
          minWidth: width, maxWidth: width, maxHeight: maxHeight);
    }
    return BoxConstraints(maxWidth: maxWidth, maxHeight: maxHeight);
  }

  @override
  Offset getPositionForChild(Size size, Size childSize) {
    final Rect bounds = _bounds(size);
    double x;
    double y;
    if (position != null) {
      final Offset point = anchorRect.topLeft + position!;
      x = point.dx + childSize.width > bounds.right
          ? point.dx - childSize.width
          : point.dx;
      y = point.dy + childSize.height > bounds.bottom
          ? point.dy - childSize.height
          : point.dy;
    } else {
      x = anchorRect.left;
      final double below = anchorRect.bottom + _kMenuAnchorGap;
      final double above = anchorRect.top - _kMenuAnchorGap - childSize.height;
      y = below + childSize.height > bounds.bottom && above >= bounds.top
          ? above
          : below;
    }
    x = x.clamp(bounds.left,
        (bounds.right - childSize.width).clamp(bounds.left, double.infinity));
    y = y.clamp(bounds.top,
        (bounds.bottom - childSize.height).clamp(bounds.top, double.infinity));
    return Offset(x, y);
  }

  @override
  bool shouldRelayout(TpMenuLayout oldDelegate) =>
      anchorRect != oldDelegate.anchorRect ||
      position != oldDelegate.position ||
      matchAnchorWidth != oldDelegate.matchAnchorWidth ||
      padding != oldDelegate.padding;
}
