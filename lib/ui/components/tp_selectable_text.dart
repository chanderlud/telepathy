import 'dart:async';

import 'dart:ui' show FlutterView;

import 'package:flutter/rendering.dart' show SelectedContent;
import 'package:flutter/semantics.dart'
    show CustomSemanticsAction, SemanticsService;
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/components/tp_text_magnifier.dart';
import 'package:telepathy/ui/components/tp_text_selection.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// Copies the whole text. iOS and Android list it among a row's actions.
/// Every platform delivers activate, which copies as well, so desktop
/// screen readers have a route too.
const CustomSemanticsAction tpSelectableTextCopyAction =
    CustomSemanticsAction(label: 'Copy');

/// Read-only text the user can select and copy, built on [SelectableRegion].
///
/// Mouse drag, double-click, and keyboard shortcuts (copy, select all) work
/// on desktop, a right click opens the Copy/Select all menu, and touch
/// platforms get accent handles and the touch toolbar. The text style comes
/// from the ambient DefaultTextStyle merged with [style], as with Text.
class TpSelectableText extends StatefulWidget {
  const TpSelectableText(
    this.data, {
    super.key,
    this.style,
    this.selectionColor,
    this.textAlign,
    this.maxLines,
    this.focusNode,
    this.onSelectionChanged,
  });

  final String data;
  final TextStyle? style;

  /// Highlight behind selected text. Defaults to the theme's selection
  /// color; pass a contrasting color when the text sits on an accent
  /// surface (for example a sent chat bubble).
  final Color? selectionColor;
  final TextAlign? textAlign;
  final int? maxLines;

  /// The focus node for selection and copy. The default skips Tab traversal.
  final FocusNode? focusNode;
  final ValueChanged<SelectedContent?>? onSelectionChanged;

  @override
  State<TpSelectableText> createState() => _TpSelectableTextState();
}

class _TpSelectableTextState extends State<TpSelectableText> {
  FocusNode? _ownedFocusNode;

  Future<void> _copy() async {
    final FlutterView? view = View.maybeOf(context);
    final TextDirection direction =
        Directionality.maybeOf(context) ?? TextDirection.ltr;
    String outcome;
    try {
      await Clipboard.setData(ClipboardData(text: widget.data));
      outcome = 'Copied';
    } catch (_) {
      // Another app can hold the clipboard; the user is told instead of the
      // failure escaping.
      outcome = 'Copy failed';
    }
    if (view != null) {
      await SemanticsService.sendAnnouncement(view, outcome, direction);
    }
  }

  @override
  void dispose() {
    _ownedFocusNode?.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final TpThemeData theme = context.tp;
    final FocusNode focusNode = widget.focusNode ??
        (_ownedFocusNode ??= FocusNode(skipTraversal: true));
    return DefaultSelectionStyle(
      selectionColor: widget.selectionColor ?? theme.colors.selection,
      cursorColor: theme.colors.accent,
      child: SelectableRegion(
        key: ObjectKey(focusNode),
        focusNode: focusNode,
        selectionControls: tpTextSelectionControls,
        magnifierConfiguration: tpTextMagnifierConfiguration,
        contextMenuBuilder: tpSelectableRegionContextMenu,
        onSelectionChanged: widget.onSelectionChanged,
        child: Builder(
          builder: (BuildContext context) => Semantics(
            container: true,
            // Read as the end of "Double-tap and hold to ...".
            onLongPressHint: 'select the text and show Copy',
            onTap: () {
              unawaited(_copy());
            },
            customSemanticsActions: <CustomSemanticsAction, VoidCallback>{
              tpSelectableTextCopyAction: () {
                unawaited(_copy());
              },
            },
            onLongPress: () {
              focusNode.requestFocus();
              // A semantic long press identifies a row without a touch position.
              context
                  .findAncestorStateOfType<SelectableRegionState>()!
                  .selectAll(SelectionChangedCause.toolbar);
            },
            child: Text(
              widget.data,
              style: widget.style,
              textAlign: widget.textAlign,
              maxLines: widget.maxLines,
            ),
          ),
        ),
      ),
    );
  }
}
