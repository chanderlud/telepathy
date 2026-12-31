import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:telepathy/screens/terms/terms.dart';
import 'package:telepathy/core/formatting.dart';
import 'package:telepathy/screens/terms/legal_link.dart';
import 'package:telepathy/ui/ui.dart';

/// Both the manager and the app's launch update check live behind [start].
class TermsGate extends StatefulWidget {
  const TermsGate({
    super.key,
    required this.options,
    required this.start,
    this.startOffline = false,
  });

  final SharedPreferencesAsync options;
  final Future<Widget> Function(bool privacyChanged) start;
  final bool startOffline;

  @override
  State<TermsGate> createState() => _TermsGateState();
}

class _TermsGateState extends State<TermsGate> {
  late final Terms _terms = Terms(widget.options);
  bool _offline = false;
  TermsStatus? _status;
  Widget? _app;
  bool _saving = false;
  String? _error;

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  Future<void> _load() async {
    final status = await _terms.status();
    if (!mounted) return;
    setState(() {
      _status = status;
      _offline = widget.startOffline && _needsAgreement;
    });
    if (!_needsAgreement) await _start();
  }

  bool get _needsAgreement =>
      _status == TermsStatus.missing || _status == TermsStatus.changed;

  Future<void> _start() async {
    try {
      final app = await widget.start(_status == TermsStatus.privacyChanged);
      if (mounted) setState(() => _app = app);
    } catch (error, stack) {
      FlutterError.reportError(
          FlutterErrorDetails(exception: error, stack: stack));
      if (mounted) {
        setState(() => _error = kIsWeb
            ? 'Could not start Telepathy. Please reload the page.'
            : 'Could not start Telepathy. Please reopen the app.');
      }
    }
  }

  Future<void> _accept() async {
    if (_saving) return;
    setState(() {
      _saving = true;
      _error = null;
    });
    try {
      await _terms.accept();
    } catch (_) {
      if (!mounted) return;
      setState(() {
        _saving = false;
        _error =
            'Could not save your agreement. Check your device storage and try again.';
      });
      return;
    }
    if (!mounted) return;
    setState(() => _status = TermsStatus.current);
    await _start();
  }

  @override
  Widget build(BuildContext context) =>
      _app ?? TelepathyShell(home: Builder(builder: _buildStartup));

  Widget _buildStartup(BuildContext context) {
    final theme = context.tp;
    return ColoredBox(
      color: theme.colors.bgApp,
      child: SafeArea(
        child: Center(
          child: SingleChildScrollView(
            padding: EdgeInsets.all(theme.space.gutter),
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 540),
              child: _content(theme),
            ),
          ),
        ),
      ),
    );
  }

  Widget _content(TpThemeData theme) {
    if (_offline) {
      return Column(mainAxisSize: MainAxisSize.min, children: [
        Semantics(
            header: true,
            child: Text('Telepathy is offline', style: theme.type.heading)),
        SizedBox(height: theme.space.md),
        const Text('Review the terms before you connect to your contacts.',
            textAlign: TextAlign.center),
        SizedBox(height: theme.space.xl),
        TpButton(
            label: 'Go online',
            onPressed: () => setState(() => _offline = false)),
      ]);
    }
    if (_needsAgreement) {
      return _TermsPage(
        updated: _status == TermsStatus.changed,
        onAgree: _saving ? null : _accept,
        error: _error,
      );
    }
    if (_error != null) {
      return Semantics(liveRegion: true, child: Text(_error!));
    }
    return const TpSpinner(semanticLabel: 'Starting Telepathy');
  }
}

class _TermsPage extends StatelessWidget {
  const _TermsPage({required this.updated, required this.onAgree, this.error});

  final bool updated;
  final VoidCallback? onAgree;
  final String? error;

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    final space = theme.space;
    final content = Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Row(children: [
          Image.asset('web/icons/Icon-192.png',
              width: 48, height: 48, excludeFromSemantics: true),
          SizedBox(width: space.xl),
          Expanded(
              child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                Focus(
                  autofocus: true,
                  skipTraversal: true,
                  child: Semantics(
                    header: true,
                    namesRoute: true,
                    child: Text(
                      updated
                          ? 'Our terms have changed'
                          : 'Welcome to Telepathy',
                      style: theme.type.heading,
                    ),
                  ),
                ),
                SizedBox(height: space.xs),
                Text(
                    updated
                        ? 'Review the terms effective ${formatDate(DateTime.parse(Terms.version))} before going online.'
                        : 'Telepathy stays offline until you agree.',
                    style: theme.type.body
                        .copyWith(color: theme.colors.textMuted)),
              ])),
        ]),
        SizedBox(height: space.xxl),
        const _Point(TpIcons.latency,
            'Telepathy publishes your Peer ID and relay while it runs so contacts can find you.'),
        SizedBox(height: space.xl),
        const _Point(TpIcons.warning,
            'Discovery and relay services see your IP address. In installed apps, contacts and people in your Rooms may see it even before a call.'),
        SizedBox(height: space.xl),
        const _Point(
            TpIcons.download,
            kIsWeb
                ? 'Installed apps check GitHub for updates. This web app doesn’t.'
                : 'Installed apps check GitHub for updates on launch. You can turn this off in Settings.'),
        SizedBox(height: space.xl),
        const _Point(TpIcons.profile,
            'You must be at least 13. If you’re under 18, you need a parent’s or guardian’s permission.'),
        SizedBox(height: space.md),
        Wrap(
            spacing: space.xxl,
            children: const [LegalLink.terms, LegalLink.privacy]),
        SizedBox(height: space.md),
        ColoredBox(
            color: theme.colors.borderDefault,
            child: const SizedBox(height: 1)),
        SizedBox(height: space.xl),
        Text(
          'By selecting Agree and continue, you agree to the Terms of Service. The Privacy Policy explains how Telepathy uses your data.',
          style: theme.type.body.copyWith(color: theme.colors.textMuted),
        ),
        if (error != null) ...[
          SizedBox(height: space.md),
          Semantics(
              liveRegion: true,
              child: Text(error!,
                  style: theme.type.body
                      .copyWith(color: theme.colors.dangerText))),
        ],
        SizedBox(height: space.xl),
        TpButton(
            label: onAgree == null ? 'Saving…' : 'Agree and continue',
            expand: true,
            density: TpDensity.standard,
            onPressed: onAgree),
      ],
    );
    return MediaQuery.sizeOf(context).width < 520
        ? content
        : TpSurface(padding: EdgeInsets.all(space.xxl), child: content);
  }
}

class _Point extends StatelessWidget {
  const _Point(this.icon, this.text);

  final String icon;
  final String text;

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    return Row(crossAxisAlignment: CrossAxisAlignment.start, children: [
      TpIcon(icon, size: 20, color: theme.colors.accentText),
      SizedBox(width: theme.space.lg),
      Expanded(child: Text(text, style: theme.type.large)),
    ]);
  }
}
