import 'package:flutter/widgets.dart';
import 'package:flutter_svg/flutter_svg.dart';
import 'package:telepathy/core/theme/tokens.dart';

/// Meaning carried by a [StatusChip]'s color.
enum StatusTone {
  positive(TelepathyColors.positive),
  caution(TelepathyColors.caution),
  danger(TelepathyColors.danger),
  neutral(TelepathyColors.muted);

  const StatusTone(this.color);

  final Color color;
}

/// A compact pill with an optional icon. Tappable when [onTap] is set.
class StatusChip extends StatelessWidget {
  const StatusChip({
    super.key,
    required this.label,
    required this.tone,
    this.icon,
    this.onTap,
    this.semanticsLabel,
  });

  final String label;
  final StatusTone tone;

  /// Path of an SVG asset drawn in the tone color.
  final String? icon;
  final VoidCallback? onTap;
  final String? semanticsLabel;

  @override
  Widget build(BuildContext context) {
    final Widget pill = Container(
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
      decoration: BoxDecoration(
        color: tone.color.withValues(alpha: 0.13),
        borderRadius: BorderRadius.circular(999),
      ),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          if (icon != null) ...[
            SvgPicture.asset(
              icon!,
              width: 14,
              height: 14,
              colorFilter: ColorFilter.mode(tone.color, BlendMode.srcIn),
            ),
            const SizedBox(width: 6),
          ],
          Text(
            label,
            maxLines: 1,
            style: TextStyle(
              fontFamily: TelepathyText.fontFamily,
              fontSize: 12,
              fontWeight: FontWeight.w600,
              color: tone.color,
            ),
          ),
        ],
      ),
    );

    return Semantics(
      button: onTap != null,
      label: semanticsLabel ?? label,
      excludeSemantics: true,
      child: onTap == null
          ? pill
          : MouseRegion(
              cursor: SystemMouseCursors.click,
              child: GestureDetector(
                behavior: HitTestBehavior.opaque,
                onTap: onTap,
                child: pill,
              ),
            ),
    );
  }
}
