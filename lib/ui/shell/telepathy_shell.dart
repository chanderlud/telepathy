// The shell still builds on MaterialApp until every Material widget in the
// tree has been replaced; see docs/plans/2026-12-06-001-refactor-custom-ui-design-system-plan.md.
// ignore: deprecated_member_use
import 'package:flutter/material.dart' hide Overlay;
import 'package:telepathy/controllers/interface_controller.dart'
    show darkenColor;
import 'package:telepathy/core/theme/app_theme.dart';
import 'package:telepathy/ui/ui.dart';

/// The app root without window or backend lifecycle: navigator, theme, and
/// text defaults. Widget tests pump this directly, because TelepathyApp
/// talks to the native window manager.
class TelepathyShell extends StatelessWidget {
  const TelepathyShell({
    super.key,
    required this.home,
    this.accent = TpColors.defaultAccent,
    this.navigatorKey,
    this.title = 'Telepathy',
  });

  final Widget home;
  final Color accent;
  final GlobalKey<NavigatorState>? navigatorKey;
  final String title;

  @override
  Widget build(BuildContext context) {
    final int primary = accent.toARGB32();
    return MaterialApp(
      title: title,
      navigatorKey: navigatorKey,
      theme: AppTheme.dark(
        context,
        primaryColor: primary,
        secondaryColor: darkenColor(primary, 0.1),
      ),
      builder: (BuildContext context, Widget? child) {
        return AnimatedTelepathyTheme(
          data: TpThemeData.dark(accent: accent),
          child: child!,
        );
      },
      home: home,
    );
  }
}
