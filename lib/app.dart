import 'dart:async';

import 'package:flutter/widgets.dart' hide Overlay;
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/terms.dart';
import 'package:telepathy/core/utils/index.dart';
import 'package:telepathy/screens/home/home_page.dart';
import 'package:telepathy/screens/settings/view.dart';
import 'package:telepathy/screens/terms/privacy_notice.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:window_manager/window_manager.dart';

final GlobalKey<NavigatorState> navigatorKey = GlobalKey<NavigatorState>();

class TelepathyApp extends StatefulWidget {
  const TelepathyApp({super.key, this.privacyChanged = false});

  final bool privacyChanged;

  @override
  State<StatefulWidget> createState() => _TelepathyAppState();
}

class _TelepathyAppState extends State<TelepathyApp> with WindowListener {
  bool _isClosing = false;
  late final ChatStateController _chat;
  late bool _chatActive;

  @override
  void initState() {
    super.initState();
    _chat = context.read<ChatStateController>();
    _chatActive = _chat.active;
    _chat.addListener(_remindOfWaitingFiles);
    if (isDesktopPlatform) {
      windowManager.addListener(this);
      unawaited(_initWindow());
    }
    WidgetsBinding.instance.addPostFrameCallback((_) async {
      await _warnIfProfilesAreSessionOnly();
      if (mounted && widget.privacyChanged) await _showPrivacyNotice();
      await _warnAboutNetworkSettings();
      _warnIfCustomRingtoneWasLost();
      await _checkForUpdates();
    });
  }

  Future<void> _showPrivacyNotice() async {
    final navigator = navigatorKey.currentState;
    if (navigator == null) return;
    final terms = Terms(context.read<PreferencesController>().options);
    await showTpDialog<void>(
      context: navigator.context,
      builder: (context) => const PrivacyNotice(),
    );
    try {
      await terms.markPrivacySeen();
    } catch (error) {
      DebugConsole.warn('Could not save privacy notice status: $error');
    }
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

  Future<void> _warnAboutNetworkSettings() async {
    final navigator = navigatorKey.currentState;
    if (!mounted || navigator == null || !navigator.mounted) return;
    final network = context.read<NetworkSettingsController>();
    if (!network.customDnsRemoved && !network.skippedServers) return;

    final review = await showTpDialog<bool>(
      context: navigator.context,
      builder: (context) => TpDialog(
        title: const Text('Network Settings Changed'),
        content: Text([
          if (network.customDnsRemoved)
            'Telepathy no longer uses your custom DNS server. It now looks up contacts through a Pkarr relay.',
          if (network.skippedServers)
            'Telepathy skipped saved server addresses that need HTTPS. '
                'It uses the default servers where no valid address remains. '
                'In Settings → Networking, enter https:// addresses or turn off the custom servers.',
        ].join('\n\n')),
        actions: [
          TpButton(
            label: network.skippedServers ? 'Later' : 'OK',
            variant: network.skippedServers
                ? TpButtonVariant.ghost
                : TpButtonVariant.primary,
            onPressed: () => Navigator.of(context).pop(false),
          ),
          if (network.skippedServers)
            TpButton(
              label: 'Review Settings',
              onPressed: () => Navigator.of(context).pop(true),
            ),
        ],
      ),
    );
    await network.acknowledgeDnsRemoval();
    if (review == true && navigator.mounted) {
      await navigator
          .push(SettingsPage.route(initialSection: SettingsSection.networking));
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

  /// The end of a call clears the chat, and with it the way to save its files.
  void _remindOfWaitingFiles() {
    final bool ended = _chatActive && !_chat.active;
    _chatActive = _chat.active;
    final int waiting = _chat.waitingFiles.length;
    final BuildContext? context = navigatorKey.currentContext;
    if (!ended || waiting == 0 || context == null) return;

    TpToast.show(
      context,
      waiting == 1
          ? '1 file is waiting in Settings, under Received Files.'
          : '$waiting files are waiting in Settings, under Received Files.',
      duration: const Duration(seconds: 6),
    );
  }

  @override
  void dispose() {
    _chat.removeListener(_remindOfWaitingFiles);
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
