import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/components/tp_surface.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// A Telepathy dialog surface: a panel with the accent edge and a deep
/// shadow, 10 px corners, 24 px padding, an optional [title], scrollable
/// [content], and a right-aligned [actions] row.
///
/// Show it with [showTpDialog] or push a [TpDialogRoute].
class TpDialog extends StatelessWidget {
  const TpDialog({
    super.key,
    this.title,
    this.content,
    this.actions = const <Widget>[],
    this.width,
    this.semanticLabel,
    this.contentPadding,
    this.scrollable = true,
  });

  /// Usually a [Text]; rendered in the theme's heading style.
  final Widget? title;
  final Widget? content;

  /// Usually buttons. Laid out right-aligned with 8 px gaps and wrapped onto
  /// new lines when they do not fit.
  final List<Widget> actions;

  /// Fixed dialog width. When null the dialog sizes to its content between
  /// 280 and 560 px.
  final double? width;

  /// Accessible name for the dialog route. Defaults to the title text when
  /// the title is a [Text].
  final String? semanticLabel;

  /// Padding around the whole surface. Defaults to 24 px.
  final EdgeInsetsGeometry? contentPadding;

  /// Whether [content] scrolls when it exceeds the space available, including
  /// when the keyboard is open.
  /// Set to false when the content manages its own scrolling.
  final bool scrollable;

  static const double minWidth = 280;
  static const double maxWidth = 560;

  /// Windows narrower than this get 16 px side insets instead of 40, so
  /// dialogs keep their width on phones and narrow desktop windows.
  static const double narrowWindowWidth = 480;

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    final String? label =
        semanticLabel ?? (title is Text ? (title! as Text).data : null);

    final List<Widget> children = <Widget>[
      if (title != null)
        DefaultTextStyle.merge(
          style: theme.type.heading,
          child: Semantics(header: true, child: title!),
        ),
      if (title != null && content != null) SizedBox(height: theme.space.xl),
      if (content != null)
        Flexible(
          child: scrollable ? SingleChildScrollView(child: content!) : content!,
        ),
      if (actions.isNotEmpty) ...<Widget>[
        SizedBox(height: theme.space.xxl),
        OverflowBar(
          alignment: MainAxisAlignment.end,
          overflowAlignment: OverflowBarAlignment.end,
          spacing: theme.space.md,
          overflowSpacing: theme.space.md,
          children: actions,
        ),
      ],
    ];

    Widget surface = DecoratedBox(
      decoration: BoxDecoration(
        borderRadius: BorderRadius.circular(theme.radii.lg),
        boxShadow: <BoxShadow>[
          BoxShadow(
            color: theme.colors.shadow,
            blurRadius: 40,
            offset: const Offset(0, 16),
          ),
        ],
      ),
      child: TpSurface(
        accentEdge: true,
        child: Padding(
          padding: contentPadding ?? EdgeInsets.all(theme.space.xxl),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: children,
          ),
        ),
      ),
    );

    surface = width != null
        ? SizedBox(width: width, child: surface)
        : ConstrainedBox(
            constraints:
                const BoxConstraints(minWidth: minWidth, maxWidth: maxWidth),
            // Like Material dialogs, size to content in 56 px steps, so
            // content measured by intrinsic width (a Wrap, for example) gets
            // a little slack instead of wrapping early.
            child: IntrinsicWidth(stepWidth: 56, child: surface),
          );

    final bool narrow =
        (MediaQuery.maybeSizeOf(context)?.width ?? double.infinity) <
            narrowWindowWidth;
    return Semantics(
      scopesRoute: true,
      namesRoute: true,
      explicitChildNodes: true,
      label: label,
      child: AnimatedPadding(
        padding: MediaQuery.viewInsetsOf(context) +
            EdgeInsets.symmetric(horizontal: narrow ? 16 : 40, vertical: 24),
        duration: theme.motion.scaled(theme.motion.fast,
            disableAnimations: MediaQuery.disableAnimationsOf(context)),
        curve: Curves.decelerate,
        child: MediaQuery.removeViewInsets(
          context: context,
          removeLeft: true,
          removeTop: true,
          removeRight: true,
          removeBottom: true,
          child: Center(child: surface),
        ),
      ),
    );
  }
}

/// A modal route for Telepathy dialogs: a 54% black scrim, a 150 ms fade
/// and scale-in, Esc to close when [barrierDismissible], and the theme and
/// default text style of the context that opened it.
class TpDialogRoute<T> extends RawDialogRoute<T> {
  TpDialogRoute({
    required BuildContext context,
    required WidgetBuilder builder,
    super.barrierDismissible = true,
    String? barrierLabel,
    Color? barrierColor,
    CapturedThemes? themes,
    super.settings,
  }) : super(
          barrierColor: barrierColor ?? TelepathyTheme.of(context).colors.scrim,
          barrierLabel: barrierLabel ?? 'Dismiss',
          transitionDuration:
              (MediaQuery.maybeDisableAnimationsOf(context) ?? false)
                  ? Duration.zero
                  : TelepathyTheme.of(context).motion.base,
          pageBuilder: (BuildContext buildContext, Animation<double> animation,
              Animation<double> secondaryAnimation) {
            final Widget page = Builder(
              builder: (BuildContext themedContext) {
                return DefaultTextStyle(
                  style: themedContext.tp.type.base,
                  child: Builder(builder: builder),
                );
              },
            );
            return SafeArea(child: themes?.wrap(page) ?? page);
          },
          transitionBuilder: _buildTransition,
        );

  static Widget _buildTransition(
    BuildContext context,
    Animation<double> animation,
    Animation<double> secondaryAnimation,
    Widget child,
  ) {
    final CurvedAnimation curved = CurvedAnimation(
      parent: animation,
      curve: Curves.easeOutCubic,
      reverseCurve: Curves.easeInCubic,
    );
    return FadeTransition(
      opacity: curved,
      child: ScaleTransition(
        scale: Tween<double>(begin: 0.98, end: 1).animate(curved),
        child: child,
      ),
    );
  }
}

/// Shows a dialog above the current contents of the app and returns the
/// value it is popped with.
///
/// Themes from [context] are captured into the route, so a dialog opened
/// from a context below a nested theme or through a navigator key still
/// renders with the right tokens.
Future<T?> showTpDialog<T>({
  required BuildContext context,
  required WidgetBuilder builder,
  bool barrierDismissible = true,
  String? barrierLabel,
  Color? barrierColor,
  bool useRootNavigator = true,
  RouteSettings? routeSettings,
}) {
  final NavigatorState navigator =
      Navigator.of(context, rootNavigator: useRootNavigator);
  return navigator.push<T>(TpDialogRoute<T>(
    context: context,
    builder: builder,
    barrierDismissible: barrierDismissible,
    barrierLabel: barrierLabel,
    barrierColor: barrierColor,
    themes: InheritedTheme.capture(from: context, to: navigator.context),
    settings: routeSettings,
  ));
}
