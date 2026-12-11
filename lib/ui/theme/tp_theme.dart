import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/theme/tp_colors.dart';
import 'package:telepathy/ui/theme/tp_metrics.dart';
import 'package:telepathy/ui/theme/tp_typography.dart';

/// All design tokens for one theme.
@immutable
class TpThemeData {
  const TpThemeData._(this.colors);

  factory TpThemeData.dark({
    Color accent = TpColors.defaultAccent,
    Color? accentHover,
  }) {
    return TpThemeData._(
        TpColors.dark(accent: accent, accentHover: accentHover));
  }

  final TpColors colors;

  TpTypography get type => const TpTypography();
  TpRadii get radii => const TpRadii();
  TpSpacing get space => const TpSpacing();
  TpMotion get motion => const TpMotion();
  TpFocusStyle get focus => const TpFocusStyle();

  static TpThemeData lerp(TpThemeData a, TpThemeData b, double t) {
    return TpThemeData._(TpColors.lerp(a.colors, b.colors, t));
  }

  @override
  bool operator ==(Object other) =>
      other is TpThemeData && other.colors == colors;

  @override
  int get hashCode => colors.hashCode;
}

/// Provides [TpThemeData] to descendants. Extends [InheritedTheme] so
/// [InheritedTheme.capture] carries it into routes pushed on other
/// navigators.
class TelepathyTheme extends InheritedTheme {
  const TelepathyTheme({super.key, required this.data, required super.child});

  final TpThemeData data;

  static final TpThemeData _fallback = TpThemeData.dark();

  /// The closest theme.
  ///
  /// When no [TelepathyTheme] is installed the default dark theme is
  /// returned, so a component still renders. A missing theme is a wiring
  /// mistake that silently shows default colors (the black switch thumb),
  /// so debug builds report the fallback as an error. Tests install the
  /// theme through `tpTestApp` or the shell.
  static TpThemeData of(BuildContext context) {
    final TelepathyTheme? theme =
        context.dependOnInheritedWidgetOfExactType<TelepathyTheme>();
    if (theme != null) {
      return theme.data;
    }
    assert(_debugReportMissingTheme(context));
    return _fallback;
  }

  static bool _debugReportMissingTheme(BuildContext context) {
    FlutterError.reportError(FlutterErrorDetails(
      library: 'Telepathy design system',
      context: ErrorDescription('while reading design tokens below'),
      informationCollector: () => <DiagnosticsNode>[
        DiagnosticsProperty<Widget>('widget', context.widget),
      ],
      exception: FlutterError(
        'TelepathyTheme.of() found no TelepathyTheme above this context and '
        'fell back to the default dark theme. Install TelepathyShell (the app '
        'root) or a TelepathyTheme above the widget; tests can use tpTestApp '
        'or pumpInShell.',
      ),
    ));
    return true;
  }

  @override
  Widget wrap(BuildContext context, Widget child) {
    return TelepathyTheme(data: data, child: child);
  }

  @override
  bool updateShouldNotify(TelepathyTheme oldWidget) => data != oldWidget.data;
}

/// Animates accent changes the way MaterialApp animated ThemeData changes.
class AnimatedTelepathyTheme extends ImplicitlyAnimatedWidget {
  const AnimatedTelepathyTheme({
    super.key,
    required this.data,
    required this.child,
    super.duration = const Duration(milliseconds: 200),
    super.curve = Curves.linear,
  });

  final TpThemeData data;
  final Widget child;

  @override
  AnimatedWidgetBaseState<AnimatedTelepathyTheme> createState() =>
      _AnimatedTelepathyThemeState();
}

class _AnimatedTelepathyThemeState
    extends AnimatedWidgetBaseState<AnimatedTelepathyTheme> {
  _TpThemeDataTween? _data;

  @override
  void forEachTween(TweenVisitor<dynamic> visitor) {
    _data = visitor(
      _data,
      widget.data,
      (dynamic value) => _TpThemeDataTween(begin: value as TpThemeData),
    ) as _TpThemeDataTween?;
  }

  @override
  Widget build(BuildContext context) {
    return TelepathyTheme(
        data: _data!.evaluate(animation), child: widget.child);
  }
}

class _TpThemeDataTween extends Tween<TpThemeData> {
  _TpThemeDataTween({super.begin});

  @override
  TpThemeData lerp(double t) => TpThemeData.lerp(begin!, end!, t);
}

extension TpThemeContext on BuildContext {
  /// Shorthand for TelepathyTheme.of(context).
  TpThemeData get tp => TelepathyTheme.of(this);
}
