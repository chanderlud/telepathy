import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// A full-screen page that fades in while rising 12 px over 200 ms, on the
/// app background color. On iOS a leading-edge drag drives the transition
/// back to the previous page.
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
            final bool interactive =
                _usesBackSwipe && Navigator.of(context).userGestureInProgress;
            final Animation<double> curved = interactive
                ? animation
                : CurvedAnimation(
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

  HorizontalDragGestureRecognizer? _backDrag;
  int? _trackedPointer;
  bool _dragging = false;

  static bool get _usesBackSwipe =>
      !kIsWeb && defaultTargetPlatform == TargetPlatform.iOS;
  bool get _canStartSwipe =>
      isCurrent && !popGestureInProgress && popGestureEnabled;

  void _trackSwipe(PointerDownEvent event, double signedWidth) {
    if (_trackedPointer != null ||
        event.buttons != kPrimaryButton ||
        !_canStartSwipe) {
      return;
    }
    _trackedPointer = event.pointer;
    final HorizontalDragGestureRecognizer drag =
        _backDrag ??= HorizontalDragGestureRecognizer(debugOwner: this)
          ..dragStartBehavior = DragStartBehavior.down
          ..onlyAcceptDragOnThreshold = true
          ..onCancel = () {
            _trackedPointer = null;
          }
          ..onStart = (_) {
            if (!_canStartSwipe) return;
            _dragging = true;
            handleStartBackGesture(progress: 1);
          };
    drag
      ..onUpdate = (DragUpdateDetails details) {
        if (_dragging) {
          handleUpdateBackGestureProgress(
              progress: animation!.value - details.primaryDelta! / signedWidth);
        }
      }
      ..onEnd = (DragEndDetails details) {
        _trackedPointer = null;
        final double velocity = details.primaryVelocity! / signedWidth;
        unawaited(_finishSwipe(
            pop: velocity.abs() >= 1 ? velocity > 0 : animation!.value < 0.5));
      }
      ..addPointer(event);
  }

  Future<void> _finishSwipe({required bool pop}) async {
    if (!_dragging) return;
    _dragging = false;
    final NavigatorState nav = navigator!;
    try {
      if (pop && isCurrent) await nav.maybePop<T>();
      // A PopScope can veto the pop after the drag has already started.
      if (isActive) {
        await controller!.forward().orCancel;
      } else {
        await completed;
      }
    } on TickerCanceled {
      // A subsequent navigation took over the animation.
    } finally {
      if (nav.mounted) nav.didStopUserGesture();
    }
  }

  @override
  Widget buildTransitions(BuildContext context, Animation<double> animation,
      Animation<double> secondaryAnimation, Widget child) {
    final Widget page =
        super.buildTransitions(context, animation, secondaryAnimation, child);
    if (!_usesBackSwipe || isFirst) return page;
    final bool rtl = Directionality.of(context) == TextDirection.rtl;
    return Stack(fit: StackFit.passthrough, children: <Widget>[
      page,
      PositionedDirectional(
        start: 0,
        top: 0,
        bottom: 0,
        width: 20,
        child: Listener(
          behavior: HitTestBehavior.translucent,
          onPointerDown: (event) {
            final double width = context.size!.width;
            _trackSwipe(event, rtl ? -width : width);
          },
          onPointerCancel: (event) {
            if (event.pointer == _trackedPointer) {
              unawaited(_finishSwipe(pop: false));
            }
          },
        ),
      ),
    ]);
  }

  @override
  void dispose() {
    _backDrag?.dispose();
    if (_dragging) {
      final NavigatorState nav = navigator!;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (nav.mounted) nav.didStopUserGesture();
      });
    }
    super.dispose();
  }
}
