// The shell still builds on MaterialApp until every Material widget in the
// tree has been replaced; see docs/plans/2026-12-06-001-refactor-custom-ui-design-system-plan.md.
// ignore: deprecated_member_use
import 'package:flutter/material.dart' hide Overlay;
import 'package:telepathy/core/theme/app_theme.dart';
import 'package:telepathy/ui/components/tp_toast.dart';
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
    final TpThemeData tokens = TpThemeData.dark(accent: accent);
    return MaterialApp(
      title: title,
      navigatorKey: navigatorKey,
      theme: AppTheme.fromTokens(context, tokens),
      builder: (BuildContext context, Widget? child) {
        return AnimatedTelepathyTheme(
          data: tokens,
          // Above the navigator, so toasts stay visible over dialogs and
          // page transitions.
          child: TpToastHost(child: child!),
        );
      },
      home: home,
    );
  }
}
