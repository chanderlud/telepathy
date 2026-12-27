import 'dart:async';
import 'dart:core';

import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/utils/index.dart';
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

  /// The ARGB value of a color written as six hex digits, which is opaque, or
  /// as eight. Null for anything else, such as a color that is half typed.
  static int? _parseColor(String text) {
    final String digits = text.trim().replaceFirst('#', '');
    if (!RegExp(r'^[0-9a-fA-F]+$').hasMatch(digits)) return null;
    return switch (digits.length) {
      6 => 0xFF000000 | int.parse(digits, radix: 16),
      8 => int.parse(digits, radix: 16),
      _ => null,
    };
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
    double width = widget.constraints.maxWidth < 650
        ? widget.constraints.maxWidth
        : (widget.constraints.maxWidth - 20) / 2;

    return Center(
      child: Wrap(
        spacing: 20,
        runSpacing: 20,
        crossAxisAlignment: WrapCrossAlignment.center,
        children: [
          SizedBox(
              width: width,
              child: TpTextField(
                label: 'Primary Color',
                controller: _primaryColorInput,
                onChanged: (String value) {
                  final int? color = _parseColor(value);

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
          TpButton(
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
            width: 200,
            height: 25,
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
            TpButton(
              label: _checkingForUpdates
                  ? 'Checking for updates...'
                  : 'Check for updates',
              onPressed: _checkingForUpdates ? null : _checkForUpdates,
              width: 200,
              height: 25,
            ),
          ],
        ],
      ),
    );
  }
}
