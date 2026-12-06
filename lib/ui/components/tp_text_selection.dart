import 'dart:math' as math;

import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/components/tp_context_menu.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

bool _isDesktop(TargetPlatform platform) => switch (platform) {
      TargetPlatform.linux ||
      TargetPlatform.macOS ||
      TargetPlatform.windows =>
        true,
      _ => false,
    };

/// Diameter of a touch selection handle.
const double _kHandleSize = 22;

/// Space between the selection and a touch toolbar shown above it.
const double _kToolbarContentDistance = 8;

/// Space between the selection and a touch toolbar shown below it; clears
/// the selection handles.
const double _kToolbarContentDistanceBelow = _kHandleSize - 2;

/// Distance a toolbar keeps from the screen edges.
const double _kToolbarScreenPadding = 8;

/// Height of the touch toolbar: one 48 px row.
const double _kTouchToolbarHeight = 48;

/// Selection handles for Telepathy text on touch platforms: accent
/// teardrops whose point marks the selection edge, and the same teardrop
/// pointing up under a collapsed caret. Desktop platforms select with the
/// mouse and draw no handles. Toolbars come from
/// [tpEditableTextContextMenu] and [tpSelectableRegionContextMenu] through
/// the widgets' contextMenuBuilder.
class TpTextSelectionControls extends TextSelectionControls
    with TextSelectionHandleControls {
  TpTextSelectionControls();

  @override
  Size getHandleSize(double textLineHeight) => _isDesktop(defaultTargetPlatform)
      ? Size.zero
      : const Size(_kHandleSize, _kHandleSize);

  @override
  Widget buildHandle(
    BuildContext context,
    TextSelectionHandleType type,
    double textLineHeight, [
    VoidCallback? onTap,
  ]) {
    if (_isDesktop(defaultTargetPlatform)) return const SizedBox.shrink();
    final Widget handle = SizedBox.square(
      dimension: _kHandleSize,
      child: CustomPaint(
        painter: _HandlePainter(color: context.tp.colors.accent),
        child: GestureDetector(
          onTap: onTap,
          behavior: HitTestBehavior.translucent,
        ),
      ),
    );
    // The painter draws a right handle (point at the top left). Rotating it
    // a quarter turn gives the left handle; an eighth turn points the
    // collapsed handle straight up at the caret.
    return switch (type) {
      TextSelectionHandleType.left =>
        Transform.rotate(angle: math.pi / 2, child: handle),
      TextSelectionHandleType.right => handle,
      TextSelectionHandleType.collapsed =>
        Transform.rotate(angle: math.pi / 4, child: handle),
    };
  }

  @override
  Offset getHandleAnchor(TextSelectionHandleType type, double textLineHeight) {
    if (_isDesktop(defaultTargetPlatform)) return Offset.zero;
    return switch (type) {
      TextSelectionHandleType.left => const Offset(_kHandleSize, 0),
      TextSelectionHandleType.right => Offset.zero,
      // After the eighth turn the point sits about 4.5 px above the box.
      TextSelectionHandleType.collapsed => const Offset(_kHandleSize / 2, -4),
    };
  }
}

/// Shared instance for [EditableText.selectionControls] and
/// [SelectableRegion.selectionControls].
final TextSelectionControls tpTextSelectionControls = TpTextSelectionControls();

class _HandlePainter extends CustomPainter {
  _HandlePainter({required this.color});

  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final double radius = size.width / 2;
    final Path path = Path()
      ..addOval(Rect.fromCircle(center: Offset(radius, radius), radius: radius))
      ..addRect(Rect.fromLTRB(0, 0, radius, radius));
    canvas.drawPath(path, Paint()..color = color);
  }

  @override
  bool shouldRepaint(_HandlePainter oldDelegate) => oldDelegate.color != color;
}

/// The context menu for an [EditableText]: the native menu on iOS where the
/// platform supports it, otherwise a [TpTextSelectionToolbar]. On desktop
/// the menu always lists Cut, Copy, Paste, and Select all, dimming the
/// ones that do not apply, as desktop menus do; touch toolbars list only
/// the actions available.
Widget tpEditableTextContextMenu(
    BuildContext context, EditableTextState editableTextState) {
  if (SystemContextMenu.isSupportedByField(editableTextState)) {
    return SystemContextMenu.editableText(editableTextState: editableTextState);
  }
  final List<ContextMenuButtonItem> available =
      editableTextState.contextMenuButtonItems;
  return TpTextSelectionToolbar(
    anchors: editableTextState.contextMenuAnchors,
    buttonItems: _isDesktop(defaultTargetPlatform)
        ? _withStandardItems(available, _kStandardEditActions)
        : available,
  );
}

const List<ContextMenuButtonType> _kStandardEditActions =
    <ContextMenuButtonType>[
  ContextMenuButtonType.cut,
  ContextMenuButtonType.copy,
  ContextMenuButtonType.paste,
  ContextMenuButtonType.selectAll,
];

