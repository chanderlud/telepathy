import 'package:flutter/widgets.dart';
import 'package:telepathy/core/terms.dart';
import 'package:telepathy/core/utils/index.dart';
import 'package:telepathy/screens/terms/legal_link.dart';
import 'package:telepathy/ui/ui.dart';

class PrivacyNotice extends StatelessWidget {
  const PrivacyNotice({super.key});

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    final space = theme.space;
    final date = formatDate(DateTime.parse(Terms.privacyVersion));
    const title = 'Privacy Policy updated';
    final largeText = MediaQuery.textScalerOf(context).scale(1) > 1.3;
    return TpDialog(
      semanticLabel: title,
      width: 412,
      contentPadding: largeText ? EdgeInsets.all(space.xl) : null,
      content: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        mainAxisSize: MainAxisSize.min,
        children: [
          Row(children: [
            if (!largeText) ...[
              TpAvatar(
                radius: 24,
                backgroundColor: theme.colors.accentSoft,
                child: TpIcon(TpIcons.shieldYes,
                    color: theme.colors.accentText, size: 28),
              ),
              SizedBox(width: space.lg),
            ],
            Expanded(
                child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Focus(
                  autofocus: true,
                  skipTraversal: true,
                  child: Semantics(
                      header: true,
                      child: Text(title,
                          style: largeText
                              ? theme.type.subheading
                              : theme.type.heading)),
                ),
                SizedBox(height: space.xxs),
                Text('Effective $date',
                    style: theme.type.caption
                        .copyWith(color: theme.colors.textMuted)),
              ],
            )),
          ]),
          SizedBox(height: space.xl),
          const Text(
              'No action needed. You can find the policy in Settings under General.'),
        ],
      ),
      actions: [
        OverflowBar(
          alignment: MainAxisAlignment.spaceBetween,
          spacing: space.lg,
          overflowAlignment: OverflowBarAlignment.end,
          overflowSpacing: space.md,
          children: [
            LegalLink.privacy.withChild(ConstrainedBox(
              constraints:
                  const BoxConstraints(minHeight: TpDensity.minTouchTarget),
              child: Row(mainAxisSize: MainAxisSize.min, children: [
                Flexible(
                    child: Text('Read policy',
                        semanticsLabel: 'Read Privacy Policy',
                        style: theme.type.strong.copyWith(
                          decoration: TextDecoration.underline,
                          decorationColor: theme.colors.textHint,
                        ))),
                SizedBox(width: space.sm),
                TpIcon(TpIcons.externalLink,
                    size: 16, color: theme.colors.textMuted),
              ]),
            )),
            TpButton(
                label: 'Close',
                density: TpDensity.standard,
                onPressed: () => Navigator.pop(context)),
          ],
        ),
      ],
    );
  }
}
