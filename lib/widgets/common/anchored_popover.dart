import 'package:flutter/widgets.dart';
import 'package:telepathy/core/theme/tokens.dart';

/// A raised panel that opens below its anchor and closes when the user taps outside it.
///
/// The panel prefers to align its right edge with the anchor's right edge and is shifted
/// to stay inside the window.
class AnchoredPopover extends StatefulWidget {
  const AnchoredPopover({
    super.key,
    required this.anchorBuilder,
    required this.contentBuilder,
    this.width = 340,
  });

  /// Builds the anchor; call `toggle` from its tap handler.
  final Widget Function(BuildContext context, VoidCallback toggle)
      anchorBuilder;

  /// Builds the panel content; call `close` to dismiss it.
  final Widget Function(BuildContext context, VoidCallback close)
      contentBuilder;
  final double width;

  @override
  State<AnchoredPopover> createState() => _AnchoredPopoverState();
}

class _AnchoredPopoverState extends State<AnchoredPopover> {
  static const double _margin = 12;

  final OverlayPortalController _portal = OverlayPortalController();
  final GlobalKey _anchorKey = GlobalKey();
  final Object _tapGroup = Object();

  void _toggle() => _portal.isShowing ? _portal.hide() : _portal.show();

  void _close() {
    if (_portal.isShowing) _portal.hide();
  }

  /// The anchor's bounds in the overlay's coordinate space.
  Rect? _anchorRect(BuildContext overlayContext) {
    final RenderObject? anchor = _anchorKey.currentContext?.findRenderObject();
    final RenderObject? overlay =
        Overlay.of(overlayContext).context.findRenderObject();
    if (anchor is! RenderBox || overlay is! RenderBox || !anchor.hasSize) {
      return null;
    }
    return anchor.localToGlobal(Offset.zero, ancestor: overlay) & anchor.size;
  }

  @override
  Widget build(BuildContext context) {
    return OverlayPortal(
      controller: _portal,
      overlayChildBuilder: (BuildContext overlayContext) {
        final Rect? anchor = _anchorRect(overlayContext);
        if (anchor == null) return const SizedBox.shrink();
        final Size window = MediaQuery.sizeOf(overlayContext);
        final double width = widget.width.clamp(0, window.width - 2 * _margin);
        final double left = (anchor.right - width)
            .clamp(_margin, window.width - width - _margin);

        return Positioned(
          left: left,
          top: anchor.bottom + 8,
          width: width,
          child: TapRegion(
            groupId: _tapGroup,
            onTapOutside: (_) => _close(),
            child: Container(
              padding: const EdgeInsets.all(16),
              decoration: BoxDecoration(
                color: TelepathyColors.raised,
                borderRadius: BorderRadius.circular(12),
                boxShadow: const [
                  BoxShadow(
                    color: Color(0x80000000),
                    blurRadius: 32,
                    offset: Offset(0, 12),
                  ),
                ],
              ),
              child: DefaultTextStyle.merge(
                style: TelepathyText.body,
                child: widget.contentBuilder(overlayContext, _close),
              ),
            ),
          ),
        );
      },
      child: TapRegion(
        groupId: _tapGroup,
        child: KeyedSubtree(
          key: _anchorKey,
          child: widget.anchorBuilder(context, _toggle),
        ),
      ),
    );
  }
}
