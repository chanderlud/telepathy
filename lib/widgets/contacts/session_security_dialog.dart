import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/core/theme/tokens.dart';
import 'package:telepathy/core/utils/index.dart';
import 'package:telepathy/screens/settings/view.dart';
import 'package:telepathy/widgets/common/index.dart';

/// Shows a contact's session encryption, or why their session was refused, in a
/// dialog styled like the app's other dialogs.
Future<void> showSessionSecurityDialog(BuildContext context,
    {required String name, required SessionStatus status}) {
  return showGeneralDialog<void>(
    context: context,
    barrierDismissible: true,
    barrierLabel: 'Close',
    barrierColor: const Color(0x8A000000),
    transitionDuration: const Duration(milliseconds: 150),
    pageBuilder: (dialogContext, _, __) =>
        _SessionSecurityDialog(name: name, status: status),
    transitionBuilder: (_, animation, __, child) => FadeTransition(
      opacity: CurvedAnimation(parent: animation, curve: Curves.easeOut),
      child: child,
    ),
  );
}

class _SessionSecurityDialog extends StatelessWidget {
  const _SessionSecurityDialog({required this.name, required this.status});

  final String name;
  final SessionStatus status;

  @override
  Widget build(BuildContext context) {
    final Color accent =
        Color(context.select<InterfaceController, int>((c) => c.primaryColor));
    final List<Widget> body = switch (status) {
      SessionStatus_Connected(
        :final security,
        :final relayed,
        :final remoteAddress
      ) =>
        [
          security.postQuantum
              ? const StatusChip(
                  label: 'Post-quantum',
                  tone: StatusTone.positive,
                  icon: postQuantumIcon)
              : const StatusChip(
                  label: 'Classical',
                  tone: StatusTone.caution,
                  icon: classicalIcon),
          const SizedBox(height: 12),
          Text(
            security.postQuantum
                ? 'Hybrid key exchange: ML-KEM-768 resists future quantum '
                    'computers, X25519 adds classical security.'
                : "$name's app didn't offer a post-quantum key exchange, so this "
                    'session uses classical encryption.',
            style: TelepathyText.caption.copyWith(fontSize: 13),
          ),
          const SizedBox(height: 12),
          DetailList(entries: [
            DetailEntry('Key exchange', keyExchangeLabel(security.keyExchange)),
            DetailEntry('Cipher', cipherSuiteLabel(security.cipherSuite)),
            const DetailEntry('Protocol', 'TLS 1.3 over QUIC'),
            const DetailEntry('Identity', 'Ed25519, matches contact'),
            DetailEntry('Route',
                relayed ? 'Relay $remoteAddress' : 'Direct $remoteAddress'),
          ]),
        ],
      SessionStatus_Refused(:final refusal) => [
          StatusChip(
              label: refusalLabel(refusal),
              tone: StatusTone.danger,
              icon: refusedIcon),
          const SizedBox(height: 12),
          Text(refusalExplanation(refusal, name),
              style: TelepathyText.body.copyWith(color: TelepathyColors.muted)),
        ],
      _ => const [Text('No active session.', style: TelepathyText.caption)],
    };

    return SafeArea(
      child: Center(
        child: Padding(
          padding: const EdgeInsets.all(24),
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 380),
            child: Semantics(
              scopesRoute: true,
              namesRoute: true,
              explicitChildNodes: true,
              label: name,
              child: Container(
                padding: const EdgeInsets.fromLTRB(24, 24, 16, 12),
                decoration: BoxDecoration(
                  color: const Color(0xFF232526),
                  borderRadius: BorderRadius.circular(24),
                ),
                // Dialog routes sit outside the Material text theme, so set a
                // complete style rather than merging into the debug fallback.
                child: DefaultTextStyle(
                  style: TelepathyText.body,
                  child: Column(
                    mainAxisSize: MainAxisSize.min,
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Padding(
                        padding: const EdgeInsets.only(right: 8),
                        child: Text(name,
                            style: TelepathyText.title.copyWith(
                                fontWeight: FontWeight.w400, fontSize: 22),
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis),
                      ),
                      const SizedBox(height: 14),
                      Padding(
                        padding: const EdgeInsets.only(right: 8),
                        child: Column(
                          mainAxisSize: MainAxisSize.min,
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: body,
                        ),
                      ),
                      const SizedBox(height: 12),
                      Row(
                        mainAxisAlignment: MainAxisAlignment.end,
                        children: [
                          if (status is SessionStatus_Connected)
                            _DialogAction(
                              label: 'Connection details',
                              color: accent,
                              onPressed: () {
                                Navigator.of(context).pop();
                                openSettings(context,
                                    initialSection:
                                        SettingsSection.connections);
                              },
                            ),
                          if (status
                              case SessionStatus_Refused(
                                refusal: SessionRefusal_NotPostQuantum()
                              ))
                            _DialogAction(
                              label: 'Encryption settings',
                              color: accent,
                              onPressed: () {
                                Navigator.of(context).pop();
                                openSettings(context,
                                    initialSection:
                                        SettingsSection.connections);
                              },
                            ),
                          _DialogAction(
                            label: 'Close',
                            color: accent,
                            onPressed: () => Navigator.of(context).pop(),
                          ),
                        ],
                      ),
                    ],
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

/// A text action in the accent color, like the actions of the app's dialogs.
class _DialogAction extends StatelessWidget {
  const _DialogAction(
      {required this.label, required this.color, required this.onPressed});

  final String label;
  final Color color;
  final VoidCallback onPressed;

  @override
  Widget build(BuildContext context) {
    return Semantics(
      container: true,
      button: true,
      label: label,
      excludeSemantics: true,
      child: MouseRegion(
        cursor: SystemMouseCursors.click,
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTap: onPressed,
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
            child: Text(label,
                style: TextStyle(
                    fontFamily: TelepathyText.fontFamily,
                    fontSize: 14,
                    fontWeight: FontWeight.w500,
                    color: color)),
          ),
        ),
      ),
    );
  }
}
