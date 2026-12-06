import 'package:flutter/rendering.dart' show SelectedContent;
import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/components/tp_text_selection.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// Read-only text the user can select and copy, built on [SelectableRegion].
///
/// Mouse drag, double-click, and keyboard shortcuts (copy, select all) work
/// on desktop, a right click opens the Copy/Select all menu, and touch
/// platforms get accent handles and the touch toolbar. The text style comes
/// from the ambient DefaultTextStyle merged with [style], as with Text.
class TpSelectableText extends StatelessWidget {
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
  final FocusNode? focusNode;
  final ValueChanged<SelectedContent?>? onSelectionChanged;

  @override
  Widget build(BuildContext context) {
    final TpThemeData theme = context.tp;
    return DefaultSelectionStyle(
      selectionColor: selectionColor ?? theme.colors.selection,
      cursorColor: theme.colors.accent,
      child: SelectableRegion(
        focusNode: focusNode,
        selectionControls: tpTextSelectionControls,
        contextMenuBuilder: tpSelectableRegionContextMenu,
        onSelectionChanged: onSelectionChanged,
        child: Text(
          data,
          style: style,
          textAlign: textAlign,
          maxLines: maxLines,
        ),
      ),
    );
  }
}
