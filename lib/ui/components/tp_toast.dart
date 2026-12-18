import 'dart:async';
import 'dart:collection';
import 'dart:math' as math;

import 'package:flutter/semantics.dart';
import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/foundation/tp_pressable.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

/// Visual tone of a toast. Neutral toasts show only text; the other tones
/// add a small status dot.
enum TpToastTone { neutral, success, danger }

/// Brief, non-blocking messages shown at the bottom center of the app.
///
/// Toasts are queued and shown one at a time by the nearest [TpToastHost].
/// Each toast is announced to screen readers and can be dismissed early by
/// tapping it.
abstract final class TpToast {
  static const Duration defaultDuration = Duration(milliseconds: 2500);

  /// Queues [message] on the nearest [TpToastHost].
  ///
  /// When there is no host above [context], the toast is shown immediately
  /// in the root [Overlay] instead, without queueing. When there is no
  /// overlay either, the message is only announced.
  static void show(
    BuildContext context,
    String message, {
    Duration duration = defaultDuration,
    TpToastTone tone = TpToastTone.neutral,
  }) {
    final _TpToastRequest request = _TpToastRequest(message, duration, tone);
    final _TpToastScope? scope =
        context.getInheritedWidgetOfExactType<_TpToastScope>();
    if (scope != null) {
      scope.host._enqueue(request);
      return;
    }

    _announce(context, message);
    final OverlayState? overlay = Overlay.maybeOf(context, rootOverlay: true);
    if (overlay == null) {
      return;
    }
    final CapturedThemes themes =
        InheritedTheme.capture(from: context, to: overlay.context);
    late final OverlayEntry entry;
    entry = OverlayEntry(
      builder: (BuildContext overlayContext) => themes.wrap(
        _TpToastPresenter(
          request: request,
          onDone: () {
            if (entry.mounted) entry.remove();
            entry.dispose();
          },
        ),
      ),
    );
    overlay.insert(entry);
  }

  static void _announce(BuildContext context, String message) {
    final view = View.maybeOf(context);
    if (view == null) return;
    unawaited(SemanticsService.sendAnnouncement(
      view,
      message,
      Directionality.maybeOf(context) ?? TextDirection.ltr,
    ));
  }
}

/// Hosts the toast queue for everything below it. The app shell installs
/// one above the navigator, so toasts stay visible over dialogs and page
/// transitions.
class TpToastHost extends StatefulWidget {
  const TpToastHost({super.key, required this.child});

  final Widget child;

  @override
  State<TpToastHost> createState() => _TpToastHostState();
}

class _TpToastHostState extends State<TpToastHost> {
  final Queue<_TpToastRequest> _queue = Queue<_TpToastRequest>();
  _TpToastRequest? _current;

  void _enqueue(_TpToastRequest request) {
    _queue.add(request);
    if (_current == null) _showNext();
  }

  void _showNext() {
    if (!mounted) return;
    setState(() {
      _current = _queue.isEmpty ? null : _queue.removeFirst();
    });
    if (_current != null) {
      TpToast._announce(context, _current!.message);
    }
  }

  @override
  Widget build(BuildContext context) {
    return _TpToastScope(
      host: this,
      child: Stack(
        textDirection: TextDirection.ltr,
        fit: StackFit.passthrough,
        children: <Widget>[
          widget.child,
          if (_current != null)
            _TpToastPresenter(
              key: ObjectKey(_current),
              request: _current!,
              onDone: _showNext,
            ),
        ],
      ),
    );
  }
}

class _TpToastScope extends InheritedWidget {
  const _TpToastScope({required this.host, required super.child});

  final _TpToastHostState host;

  @override
  bool updateShouldNotify(_TpToastScope oldWidget) => false;
}

class _TpToastRequest {
  _TpToastRequest(this.message, this.duration, this.tone);

  final String message;
  final Duration duration;
  final TpToastTone tone;
}

