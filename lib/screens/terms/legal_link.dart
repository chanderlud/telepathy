import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:url_launcher/link.dart';
import 'package:url_launcher/url_launcher.dart';

class LegalLink extends StatelessWidget {
  static const terms =
      LegalLink._('Terms of Service', 'https://telepathy.nexus/terms');
  static const privacy =
      LegalLink._('Privacy Policy', 'https://telepathy.nexus/privacy/policy');
  static const contact =
      LegalLink._('chander@telepathy.nexus', 'mailto:chander@telepathy.nexus');

  const LegalLink._(this.label, this.url, [this.child]);

  LegalLink withChild(Widget child) => LegalLink._(label, url, child);

  final String label;
  final String url;
  final Widget? child;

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

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    final uri = Uri.parse(url);
    final content = child ??
        ConstrainedBox(
          constraints:
              const BoxConstraints(minHeight: TpDensity.minTouchTarget),
          child: Center(
            widthFactor: 1,
            heightFactor: 1,
            child: Text(
              label,
              style: theme.type.strong.copyWith(
                color: theme.colors.textPrimary,
                decoration: TextDecoration.underline,
                decorationColor: theme.colors.textHint,
              ),
            ),
          ),
        );
    if (kIsWeb) {
      // Let the browser handle the anchor once, including keyboard and modified clicks.
      return Link(
        uri: uri,
        target: uri.isScheme('mailto') ? LinkTarget.self : LinkTarget.blank,
        builder: (context, follow) =>
            TpPressable(isButton: false, onPressed: follow, child: content),
      );
    }
    return TpPressable(
      isButton: false,
      onPressed: () => _open(context, uri),
      child: Semantics(link: true, linkUrl: uri, child: content),
    );
  }
}
