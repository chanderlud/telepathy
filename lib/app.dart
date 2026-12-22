import 'dart:async';

import 'package:flutter/widgets.dart' hide Overlay;
import 'package:provider/provider.dart';
import 'package:telepathy/core/utils/index.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/screens/home/home_page.dart';

import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/ui/shell/telepathy_shell.dart';
import 'package:window_manager/window_manager.dart';

final GlobalKey<NavigatorState> navigatorKey = GlobalKey<NavigatorState>();

/// The main app
class TelepathyApp extends StatefulWidget {
  const TelepathyApp({super.key});

  @override
  State<StatefulWidget> createState() => _TelepathyAppState();
}

class _TelepathyAppState extends State<TelepathyApp> with WindowListener {
  bool _isClosing = false;

  @override
  void initState() {
    super.initState();
    if (isDesktopPlatform) {
      windowManager.addListener(this);
      unawaited(_initWindow());
    }
    WidgetsBinding.instance.addPostFrameCallback((_) async {
      await _warnIfProfilesAreSessionOnly();
      _warnIfCustomRingtoneWasLost();
      await _checkForUpdates();
    });
  }

  Future<void> _warnIfProfilesAreSessionOnly() async {
    if (!context.read<ProfilesController>().isSessionOnly) {
      return;
    }

    final navigator = navigatorKey.currentState;
    if (navigator?.mounted == true) {
      await showSessionOnlyProfilesDialog(navigator!.context);
    }
  }

  void _warnIfCustomRingtoneWasLost() {
    if (!mounted || !context.read<PreferencesController>().customRingtoneLost) {
      return;
    }

    final navigator = navigatorKey.currentState;
    if (navigator?.mounted == true) {
      showErrorDialog(
        navigator!.context,
        'Custom Ringtone Removed',
        'Telepathy could no longer read your custom ringtone. '
            'You can choose it again in the audio settings.',
      );
    }
  }

  Future<void> _checkForUpdates() async {
    if (!mounted ||
        !UpdateChecker.supported ||
        !context.read<PreferencesController>().automaticUpdateChecks) {
      return;
    }

    final version = (await UpdateChecker().check()).availableVersion;
    final navigator = navigatorKey.currentState;
    if (version != null && navigator?.mounted == true) {
      await showUpdateAvailableDialog(navigator!.context, version);
    }
  }

  Future<void> _initWindow() async {
    await windowManager.setPreventClose(true);
  }

  @override
  void dispose() {
    if (isDesktopPlatform) {
      windowManager.removeListener(this);
    }
    super.dispose();
  }

  @override
  void onWindowClose() async {
    // second click (or more): force close, ignore whatever shutdown is doing
    if (!_isClosing) {
      _isClosing = true;
      await context.read<Telepathy>().shutdown();
    }

    await windowManager.setPreventClose(false);
    await windowManager.close();
  }

  @override
  void onWindowMinimize() {
    context.read<Telepathy>().pauseStatistics();
  }

  @override
  void onWindowMaximize() {
    context.read<Telepathy>().resumeStatistics();
  }

  @override
  void onWindowRestore() {
    context.read<Telepathy>().resumeStatistics();
  }

  @override
  Widget build(BuildContext context) {
    final interfaceController = context.watch<InterfaceController>();

    return TelepathyShell(
      navigatorKey: navigatorKey,
      accent: Color(interfaceController.primaryColor),
      home: const HomePage(),
    );
  }
}
