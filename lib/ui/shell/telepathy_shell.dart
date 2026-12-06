import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/ui.dart';

/// The app root without window or backend lifecycle: navigator, theme, text
/// defaults, scrolling, and the toast host. Widget tests pump this directly,
/// because TelepathyApp talks to the native window manager.
///
/// Built on [WidgetsApp]: every page is a [TpPageRoute] on the app
/// background, text defaults to the theme's base style, and the accent
/// animates when the user changes it.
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
    return WidgetsApp(
      title: title,
      color: tokens.colors.accent,
      navigatorKey: navigatorKey,
      textStyle: tokens.type.base,
      pageRouteBuilder: <T>(RouteSettings settings, WidgetBuilder builder) =>
          TpPageRoute<T>(settings: settings, builder: builder),
      builder: (BuildContext context, Widget? child) {
        return AnimatedTelepathyTheme(
          data: tokens,
          child: Builder(
            builder: (BuildContext context) {
              final TpThemeData theme = context.tp;
              return DefaultSelectionStyle(
                cursorColor: theme.colors.accent,
                selectionColor: theme.colors.selection,
                child: ScrollConfiguration(
                  behavior: const TpScrollBehavior(),
                  // Above the navigator, so toasts stay visible over dialogs
                  // and page transitions.
                  child: TpToastHost(child: child!),
                ),
              );
            },
          ),
        );
      },
      home: home,
    );
  }
}
