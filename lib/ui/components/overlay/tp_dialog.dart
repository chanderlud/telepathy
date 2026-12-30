import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/components/surfaces/tp_surface.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// A dialog surface with an optional [title], scrollable [content], and
/// right-aligned [actions]. Show it with [showTpDialog].
///
/// In a window as short as a phone in landscape the title and the actions scroll
/// with the content, because the on-screen keyboard leaves them no room.
class TpDialog extends StatefulWidget {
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

  /// Set to false when [content] manages its own scrolling.
  final bool scrollable;

  static const double minWidth = 280;
  static const double maxWidth = 560;

  /// Windows narrower than this get 16 px side insets instead of 40, so
  /// dialogs keep their width on phones and narrow desktop windows.
  static const double narrowWindowWidth = 480;

  /// Windows shorter than this scroll the whole dialog. The keyboard does not
  /// count, or the dialog would change under the text field it is for.
  static const double shortWindowHeight = 480;

  @override
  State<TpDialog> createState() => _TpDialogState();
}

class _TpDialogState extends State<TpDialog> {
  /// Keeps the content's state when the phone is turned.
  final GlobalKey _contentKey = GlobalKey();

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    final Widget? title = widget.title;
    final double? width = widget.width;
    final Size window =
        MediaQuery.maybeSizeOf(context) ?? const Size.square(double.infinity);
    final bool scrollsWhole =
        widget.scrollable && window.height < TpDialog.shortWindowHeight;
    final String? label =
        widget.semanticLabel ?? (title is Text ? title.data : null);
    final Widget? content = widget.content == null
        ? null
        : KeyedSubtree(key: _contentKey, child: widget.content!);

    final List<Widget> children = <Widget>[
      if (title != null)
        DefaultTextStyle.merge(
          style: theme.type.heading,
          child: Semantics(header: true, child: title),
        ),
      if (title != null && content != null) SizedBox(height: theme.space.xl),
      if (content != null)
        if (scrollsWhole)
          content
        else
          Flexible(
            child: widget.scrollable
                ? SingleChildScrollView(child: content)
                : content,
          ),
      if (widget.actions.isNotEmpty) ...<Widget>[
        SizedBox(height: theme.space.xxl),
        OverflowBar(
          alignment: MainAxisAlignment.end,
          overflowAlignment: OverflowBarAlignment.end,
          spacing: theme.space.md,
          overflowSpacing: theme.space.md,
          children: widget.actions,
        ),
      ],
    ];

    Widget body = Padding(
      padding: widget.contentPadding ??
          EdgeInsets.all(scrollsWhole ? theme.space.xl : theme.space.xxl),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: children,
      ),
    );
    if (scrollsWhole) body = SingleChildScrollView(child: body);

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
      child: TpSurface(child: body),
    );

    surface = width != null
        ? SizedBox(width: width, child: surface)
        : ConstrainedBox(
            constraints: const BoxConstraints(
                minWidth: TpDialog.minWidth, maxWidth: TpDialog.maxWidth),
            // Sizes in 56 px steps, because content measured by intrinsic
            // width, such as a Wrap, would otherwise wrap early.
            child: IntrinsicWidth(stepWidth: 56, child: surface),
          );

    final bool narrow = window.width < TpDialog.narrowWindowWidth;
    return Semantics(
      scopesRoute: true,
      namesRoute: true,
      explicitChildNodes: true,
      label: label,
      child: AnimatedPadding(
        padding: MediaQuery.viewInsetsOf(context) +
            EdgeInsets.symmetric(
                horizontal: narrow ? 16 : 40, vertical: scrollsWhole ? 8 : 24),
        // A text field scrolls into view when the keyboard has moved, and would
        // miss the rest of an animation.
        duration: scrollsWhole
            ? Duration.zero
            : theme.motion.scaled(theme.motion.fast,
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

/// Carries the theme and default text style of the context that opened it.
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

/// Returns the value the dialog is popped with. The route captures the themes
/// of [context], so a dialog opened below a nested theme keeps its tokens.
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
