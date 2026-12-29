import 'dart:async';
import 'dart:core';

import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/utils/index.dart';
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
    _primaryColorInput.text = '#${_controller.primaryColor.toRadixString(16)}';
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
                  int? color =
                      int.tryParse(value.replaceAll('#', ''), radix: 16);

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
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                ColoredBox(
                  color: context.tp.colors.borderDefault,
                  child: const SizedBox(width: double.infinity, height: 1),
                ),
                SizedBox(height: space.xl),
                Semantics(
                    header: true,
                    child: Text('Terms, privacy and contact',
                        style: context.tp.type.subheading)),
                SizedBox(height: space.xs),
                Wrap(spacing: space.xxl, runSpacing: space.xs, children: const [
                  LegalLink.terms,
                  LegalLink.privacy,
                  LegalLink.contact,
                ]),
              ],
            ),
          ),
        ],
      ),
    );
  }
}
