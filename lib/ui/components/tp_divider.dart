import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// A 1 px horizontal rule centered in a [height] tall box.
class TpDivider extends StatelessWidget {
  const TpDivider({
    super.key,
    this.height = 16,
    this.indent = 0,
    this.endIndent = 0,
    this.color,
  });

  final double height;
  final double indent;
  final double endIndent;
  final Color? color;

  @override
  Widget build(BuildContext context) {
    return SizedBox(
      height: height,
      child: Center(
        child: Container(
          height: 1,
          margin: EdgeInsetsDirectional.only(start: indent, end: endIndent),
          color: color ?? context.tp.colors.borderSubtle,
        ),
      ),
    );
  }
}
