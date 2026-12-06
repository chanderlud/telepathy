import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// A full-screen page that fades in while rising 12 px over 200 ms, on the
/// app background color.
class TpPageRoute<T> extends PageRouteBuilder<T> {
  TpPageRoute({required WidgetBuilder builder, super.settings})
      : super(
          opaque: true,
          transitionDuration: const Duration(milliseconds: 200),
          reverseTransitionDuration: const Duration(milliseconds: 200),
          pageBuilder: (BuildContext context, Animation<double> animation,
                  Animation<double> secondaryAnimation) =>
              ColoredBox(
            color: context.tp.colors.bgApp,
            child: Builder(builder: builder),
          ),
          transitionsBuilder: (BuildContext context,
              Animation<double> animation,
              Animation<double> secondaryAnimation,
              Widget child) {
            final Animation<double> curved = CurvedAnimation(
              parent: animation,
              curve: Curves.easeOutCubic,
              reverseCurve: Curves.easeInCubic,
            );
            return FadeTransition(
              opacity: curved,
              child: AnimatedBuilder(
                animation: curved,
                builder: (BuildContext context, Widget? child) =>
                    Transform.translate(
                  offset: Offset(0, 12 * (1 - curved.value)),
                  child: child,
                ),
                child: child,
              ),
            );
          },
        );
}
