import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart' hide Overlay;
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/screens/terms/terms.dart';
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/core/logging/frontend_errors.dart';
import 'package:telepathy/core/platform/io_shim.dart';
import 'package:telepathy/core/updates/update_checker.dart';
import 'package:telepathy/widgets/dialogs.dart';
import 'package:telepathy/core/updates/update_dialog.dart';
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

class _TelepathyAppState extends State<TelepathyApp>
    with WindowListener, WidgetsBindingObserver {
  /// How long the closing window waits for settings to be saved.
  static const Duration _maxSaveTime = Duration(seconds: 3);

  bool _isClosing = false;
  late final ChatStateController _chat;
  late bool _chatActive;
  late final StateController _calls;
  final PageController _homeTabs = PageController();

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _chat = context.read<ChatStateController>();
    _chatActive = _chat.active;
    _chat.addListener(_remindOfWaitingFiles);
    _calls = context.read<StateController>();
    _calls.mobileCall.onShowCall = _showCall;
    if (isDesktopPlatform) {
      windowManager.addListener(this);
      unawaited(_initWindow());
    }
    WidgetsBinding.instance.addPostFrameCallback((_) async {
      await _warnIfProfilesAreSessionOnly();
      if (mounted && widget.privacyChanged) await _showPrivacyNotice();
      await _warnAboutNetworkSettings();
      _warnAboutSoundsLeftOut();
      await _checkForUpdates();
    });
  }

  void _showCall() {
    final navigator = navigatorKey.currentState;
    if (_calls.callLifecycle != CallLifecycle.active || navigator == null) {
      return;
    }
    FocusManager.instance.primaryFocus?.unfocus();
    if (_homeTabs.hasClients) _homeTabs.jumpToPage(0);
    bool guarded = false;
    navigator.popUntil((route) {
      guarded = route.popDisposition == RoutePopDisposition.doNotPop;
      return route.isFirst || guarded;
    });
    if (guarded) unawaited(navigator.maybePop());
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
    final bool defaultDiscovery = network.networkSettings.pkarrRelay == null;
    String dnsRemoved = 'Telepathy no longer uses your custom DNS server. It '
        'already looks up contacts through '
        '${defaultDiscovery ? "n0's default Pkarr relay" : 'your Pkarr relay'} '
        'instead, so contacts that only your DNS server knew may be offline.';
    // The part about skipped servers names the settings page itself.
    if (defaultDiscovery && !network.skippedServers) {
      dnsRemoved +=
          ' You can enter a Pkarr relay of your own in Settings → Networking.';
    }

    final review = await showTpDialog<bool>(
      context: navigator.context,
      builder: (context) => TpDialog(
        title: const Text('Network Settings Changed'),
        content: Text([
          if (network.customDnsRemoved) dnsRemoved,
          if (network.skippedServers)
            'Telepathy skipped saved server addresses that need HTTPS. '
                "It already uses n0's default servers where no valid address "
                'remains, so contacts on your own servers may be offline. '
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

  /// Tells the user about a stored ringtone or noise suppression model that the
  /// start could not use.
  void _warnAboutSoundsLeftOut() {
    if (!mounted) return;
    final navigator = navigatorKey.currentState;
    if (navigator == null || !navigator.mounted) return;

    final preferences = context.read<PreferencesController>();
    if (preferences.customRingtoneLost) {
      showErrorDialog(
        navigator.context,
        'Custom Ringtone Removed',
        'Telepathy could no longer read your custom ringtone. '
            'You can choose it again in the audio settings.',
      );
    } else if (preferences.customRingtoneUnread) {
      showErrorDialog(
        navigator.context,
        'Custom Ringtone Unavailable',
        'Telepathy could not read your custom ringtone, so your contacts hear '
            'the default one. The next start tries again. You can also choose '
            'it again in the audio settings.',
      );
    }
    if (context.read<AudioSettingsController>().denoiseModelRefused) {
      showErrorDialog(
        navigator.context,
        'Noise Suppression Model Unavailable',
        'Telepathy could not use the noise suppression model you chose, so '
            'the built-in one is in use. The next start tries again.',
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

  /// A phone can end the app without another word once it is not in front. The
  /// desktop stores write one file, which two writes at once can damage, and a
  /// closing window waits for them.
  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (tpIsDesktop(defaultTargetPlatform)) return;
    if (state == AppLifecycleState.resumed) {
      _dialOfflineContacts();
      return;
    }
    context.read<ProfilesController>().saveNow();
    context.read<AudioSettingsController>().saveNow();
    context.read<NetworkSettingsController>().saveNow();
    context.read<PreferencesController>().saveNow();
    context.read<InterfaceController>().saveNow();
  }

  /// A phone cuts the network of an app that is not in front, which ends its
  /// sessions, and nothing else dials them again. Contacts that were offline
  /// before are tried too.
  void _dialOfflineContacts() {
    final Telepathy telepathy = context.read<Telepathy>();
    final StateController state = context.read<StateController>();
    for (final Contact contact
        in context.read<ProfilesController>().contacts.values) {
      if (state.sessionStatus(contact) is! SessionStatus_Inactive) continue;
      unawaited(telepathy.startSession(contact: contact).catchError(
          (Object error) =>
              DebugConsole.warn('session not dialed: ${errorText(error)}')));
    }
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
    WidgetsBinding.instance.removeObserver(this);
    _chat.removeListener(_remindOfWaitingFiles);
    _calls.mobileCall.onShowCall = null;
    _homeTabs.dispose();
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
      final List<Future<void> Function()> settings = <Future<void> Function()>[
        context.read<ProfilesController>().settled,
        context.read<AudioSettingsController>().settled,
        context.read<NetworkSettingsController>().settled,
        context.read<PreferencesController>().settled,
        context.read<InterfaceController>().settled,
      ];
      await context.read<Telepathy>().shutdown();
      // Changes that wait for the disk end with the process. A disk that hangs
      // must not keep the window open.
      await Future.wait(<Future<void>>[
        for (final Future<void> Function() settled in settings) settled(),
      ]).timeout(_maxSaveTime, onTimeout: () => const <void>[]);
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
      home: HomePage(tabController: _homeTabs),
    );
  }
}
