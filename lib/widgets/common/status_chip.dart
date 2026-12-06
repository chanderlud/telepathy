import 'package:flutter/widgets.dart';
import 'package:flutter_svg/flutter_svg.dart';
import 'package:telepathy/core/theme/tokens.dart';

/// Meaning carried by a status icon's color.
enum StatusTone {
  positive(TelepathyColors.positive),
  caution(TelepathyColors.caution),
  danger(TelepathyColors.danger),
  neutral(TelepathyColors.muted);

  const StatusTone(this.color);

  final Color color;
}

/// A pill in the style of the room member chips and the Session Manager badge:
/// neutral fill, faint outline, and an icon whose color carries the status.
///
/// Tappable when [onTap] is set; [expanded] adds a chevron for pills that open
/// details in place.
class StatusChip extends StatelessWidget {
  const StatusChip({
    super.key,
    required this.label,
    required this.tone,
    this.icon,
    this.onTap,
    this.expanded,
    this.semanticsLabel,
  });

  final String label;
  final StatusTone tone;

  /// Path of an SVG asset drawn in the tone color.
  final String? icon;
  final VoidCallback? onTap;

  /// Whether the details this pill controls are open; null for plain pills.
  final bool? expanded;
  final String? semanticsLabel;

  @override
  Widget build(BuildContext context) {
    final Widget pill = Container(
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
      decoration: BoxDecoration(
        color: TelepathyColors.raised,
        borderRadius: BorderRadius.circular(14),
        border: Border.all(color: TelepathyColors.outline),
      ),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          if (icon != null) ...[
            SvgPicture.asset(
              icon!,
              width: 15,
              height: 15,
              colorFilter: ColorFilter.mode(tone.color, BlendMode.srcIn),
            ),
            const SizedBox(width: 6),
          ],
          Text(
            label,
            maxLines: 1,
            style: const TextStyle(
              fontFamily: TelepathyText.fontFamily,
              fontSize: 13,
              color: TelepathyColors.foreground,
            ),
          ),
          if (expanded != null) ...[
            const SizedBox(width: 2),
            SvgPicture.asset(
              expanded!
                  ? 'assets/icons/DropdownUp.svg'
                  : 'assets/icons/DropdownDown.svg',
              width: 16,
              height: 16,
              colorFilter: const ColorFilter.mode(
                  TelepathyColors.muted, BlendMode.srcIn),
            ),
          ],
        ],
      ),
    );

    return Semantics(
      container: true,
      button: onTap != null,
      expanded: expanded,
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

/// A bare status icon, for places where a pill would crowd the layout.
class StatusIcon extends StatelessWidget {
  const StatusIcon({
    super.key,
    required this.icon,
    required this.tone,
    required this.semanticsLabel,
    this.size = 16,
  });

  final String icon;
  final StatusTone tone;
  final String semanticsLabel;
  final double size;

  @override
  Widget build(BuildContext context) {
    return SvgPicture.asset(
      icon,
      width: size,
      height: size,
      semanticsLabel: semanticsLabel,
      colorFilter: ColorFilter.mode(tone.color, BlendMode.srcIn),
    );
  }
}
