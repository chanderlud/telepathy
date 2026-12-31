import 'dart:async';
import 'dart:core';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/updates/update_checker.dart';
import 'package:telepathy/core/updates/update_dialog.dart';
import 'package:telepathy/screens/terms/legal_link.dart';
import 'package:telepathy/ui/ui.dart';

class GeneralSettings extends StatefulWidget {
  final BoxConstraints constraints;

  const GeneralSettings({super.key, required this.constraints});

  @override
  GeneralSettingsState createState() => GeneralSettingsState();
}

class GeneralSettingsState extends State<GeneralSettings> {
  final TextEditingController _primaryColorInput = TextEditingController();
  String? _primaryColorError;
  late final InterfaceController _controller;
  bool _checkingForUpdates = false;

  @override
  void initState() {
    super.initState();
    _controller = context.read<InterfaceController>();
    // Without its leading zeros, a color with little opacity is refused.
    _primaryColorInput.text =
        '#${_controller.primaryColor.toRadixString(16).padLeft(8, '0')}';
  }

  @override
  void dispose() {
    _primaryColorInput.dispose();
    super.dispose();
  }

  Future<void> _checkForUpdates() async {
    setState(() {
      _checkingForUpdates = true;
    });

    final result = await UpdateChecker().check();
    if (!mounted) {
      return;
    }

    setState(() {
      _checkingForUpdates = false;
    });

    final version = result.availableVersion;
    if (version != null) {
      await showUpdateAvailableDialog(context, version);
      return;
    }

    TpToast.show(
      context,
      result.failed
          ? 'Could not check for updates. Please try again.'
          : 'Telepathy is up to date.',
      duration: const Duration(seconds: 4),
    );
  }

  @override
  Widget build(BuildContext context) {
    final preferencesController = context.watch<PreferencesController>();
    final space = context.tp.space;
    final width = widget.constraints.maxWidth < 650
        ? widget.constraints.maxWidth
        : (widget.constraints.maxWidth - space.gutter) / 2;

    return Center(
      child: Wrap(
        spacing: space.gutter,
        runSpacing: space.gutter,
        crossAxisAlignment: WrapCrossAlignment.center,
        children: [
          SizedBox(
              width: width,
              child: TpTextField(
                label: 'Primary Color',
                controller: _primaryColorInput,
                onChanged: (String value) {
                  // Three or six digits are an opaque color. Other lengths, such as
                  // a color that is half typed, would have no opacity.
                  final int? color = TpColorPicker.parseHex(value)?.toARGB32();

                  setState(() {
                    _primaryColorError =
                        color == null ? 'Invalid hex color' : null;
                  });
                  if (color != null) {
                    unawaited(_controller.setPrimaryColor(color));
                  }
                },
                errorText: _primaryColorError,
              )),
          SizedBox(
            width: width,
            child: TpButton(
              expand: true,
              label: 'Revert primary color to default',
              onPressed: () {
                unawaited(_controller
                    .setPrimaryColor(TpColors.defaultAccent.toARGB32()));
                setState(() {
                  // Setting the text does not call onChanged, which owns the
                  // error, so the error of an invalid entry is cleared here.
                  _primaryColorError = null;
                  _primaryColorInput.text = '#ff5538e5';
                });
              },
            ),
          ),
          if (UpdateChecker.supported) ...[
            SizedBox(
              width: width,
              child: Row(
                mainAxisAlignment: MainAxisAlignment.spaceBetween,
                children: [
                  Expanded(
                    child: Text(
                      'Check for updates on launch',
                      style: context.tp.type.label,
                    ),
                  ),
                  TpSwitch(
                    value: preferencesController.automaticUpdateChecks,
                    onChanged:
                        preferencesController.updateAutomaticUpdateChecks,
                    semanticLabel: 'Check for updates on launch',
                  ),
                ],
              ),
            ),
            SizedBox(
              width: width,
              child: TpButton(
                expand: true,
                label: _checkingForUpdates
                    ? 'Checking for updates...'
                    : 'Check for updates',
                onPressed: _checkingForUpdates ? null : _checkForUpdates,
              ),
            ),
          ],
          SizedBox(
            width: widget.constraints.maxWidth,
            child: const _LegalAndContact(),
          ),
        ],
      ),
    );
  }
}

