import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/components/menu/tp_menu_item.dart';
import 'package:telepathy/ui/components/menu/tp_menu_panel.dart';
import 'package:telepathy/ui/components/text/tp_copy_text.dart';
import 'package:telepathy/ui/foundation/tp_platform.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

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

/// Accent teardrop handles for touch platforms. Desktop platforms draw none.
/// Toolbars come from the widgets' contextMenuBuilder.
class TpTextSelectionControls extends TextSelectionControls
    with TextSelectionHandleControls {
  TpTextSelectionControls();

  @override
  Size getHandleSize(double textLineHeight) =>
      tpIsDesktop(defaultTargetPlatform)
          ? Size.zero
          : const Size(_kHandleSize, _kHandleSize);

  @override
  Widget buildHandle(
    BuildContext context,
    TextSelectionHandleType type,
    double textLineHeight, [
    VoidCallback? onTap,
  ]) {
    if (tpIsDesktop(defaultTargetPlatform)) return const SizedBox.shrink();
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
    // The painter draws a right handle, with its point at the top left. An
    // eighth turn points the collapsed handle straight up at the caret.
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
    if (tpIsDesktop(defaultTargetPlatform)) return Offset.zero;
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

/// The native menu on iOS where it is supported, otherwise a
/// [TpTextSelectionToolbar]. Desktop menus dim the actions that do not apply,
/// and touch toolbars leave them out.
Widget tpEditableTextContextMenu(
    BuildContext context, EditableTextState field) {
  Future<void> copy() async {
    if (!field.mounted || !field.copyEnabled) return;
    final TextEditingValue value = field.textEditingValue;
    final String text = value.selection.textInside(value.text);
    field.bringIntoView(value.selection.extent);
    field.hideToolbar(false);
    if (_clearOnCopy) {
      field.userUpdateTextEditingValue(
        TextEditingValue(
          text: value.text,
          selection: TextSelection.collapsed(offset: value.selection.end),
        ),
        SelectionChangedCause.toolbar,
      );
    }
    await tpCopyText(field.context, text);
    if (field.mounted) await field.clipboardStatus.update();
  }

  if (SystemContextMenu.isSupportedByField(field)) {
    return SystemContextMenu.editableText(
      editableTextState: field,
      items: [
        for (final item in SystemContextMenu.getDefaultItems(field))
          if (item is IOSSystemContextMenuItemCopy)
            IOSSystemContextMenuItemCustom(
              title: WidgetsLocalizations.of(context).copyButtonLabel,
              onPressed: copy,
            )
          else
            item,
      ],
    );
  }
  return _toolbar(field.contextMenuAnchors, field.contextMenuButtonItems,
      _kStandardEditActions, copy);
}

bool get _clearOnCopy =>
    defaultTargetPlatform == TargetPlatform.android ||
    defaultTargetPlatform == TargetPlatform.fuchsia;

// Flutter's Copy callbacks do not expose the result of the clipboard write.
Widget _toolbar(
    TextSelectionToolbarAnchors anchors,
    List<ContextMenuButtonItem> available,
    List<ContextMenuButtonType> standard,
    VoidCallback copy) {
  final items = tpIsDesktop(defaultTargetPlatform)
      ? _withStandardItems(available, standard)
      : available;
  return TpTextSelectionToolbar(
    anchors: anchors,
    buttonItems: [
      for (final item in items)
        if (item.type == ContextMenuButtonType.copy && item.onPressed != null)
          item.copyWith(onPressed: copy)
        else
          item,
    ],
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

/// iOS's system menu needs an active text input connection, which read-only
/// selections do not have, so every platform draws a [TpTextSelectionToolbar].
Widget tpSelectableRegionContextMenu(
    SelectableRegionState region, String? Function() selectedText) {
  void copy() {
    final String? text = selectedText();
    if (text == null || !region.mounted) return;
    unawaited(tpCopyText(region.context, text));
    if (_clearOnCopy) region.clearSelection();
    region.hideToolbar(defaultTargetPlatform != TargetPlatform.iOS);
  }

  return _toolbar(region.contextMenuAnchors, region.contextMenuButtonItems,
      _kStandardReadOnlyActions, copy);
}

/// The rows stack at the pointer on desktop. On touch platforms they form one
/// row above the selection, or below it when there is no room.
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

    if (tpIsDesktop(defaultTargetPlatform)) {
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
