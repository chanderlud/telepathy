import 'dart:async';

import 'dart:ui' show FlutterView;

import 'package:flutter/rendering.dart' show SelectedContent;
import 'package:flutter/semantics.dart'
    show CustomSemanticsAction, SemanticsService;
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/components/text/tp_text_magnifier.dart';
import 'package:telepathy/ui/components/text/tp_text_selection.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// Copies the whole text. iOS and Android list this among a row's actions.
/// Desktop screen readers copy through activate instead.
const CustomSemanticsAction tpSelectableTextCopyAction =
    CustomSemanticsAction(label: 'Copy');

/// Read-only text the user can select and copy. [style] merges into the ambient
/// DefaultTextStyle, as with Text.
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

  /// Highlight behind selected text. Pass a contrasting color on an accent
  /// surface, where the default would vanish.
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
  String? _selectedText;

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
        contextMenuBuilder: (_, region) =>
            tpSelectableRegionContextMenu(region, () => _selectedText),
        onSelectionChanged: (selection) {
          _selectedText = selection?.plainText;
          widget.onSelectionChanged?.call(selection);
        },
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
