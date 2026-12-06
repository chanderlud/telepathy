import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/ui.dart';

class SettingsHeader extends StatelessWidget {
  final bool isNarrow;
  final bool showMenu;
  final VoidCallback onBack;
  final VoidCallback onToggleMenu;

  const SettingsHeader({
    super.key,
    required this.isNarrow,
    required this.showMenu,
    required this.onBack,
    required this.onToggleMenu,
  });

  @override
  Widget build(BuildContext context) {
    return Align(
      alignment: Alignment.topLeft,
      child: Container(
        padding: const EdgeInsets.only(left: 5, top: 5, bottom: 5),
        decoration: BoxDecoration(
          color: showMenu ? null : context.tp.colors.bgRaised,
          borderRadius: const BorderRadius.only(
            bottomLeft: Radius.circular(8),
            bottomRight: Radius.circular(8),
          ),
        ),
        child: Row(
          children: [
            TpIconButton(
              density: TpDensity.comfortable,
              icon: const TpIcon(
                TpIcons.back,
                semanticLabel: 'Close Settings',
                size: 30,
              ),
              onPressed: onBack,
            ),
            const SizedBox(width: 3),
            if (isNarrow)
              TpIconButton(
                density: TpDensity.comfortable,
                icon: TpIcon(
                  showMenu ? TpIcons.hamburgerOpened : TpIcons.hamburgerClosed,
                  semanticLabel: 'Menu',
                  size: 30,
                ),
                onPressed: onToggleMenu,
              ),
          ],
        ),
      ),
    );
  }
}
