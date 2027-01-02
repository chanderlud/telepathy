import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/components/controls/tp_slider.dart';
import 'package:telepathy/ui/components/menu/tp_menu_registry.dart';
import 'package:telepathy/ui/foundation/tp_platform.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// A slider between the rows of a [TpContextMenu], with its name and value above
/// it. Left and right adjust it, up and down go to the other rows. The menu stays
/// open.
class TpMenuSlider extends StatefulWidget {
  const TpMenuSlider({
    super.key,
    required this.label,
    this.semanticLabel,
    required this.value,
    required this.formatValue,
    required this.onChanged,
    this.onChangeEnd,
    required this.min,
    required this.max,
    this.divisions,
  });

  final String label;

  /// Accessible name, when [label] relies on what the menu shows around it.
  final String? semanticLabel;
  final double value;

  /// Writes a value with its unit.
  final String Function(double value) formatValue;
  final ValueChanged<double> onChanged;
  final ValueChanged<double>? onChangeEnd;
  final double min;
  final double max;
  final int? divisions;

  @override
  State<TpMenuSlider> createState() => _TpMenuSliderState();
}

class _TpMenuSliderState extends State<TpMenuSlider> {
  final FocusNode _focusNode = FocusNode(debugLabel: 'TpMenuSlider');
  TpMenuRegistry? _registry;
  late final TpMenuEntry _entry = TpMenuEntry(_focusNode)..enabled = true;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final TpMenuRegistry? registry = TpMenuScope.maybeOf(context);
    if (registry != _registry) {
      _registry?.remove(_entry);
      _registry = registry;
      _registry?.add(_entry);
    }
    _entry.label = widget.label;
  }

  @override
  void didUpdateWidget(TpMenuSlider oldWidget) {
    super.didUpdateWidget(oldWidget);
    _entry.label = widget.label;
  }

  @override
  void dispose() {
    _registry?.remove(_entry);
    _focusNode.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final TpThemeData theme = context.tp;
    final bool desktop = tpIsDesktop(defaultTargetPlatform);
    return Padding(
      padding: EdgeInsets.symmetric(
          horizontal: desktop ? theme.space.base : theme.space.lg),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: <Widget>[
          // The slider announces both.
          ExcludeSemantics(
            child: Row(
              children: <Widget>[
                Expanded(child: Text(widget.label)),
                Text(widget.formatValue(widget.value),
                    style: theme.type.small
                        .copyWith(color: theme.colors.textMuted)),
              ],
            ),
          ),
          TpSlider(
            value: widget.value,
            min: widget.min,
            max: widget.max,
            divisions: widget.divisions,
            semanticLabel: widget.semanticLabel ?? widget.label,
            formatValue: widget.formatValue,
            adjustsVertically: false,
            focusNode: _focusNode,
            height: desktop ? 40 : TpSlider.defaultHeight,
            onChanged: widget.onChanged,
            onChangeEnd: widget.onChangeEnd,
          ),
        ],
      ),
    );
  }
}
