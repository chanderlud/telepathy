import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart' hide Overlay;
import 'package:provider/provider.dart';
import 'package:telepathy/core/utils/index.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/screens/home/home_page.dart';

import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/ui/ui.dart';
import 'package:window_manager/window_manager.dart';

final GlobalKey<NavigatorState> navigatorKey = GlobalKey<NavigatorState>();

class TelepathyApp extends StatefulWidget {
  const TelepathyApp({super.key});

  @override
  State<StatefulWidget> createState() => _TelepathyAppState();
}

class _TelepathyAppState extends State<TelepathyApp>
    with WindowListener, WidgetsBindingObserver {
  /// How long the closing window waits for settings to be saved.
  static const Duration _maxSaveTime = Duration(seconds: 3);

  /// MainActivity runs a foreground service between "start" and "stop".
  static const MethodChannel _callService = MethodChannel('telepathy/call');

  bool _isClosing = false;
  late final ChatStateController _chat;
  late bool _chatActive;
  late final StateController _state;
  bool _callServiceRunning = false;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _chat = context.read<ChatStateController>();
    _chatActive = _chat.active;
    _chat.addListener(_remindOfWaitingFiles);
    _state = context.read<StateController>();
    _state.addListener(_keepLiveCallInBackground);
    if (isDesktopPlatform) {
      windowManager.addListener(this);
      unawaited(_initWindow());
    }
    WidgetsBinding.instance.addPostFrameCallback((_) async {
      await _warnIfProfilesAreSessionOnly();
      _warnAboutSoundsLeftOut();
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
      _dialLostSessions();
      return;
    }
    context.read<ProfilesController>().saveNow();
    context.read<AudioSettingsController>().saveNow();
    context.read<NetworkSettingsController>().saveNow();
    context.read<PreferencesController>().saveNow();
    context.read<InterfaceController>().saveNow();
  }

  /// A phone cuts the network of an app that is not in front, which ends its
  /// sessions, and nothing else dials them again.
  void _dialLostSessions() {
    final Telepathy telepathy = context.read<Telepathy>();
    for (final contact in context.read<ProfilesController>().contacts.values) {
      if (_state.sessionStatus(contact) is! SessionStatus_Inactive) continue;
      unawaited(telepathy.startSession(contact: contact).catchError(
          (Object error) =>
              DebugConsole.warn('session not dialed: ${errorText(error)}')));
    }
  }

  /// Android leaves a call its network and microphone behind another app only
  /// while a foreground service runs.
  void _keepLiveCallInBackground() {
    final bool live = _state.hasLiveCall;
    if (kIsWeb ||
        defaultTargetPlatform != TargetPlatform.android ||
        live == _callServiceRunning) {
      return;
    }
    _callServiceRunning = live;
    unawaited(_callService
        .invokeMethod<void>(live ? 'start' : 'stop')
        .catchError(
            (Object error) => DebugConsole.warn('call service: $error')));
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
    _state.removeListener(_keepLiveCallInBackground);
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
      home: const HomePage(),
    );
  }
}