/// Animates one toast in, holds it for its duration, animates it out, and
/// then calls [onDone].
class _TpToastPresenter extends StatefulWidget {
  const _TpToastPresenter({
    super.key,
    required this.request,
    required this.onDone,
  });

  final _TpToastRequest request;
  final VoidCallback onDone;

  @override
  State<_TpToastPresenter> createState() => _TpToastPresenterState();
}

class _TpToastPresenterState extends State<_TpToastPresenter>
    with SingleTickerProviderStateMixin {
  late final AnimationController _controller = AnimationController(vsync: this);
  Timer? _holdTimer;
  bool _dismissing = false;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final theme = context.tp;
    final bool reduceMotion =
        MediaQuery.maybeDisableAnimationsOf(context) ?? false;
    _controller.duration =
        theme.motion.scaled(theme.motion.base, disableAnimations: reduceMotion);
    if (_controller.status == AnimationStatus.dismissed && !_dismissing) {
      _controller.forward();
      _holdTimer ??= Timer(widget.request.duration, _dismiss);
    }
  }

  Future<void> _dismiss() async {
    if (_dismissing) return;
    _dismissing = true;
    _holdTimer?.cancel();
    if (!mounted) return;
    await _controller.reverse();
    if (mounted) widget.onDone();
  }

  @override
  void dispose() {
    _holdTimer?.cancel();
    _controller.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    final double bottomInset = math.max(
      MediaQuery.maybeViewPaddingOf(context)?.bottom ?? 0,
      MediaQuery.maybeViewInsetsOf(context)?.bottom ?? 0,
    );
    final Color? dot = switch (widget.request.tone) {
      TpToastTone.neutral => null,
      TpToastTone.success => theme.colors.success,
      TpToastTone.danger => theme.colors.danger,
    };
    final CurvedAnimation curved =
        CurvedAnimation(parent: _controller, curve: theme.motion.enter);

    return Positioned(
      left: theme.space.gutter,
      right: theme.space.gutter,
      bottom: theme.space.xxl + bottomInset,
      child: Align(
        alignment: Alignment.bottomCenter,
        child: FadeTransition(
          opacity: curved,
          child: SlideTransition(
            position: Tween<Offset>(
              begin: const Offset(0, 8 / 44),
              end: Offset.zero,
            ).animate(curved),
            child: Semantics(
              container: true,
              liveRegion: true,
              child: TpPressable(
                onPressed: _dismiss,
                isButton: false,
                semanticLabel: widget.request.message,
                borderRadius: BorderRadius.circular(theme.radii.lg),
                child: ConstrainedBox(
                  constraints: const BoxConstraints(maxWidth: 480),
                  child: DecoratedBox(
                    decoration: BoxDecoration(
                      color: theme.colors.bgOverlay,
                      borderRadius: BorderRadius.circular(theme.radii.lg),
                      border: Border.all(color: theme.colors.borderDefault),
                      boxShadow: <BoxShadow>[
                        BoxShadow(
                          color: theme.colors.shadow,
                          blurRadius: 24,
                          offset: const Offset(0, 8),
                        ),
                      ],
                    ),
                    child: Padding(
                      padding: EdgeInsets.symmetric(
                        horizontal: theme.space.xl,
                        vertical: theme.space.lg,
                      ),
                      child: Row(
                        mainAxisSize: MainAxisSize.min,
                        children: <Widget>[
                          if (dot != null) ...<Widget>[
                            Container(
                              width: 8,
                              height: 8,
                              decoration: BoxDecoration(
                                color: dot,
                                shape: BoxShape.circle,
                              ),
                            ),
                            SizedBox(width: theme.space.base),
                          ],
                          Flexible(
                            child: ExcludeSemantics(
                              child: Text(
                                widget.request.message,
                                style: theme.type.base,
                              ),
                            ),
                          ),
                        ],
                      ),
                    ),
                  ),
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}