class _LegalAndContact extends StatelessWidget {
  const _LegalAndContact();

  Future<void> _copyEmail(BuildContext context) async {
    try {
      await Clipboard.setData(ClipboardData(text: LegalLink.contact.label));
    } catch (_) {
      if (context.mounted) {
        TpToast.show(context, 'Could not copy email address',
            tone: TpToastTone.danger);
      }
      return;
    }
    if (context.mounted) TpToast.show(context, 'Email address copied');
  }

  @override
  Widget build(BuildContext context) {
    final theme = context.tp;
    final space = theme.space;
    const iconSize = 22.0;
    final showIcons = MediaQuery.textScalerOf(context).scale(1) <= 1.3;
    final divider = TpDivider(
      height: 1,
      indent: space.xl + (showIcons ? iconSize + space.lg : 0),
      endIndent: space.xl,
    );

    const copyLabel = 'Copy email address';

    Widget trailingIcon(String asset, Color? highlight) => SizedBox.square(
          dimension: TpDensity.minTouchTarget,
          child: Center(
            child: TpIcon(asset,
                size: 18, color: highlight ?? theme.colors.textHint),
          ),
        );

    Widget linkRow(LegalLink link, String icon, {bool contact = false}) {
      return link.withBuilder((highlight) => ConstrainedBox(
          constraints:
              BoxConstraints(minHeight: TpDensity.minTouchTarget + space.md),
          child: Padding(
            padding: EdgeInsetsDirectional.fromSTEB(
                space.xl, space.xs, contact ? space.md : space.xxs, space.xs),
            child: Row(children: [
              if (showIcons) ...[
                TpIcon(icon, size: iconSize, color: theme.colors.accentText),
                SizedBox(width: space.lg),
              ],
              Expanded(
                child: Wrap(
                  alignment: WrapAlignment.spaceBetween,
                  crossAxisAlignment: WrapCrossAlignment.center,
                  spacing: space.lg,
                  children: [
                    Text(contact ? 'Contact us' : link.label,
                        style: theme.type.subheading.copyWith(
                            color: highlight ?? theme.colors.textPrimary)),
                    if (contact)
                      Text(
                          showIcons
                              ? link.label
                              : link.label.replaceFirst('@', '@\u200b'),
                          semanticsLabel: link.label,
                          style: theme.type.body.copyWith(
                              color: highlight ?? theme.colors.textMuted)),
                  ],
                ),
              ),
              if (!contact) trailingIcon(TpIcons.externalLink, highlight),
            ]),
          )));
    }

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Semantics(
            header: true,
            child: Text('Legal & contact', style: theme.type.heading)),
        SizedBox(height: space.lg),
        TpSurface(
          child: Column(children: [
            linkRow(LegalLink.terms, TpIcons.file),
            divider,
            linkRow(LegalLink.privacy, TpIcons.shieldYes),
            divider,
            Row(children: [
              Expanded(
                  child:
                      linkRow(LegalLink.contact, TpIcons.mail, contact: true)),
              TpTooltip(
                message: copyLabel,
                excludeFromSemantics: true,
                child: TpPressable.builder(
                  tooltip: copyLabel,
                  showStateOverlay: false,
                  onPressed: () => _copyEmail(context),
                  builder: (context, states, _) => trailingIcon(TpIcons.copy,
                      LegalLink.highlightColor(theme.colors, states)),
                ),
              ),
              SizedBox(width: space.xxs),
            ]),
          ]),
        ),
      ],
    );
  }
}
