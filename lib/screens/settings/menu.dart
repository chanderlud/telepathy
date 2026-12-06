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

/// A sidebar entry: an accent fill when selected, the hover accent while the
/// pointer is over it, and the press tint while pressed.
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
    final colors = context.tp.colors;
    final BorderRadius radius = BorderRadius.circular(context.tp.radii.sm);

    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 20),
      child: TpPressable.builder(
        onPressed: onTap,
        selected: selected,
        borderRadius: radius,
        showStateOverlay: false,
        child: Text(text, style: context.tp.type.label),
        builder:
            (BuildContext context, Set<WidgetState> states, Widget? child) {
          final Color fill = states.contains(WidgetState.hovered)
              ? colors.accentHover
              : selected
                  ? colors.accent
                  : colors.bgSunken;
          // The hover state already changes the fill; only the press tint
          // is layered on top.
          return TpStateOverlay(
            states: states.difference(<WidgetState>{WidgetState.hovered}),
            borderRadius: radius,
            child: Container(
              padding: const EdgeInsets.symmetric(vertical: 5, horizontal: 10),
              width: 175,
              decoration: BoxDecoration(color: fill, borderRadius: radius),
              child: child,
            ),
          );
        },
      ),
    );
  }
}
