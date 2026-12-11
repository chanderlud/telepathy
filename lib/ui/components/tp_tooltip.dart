import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// A short label shown above or below [child] after hovering for half a
/// second, after a long press on touch devices, or when [child] receives
/// keyboard focus. The message is also exposed to assistive technology as
/// the child's tooltip.
class TpTooltip extends StatefulWidget {
  const TpTooltip({
    super.key,
    required this.message,
    required this.child,
    this.excludeFromSemantics = false,
  });

  final String message;
  final Widget child;

  /// Set when [child] already exposes [message] as its tooltip, so the
  /// message is not announced twice.
  final bool excludeFromSemantics;

  @override
  State<TpTooltip> createState() => _TpTooltipState();
}

class _TpTooltipState extends State<TpTooltip> {
  final GlobalKey<RawTooltipState> _tooltipKey = GlobalKey<RawTooltipState>();

  void _onFocusChange(bool focused) {
    if (focused &&
        FocusManager.instance.highlightMode == FocusHighlightMode.traditional) {
      _tooltipKey.currentState?.ensureTooltipVisible();
    } else if (!focused) {
      RawTooltip.dismissAllToolTips();
    }
  }

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    return Focus(
      canRequestFocus: false,
      skipTraversal: true,
      onFocusChange: _onFocusChange,
      child: RawTooltip(
        key: _tooltipKey,
        semanticsTooltip: widget.excludeFromSemantics ? null : widget.message,
        hoverDelay: const Duration(milliseconds: 500),
        // The bubble never takes input, so it can't swallow a click on the
        // control it describes.
        ignorePointer: true,
        positionDelegate: (TooltipPositionContext position) =>
            positionDependentBox(
          size: position.overlaySize,
          childSize: position.tooltipSize,
          target: position.target,
          verticalOffset: position.targetSize.height / 2 + 6,
          preferBelow: true,
        ),
        tooltipBuilder: (BuildContext context, Animation<double> animation) {
          return FadeTransition(
            opacity: animation,
            child: IgnorePointer(
              child: DecoratedBox(
                decoration: BoxDecoration(
                  color: theme.colors.bgOverlay,
                  borderRadius: BorderRadius.circular(theme.radii.sm),
                  border: Border.all(color: theme.colors.borderDefault),
                  boxShadow: <BoxShadow>[
                    BoxShadow(
                      color: theme.colors.shadow,
                      blurRadius: 10,
                      offset: const Offset(0, 3),
                    ),
                  ],
                ),
                child: Padding(
                  padding:
                      const EdgeInsets.symmetric(horizontal: 8, vertical: 4),
                  child: Text(
                    widget.message,
                    style: theme.type.base.merge(theme.type.small),
                  ),
                ),
              ),
            ),
          );
        },
        child: widget.child,
      ),
    );
  }
}
