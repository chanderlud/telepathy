import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:telepathy/widgets/meters/audio_level.dart';

/// A latency in milliseconds with an icon colored from good to bad. Null stands
/// for one that was not measured yet.
class LatencyLabel extends StatelessWidget {
  final int? latency;

  /// Comes before the number, such as "Max".
  final String? prefix;
  final double iconSize;

  const LatencyLabel({
    super.key,
    required this.latency,
    this.prefix,
    this.iconSize = 24,
  });

  @override
  Widget build(BuildContext context) {
    final TpColors colors = context.tp.colors;
    final int? latency = this.latency;
    final String value = latency == null ? '–' : '$latency ms';
    return Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        TpIcon(
          TpIcons.latency,
          size: iconSize,
          color: latency == null
              ? colors.textDisabled
              : getColor(colors, (latency / 200).clamp(0, 1)),
          semanticLabel: 'Latency icon',
        ),
        SizedBox(width: iconSize * 0.3),
        Text(prefix == null ? value : '$prefix $value',
            semanticsLabel: latency == null ? 'Not measured yet' : null,
            style: context.tp.type.small),
      ],
    );
  }
}
