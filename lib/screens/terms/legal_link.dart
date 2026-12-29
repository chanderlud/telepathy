import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:url_launcher/link.dart';
import 'package:url_launcher/url_launcher.dart';

class LegalLink extends StatelessWidget {
  static const terms =
      LegalLink._('Terms of Service', 'https://telepathy.nexus/terms');
  static const _privacyUrl = 'https://telepathy.nexus/privacy/policy';
  static const privacy = LegalLink._('Privacy Policy', _privacyUrl);
  static const readPolicy = LegalLink._('Read policy', _privacyUrl,
      semanticLabel: 'Read Privacy Policy', externalIcon: true);
  static const contact =
      LegalLink._('chander@telepathy.nexus', 'mailto:chander@telepathy.nexus');

  const LegalLink._(this.label, this.url,
      {this.builder, this.semanticLabel, this.externalIcon = false});

  LegalLink withBuilder(Widget Function(Color? highlight) builder) =>
      LegalLink._(label, url, builder: builder);

  final String label;
  final String url;
  final Widget Function(Color? highlight)? builder;
  final String? semanticLabel;
  final bool externalIcon;

  static Color? highlightColor(TpColors colors, Set<WidgetState> states) {
    if (states.contains(WidgetState.pressed)) return colors.accentText;
    if (states.contains(WidgetState.hovered)) {
      return Color.lerp(colors.accentText, colors.textPrimary, 0.4);
    }
    return null;
  }

  Future<void> _open(BuildContext context, Uri uri) async {
    try {
      if (await launchUrl(uri, mode: LaunchMode.externalApplication)) {
        return;
      }
    } catch (_) {
      // A missing handler can throw or return false, depending on the platform.
    }
    if (context.mounted) {
      TpToast.show(context, 'Could not open $url',
          duration: const Duration(seconds: 6));
    }
  }

  Widget _inline(BuildContext context, Color? highlight) {
    final theme = context.tp;
    final text = DecoratedBox(
      decoration: BoxDecoration(
        border: Border(
            bottom: BorderSide(color: highlight ?? theme.colors.textHint)),
      ),
      child: Text(label,
          semanticsLabel: semanticLabel,
          style: theme.type.strong
              .copyWith(color: highlight ?? theme.colors.textPrimary)),
    );
    return ConstrainedBox(
      constraints: const BoxConstraints(minHeight: TpDensity.minTouchTarget),
      child: Center(
        widthFactor: 1,
        heightFactor: 1,
        child: externalIcon
            ? Row(mainAxisSize: MainAxisSize.min, children: [
                Flexible(child: text),
                SizedBox(width: theme.space.sm),
                Padding(
                  padding: EdgeInsets.only(top: theme.space.xs),
                  child: TpIcon(TpIcons.externalLink,
                      size: 16, color: highlight ?? theme.colors.textMuted),
                ),
              ])
            : text,
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final uri = Uri.parse(url);
    Widget pressable(VoidCallback? onPressed) => TpPressable.builder(
          isButton: false,
          showStateOverlay: false,
          onPressed: onPressed,
          builder: (context, states, _) {
            final highlight = highlightColor(context.tp.colors, states);
            final content =
                builder?.call(highlight) ?? _inline(context, highlight);
            return kIsWeb
                ? content
                : Semantics(link: true, linkUrl: uri, child: content);
          },
        );

    if (kIsWeb) {
      // Let the browser handle the anchor once, including keyboard and modified clicks.
      return Link(
        uri: uri,
        target: uri.isScheme('mailto') ? LinkTarget.self : LinkTarget.blank,
        builder: (context, follow) => pressable(follow),
      );
    }
    return pressable(() => _open(context, uri));
  }
}
