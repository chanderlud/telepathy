import 'dart:async';
import 'dart:io';
import 'dart:typed_data';

import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/types.dart';
import 'package:telepathy/core/testing/mock_backend.dart';
import 'package:telepathy/main.dart';
import 'package:telepathy/models/index.dart';

import 'support/fake_contact.dart';
import 'support/platform/ringtone_files.dart';

/// Records what the app hands over, in order.
class _Backend extends MockTelepathy {
  _Backend() : super(stateController: StateController());

  final List<String> calls = <String>[];

  /// Holds [setIdentity] open.
  final Completer<void> identity = Completer<void>();

  @override
  Future<void> setIdentity(
      {required List<int> key,
      required List<Contact> contacts,
      required List<String> blocked}) async {
    calls.add('identity ${key.first} '
        '${contacts.map((Contact contact) => contact.nickname()).join(', ')}, '
        'refusing ${blocked.join(', ')}');
    await identity.future;
  }

  @override
  Future<void> startManager() async => calls.add('start');

  @override
  void setRmsThreshold({required double decimal}) =>
      calls.add('sensitivity $decimal');

  @override
  void setInputVolume({required double decibel}) =>
      calls.add('input volume $decibel');

  @override
  void setOutputVolume({required double decibel}) =>
      calls.add('output volume $decibel');

  @override
  void setDenoise({required bool denoise}) => calls.add('denoise $denoise');

  @override
  void setPlayCustomRingtones({required bool play}) =>
      calls.add('custom ringtones $play');

  @override
  void setCustomRingtone({Uint8List? ringtone}) =>
      calls.add('ringtone ${ringtone?.join(' ')}');

  @override
  Future<void> setInputDevice({String? deviceId}) async =>
      calls.add('input device $deviceId');

  @override
  Future<void> setOutputDevice({String? deviceId}) async =>
      calls.add('output device $deviceId');

  @override
  void setEfficiencyMode({required bool enabled}) =>
      calls.add('efficiency $enabled');

  bool refusesModels = false;

  @override
  Future<void> setModel({Uint8List? model}) async {
    if (refusesModels) throw const DartError(message: 'invalid model');
    calls.add(
        'model ${model == null ? 'built in' : 'of ${model.length} bytes'}');
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('a start with a model the backend refuses shows the built-in one',
      () async {
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.withData(
            <String, Object>{'denoiseModel': 'Hogwash'});
    addTearDown(() => SharedPreferencesAsyncPlatform.instance = null);
    final SharedPreferencesAsync options = SharedPreferencesAsync();
    final AudioSettingsController audioSettings =
        AudioSettingsController(options: options);
    await audioSettings.init();
    final PreferencesController preferences =
        PreferencesController(options: options);
    await preferences.init();
    final _Backend backend = _Backend()
      ..refusesModels = true
      ..identity.complete();

    await startBackend(backend,
        profiles: _StoredProfiles(options),
        audioSettings: audioSettings,
        preferences: preferences);

    expect(audioSettings.denoiseModel, 'Vanilla');
    expect(audioSettings.denoiseModelRefused, isTrue);
    expect(await options.getString('denoiseModel'), 'Hogwash',
        reason: 'the next start tries it again');
  });

  test('a start hands the backend everything that was stored', () async {
    final Directory support = useScratchSupportDirectory();
    File('${support.path}/ringtone.sea').writeAsBytesSync(<int>[5, 8]);
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.withData(<String, Object>{
      'inputSensitivity': 12.5,
      'inputVolume': 4.0,
      'outputVolume': -6.0,
      'useDenoise': false,
      'denoiseModel': 'Hogwash',
      'inputDeviceId': 'usb-yeti',
      'outputDeviceId': 'jabra',
      'playCustomRingtones': false,
      'customRingtoneFile': '/home/zoe/Für Elise.wav',
      'efficiencyMode': true,
    });
    addTearDown(() => SharedPreferencesAsyncPlatform.instance = null);
    final SharedPreferencesAsync options = SharedPreferencesAsync();
    final AudioSettingsController audioSettings =
        AudioSettingsController(options: options);
    await audioSettings.init();
    final PreferencesController preferences =
        PreferencesController(options: options);
    await preferences.init();
    final ProfilesController profiles = _StoredProfiles(options);
    final _Backend backend = _Backend();

    final Future<void> started = startBackend(backend,
        profiles: profiles,
        audioSettings: audioSettings,
        preferences: preferences);
    await pumpEventQueue();
    expect(backend.calls,
        <String>['identity 7 Zoë Müller, Bashir, refusing peer-spam'],
        reason: 'the manager needs to know whom to admit before it starts');

    backend.identity.complete();
    await started;
    await pumpEventQueue();

    expect(backend.calls[1], 'start');
    expect(backend.calls.last, matches(r'^model of \d+ bytes$'));
    expect(audioSettings.denoiseModelRefused, isFalse);
    expect(
        backend.calls.sublist(2, backend.calls.length - 1),
        unorderedEquals(<String>[
          'sensitivity 12.5',
          'input volume 4.0',
          'output volume -6.0',
          'denoise false',
          'custom ringtones false',
          'ringtone 5 8',
          'input device usb-yeti',
          'output device jabra',
          'efficiency true',
        ]));
  });
}

/// Profiles as they are once loaded. Loading them takes the Rust core.
class _StoredProfiles extends ProfilesController {
  _StoredProfiles(SharedPreferencesAsync options)
      : super(storage: const FlutterSecureStorage(), options: options) {
    profiles = <String, Profile>{
      'home': Profile(
        id: 'home',
        nickname: 'Zoë at home',
        peerId: 'peer-home',
        keypair: List<int>.filled(ProfilesController.identityKeyLength, 7),
        contacts: <String, Contact>{
          'zoe': FakeContact(id: 'zoe', contactNickname: 'Zoë Müller'),
          'bashir': FakeContact(id: 'bashir', contactNickname: 'Bashir'),
        },
        rooms: <String, Room>{},
        blocked: <String, String?>{'peer-spam': 'Gewinnspiel'},
        memberVolumes: <String, double>{},
      ),
    };
  }

  @override
  String get activeProfile => 'home';
}