const List<ContextMenuButtonType> _kStandardReadOnlyActions =
    <ContextMenuButtonType>[
  ContextMenuButtonType.copy,
  ContextMenuButtonType.selectAll,
];

/// [available] with any missing [standard] action added as a disabled item,
/// standard actions first in their usual order.
List<ContextMenuButtonItem> _withStandardItems(
    List<ContextMenuButtonItem> available,
    List<ContextMenuButtonType> standard) {
  return <ContextMenuButtonItem>[
    for (final ContextMenuButtonType type in standard)
      available
              .where((ContextMenuButtonItem item) => item.type == type)
              .firstOrNull ??
          ContextMenuButtonItem(type: type, onPressed: null),
    ...available
        .where((ContextMenuButtonItem item) => !standard.contains(item.type)),
  ];
}

/// The context menu for a [SelectableRegion]. iOS's system menu needs an
/// active text input connection, which read-only selections do not have, so
/// every platform draws a [TpTextSelectionToolbar]. On desktop it always
/// lists Copy and Select all, dimming Copy until something is selected.
Widget tpSelectableRegionContextMenu(
    BuildContext context, SelectableRegionState selectableRegionState) {
  final List<ContextMenuButtonItem> available =
      selectableRegionState.contextMenuButtonItems;
  return TpTextSelectionToolbar(
    anchors: selectableRegionState.contextMenuAnchors,
    buttonItems: _isDesktop(defaultTargetPlatform)
        ? _withStandardItems(available, _kStandardReadOnlyActions)
        : available,
  );
}

/// Cut/Copy/Paste/Select all rendered with [TpMenuItem] rows.
///
/// On desktop the rows stack vertically at the pointer like any
/// [TpContextMenu]. On touch platforms they form one horizontal 48 px row
/// above the selection, or below it when there is no room above.
class TpTextSelectionToolbar extends StatelessWidget {
  const TpTextSelectionToolbar({
    super.key,
    required this.anchors,
    required this.buttonItems,
  });

  final TextSelectionToolbarAnchors anchors;
  final List<ContextMenuButtonItem> buttonItems;

  static String _label(BuildContext context, ContextMenuButtonItem item) {
    if (item.label != null) return item.label!;
    final WidgetsLocalizations l10n = WidgetsLocalizations.of(context);
    return switch (item.type) {
      ContextMenuButtonType.cut => l10n.cutButtonLabel,
      ContextMenuButtonType.copy => l10n.copyButtonLabel,
      ContextMenuButtonType.paste => l10n.pasteButtonLabel,
      ContextMenuButtonType.selectAll => l10n.selectAllButtonLabel,
      ContextMenuButtonType.lookUp => l10n.lookUpButtonLabel,
      ContextMenuButtonType.searchWeb => l10n.searchWebButtonLabel,
      ContextMenuButtonType.share => l10n.shareButtonLabel,
      ContextMenuButtonType.delete => 'Delete',
      ContextMenuButtonType.liveTextInput => 'Scan Text',
      ContextMenuButtonType.custom => '',
    };
  }

  @override
  Widget build(BuildContext context) {
    if (buttonItems.isEmpty) return const SizedBox.shrink();
    final List<Widget> items = <Widget>[
      for (final ContextMenuButtonItem item in buttonItems)
        TpMenuItem(label: _label(context, item), onPressed: item.onPressed),
    ];
    final double paddingAbove =
        MediaQuery.paddingOf(context).top + _kToolbarScreenPadding;
    final Offset localAdjustment = Offset(_kToolbarScreenPadding, paddingAbove);
    final EdgeInsets screenPadding = EdgeInsets.fromLTRB(
      _kToolbarScreenPadding,
      paddingAbove,
      _kToolbarScreenPadding,
      _kToolbarScreenPadding,
    );

    if (_isDesktop(defaultTargetPlatform)) {
      return Padding(
        padding: screenPadding,
        child: CustomSingleChildLayout(
          delegate: DesktopTextSelectionToolbarLayoutDelegate(
            anchor: anchors.primaryAnchor - localAdjustment,
          ),
          child: TpMenuPanel(minWidth: 160, children: items),
        ),
      );
    }

    final Offset anchorAbove =
        anchors.primaryAnchor - const Offset(0, _kToolbarContentDistance);
    final Offset anchorBelow =
        (anchors.secondaryAnchor ?? anchors.primaryAnchor) +
            const Offset(0, _kToolbarContentDistanceBelow);
    final bool fitsAbove =
        _kTouchToolbarHeight <= anchorAbove.dy - paddingAbove;
    return Padding(
      padding: screenPadding,
      child: CustomSingleChildLayout(
        delegate: TextSelectionToolbarLayoutDelegate(
          anchorAbove: anchorAbove - localAdjustment,
          anchorBelow: anchorBelow - localAdjustment,
          fitsAbove: fitsAbove,
        ),
        child: TpMenuPanel(
          axis: Axis.horizontal,
          children: items,
        ),
      ),
    );
  }
}
