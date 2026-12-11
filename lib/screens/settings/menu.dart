import 'package:flutter/widgets.dart';
import 'package:telepathy/screens/settings/view.dart';
import 'package:telepathy/ui/ui.dart';

class SettingsMenu extends StatelessWidget {
  final SettingsSection selected;
  final void Function(SettingsSection) onSectionSelected;
  final bool showOverlayItem;

  const SettingsMenu({
    super.key,
    required this.selected,
    required this.onSectionSelected,
    required this.showOverlayItem,
  });

  @override
  Widget build(BuildContext context) {
    return Column(
      mainAxisAlignment: MainAxisAlignment.start,
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        _buildItem(context, SettingsSection.general, 'General'),
        const SizedBox(height: 12),
        _buildItem(context, SettingsSection.audioVideo, 'Audio & Video'),
        const SizedBox(height: 12),
        _buildItem(context, SettingsSection.profiles, 'Profiles'),
        const SizedBox(height: 12),
        _buildItem(context, SettingsSection.networking, 'Networking'),
        const SizedBox(height: 12),
        _buildItem(context, SettingsSection.logs, 'View Log'),
        if (showOverlayItem) ...[
          const SizedBox(height: 12),
          _buildItem(context, SettingsSection.overlay, 'Overlay'),
        ],
      ],
    );
  }

  Widget _buildItem(
    BuildContext context,
    SettingsSection section,
    String text,
  ) {
    return SettingsMenuItem(
      text: text,
      selected: selected == section,
      onTap: () => onSectionSelected(section),
    );
  }
}

/// A sidebar entry. The selected entry carries an accent wash, outline, and
/// a glowing bar at its leading edge; hovering any other entry lightens it
/// and draws a hairline edge.
class SettingsMenuItem extends StatelessWidget {
  final String text;
  final bool selected;
  final VoidCallback onTap;

  const SettingsMenuItem({
    super.key,
    required this.text,
    required this.selected,
    required this.onTap,
  });

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    final colors = theme.colors;
    final BorderRadius radius = BorderRadius.circular(theme.radii.md);
    final Duration duration = theme.motion.scaled(theme.motion.fast,
        disableAnimations:
            MediaQuery.maybeDisableAnimationsOf(context) ?? false);

    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 12),
      child: TpPressable.builder(
        onPressed: onTap,
        selected: selected,
        borderRadius: radius,
        showStateOverlay: false,
        child: Text(text, style: context.tp.type.label),
        builder:
            (BuildContext context, Set<WidgetState> states, Widget? child) {
          final bool hovered = states.contains(WidgetState.hovered);
          final Color fill = selected
              ? (hovered
                  ? colors.accent.withValues(alpha: 0.24)
                  : colors.accentSoft)
              : hovered
                  ? colors.hoverOverlay
                  : colors.transparent;
          final Color edge = selected
              ? colors.accentBorder
              : hovered
                  ? colors.borderDefault
                  : colors.transparent;
          // The hover state already changes the fill; only the press tint
          // is layered on top.
          return TpStateOverlay(
            states: states.difference(<WidgetState>{WidgetState.hovered}),
            borderRadius: radius,
            child: AnimatedContainer(
              duration: duration,
              padding: const EdgeInsets.fromLTRB(8, 6, 10, 6),
              width: 176,
              decoration: BoxDecoration(
                color: fill,
                borderRadius: radius,
                border: Border.all(color: edge),
              ),
              child: Row(
                children: <Widget>[
                  AnimatedContainer(
                    duration: duration,
                    width: 3,
                    height: 18,
                    decoration: BoxDecoration(
                      color: selected ? colors.accentText : colors.transparent,
                      borderRadius: BorderRadius.circular(theme.radii.pill),
                      boxShadow: selected
                          ? <BoxShadow>[
                              BoxShadow(color: colors.accent, blurRadius: 8),
                            ]
                          : null,
                    ),
                  ),
                  const SizedBox(width: 10),
                  Expanded(child: child!),
                ],
              ),
            ),
          );
        },
      ),
    );
  }
}
