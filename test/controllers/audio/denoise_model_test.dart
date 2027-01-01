import 'dart:async';
import 'dart:typed_data';

import 'package:flutter/foundation.dart' show FlutterError;
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';
import 'package:telepathy/controllers/audio/audio_settings_controller.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/types.dart';

import '../../support/scripted_backend.dart';

class _ModelTelepathy implements Telepathy {
  /// The models handed to the backend, where null is the built-in one.
  final List<Uint8List?> models = <Uint8List?>[];

  /// Holds the backend while it takes over the next model, if set.
  Completer<void>? held;

  /// Whether the backend refuses every model.
  bool refusing = false;

  @override
  Future<void> setModel({Uint8List? model}) async {
    final Completer<void>? held = this.held;
    this.held = null;
    await held?.future;
    if (refusing) throw const DartError(message: 'invalid model');
    models.add(model);
  }

  @override
  Object? noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

/// Which noise suppression model the backend ends up with.
void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late List<String> loaded;
  late AudioSettingsController settings;

  setUp(() async {
    loaded = <String>[];
    stubRootBundle((String key) async {
      loaded.add(key);
      return ByteData.sublistView(Uint8List.fromList(<int>[7, 8, 9]));
    });
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
    addTearDown(() => SharedPreferencesAsyncPlatform.instance = null);
    settings = AudioSettingsController(options: SharedPreferencesAsync());
    await settings.init();
    addTearDown(settings.dispose);
  });

  test('Vanilla and no choice select the built-in model without an asset',
      () async {
    final _ModelTelepathy telepathy = _ModelTelepathy();

    settings.denoiseModel = null;
    await settings.restoreDenoiseModel(telepathy);
    await settings.selectDenoiseModel('Vanilla', telepathy);

    expect(telepathy.models, <Uint8List?>[null, null]);
    expect(loaded, isEmpty);
  });

  test('another model is read from its asset and handed to the backend',
      () async {
    final _ModelTelepathy telepathy = _ModelTelepathy();

    await settings.selectDenoiseModel('Hogwash', telepathy);

    expect(loaded, <String>['assets/models/Hogwash.rnn']);
    expect(telepathy.models.single, <int>[7, 8, 9]);
  });

  test('the model chosen last is used, however long an earlier one loads',
      () async {
    final Completer<void> disk = Completer<void>();
    stubRootBundle((String key) async {
      await disk.future;
      return ByteData.sublistView(Uint8List.fromList(<int>[7, 8, 9]));
    });
    final _ModelTelepathy telepathy = _ModelTelepathy();

    final Future<void> slow = settings.selectDenoiseModel('Hogwash', telepathy);
    await settings.selectDenoiseModel('Vanilla', telepathy);
    disk.complete();
    await slow;

    expect(telepathy.models, <Uint8List?>[null]);
  });

  test('the model chosen last is used, however long the backend takes one over',
      () async {
    final _ModelTelepathy telepathy = _ModelTelepathy();
    final Completer<void> parsing = telepathy.held = Completer<void>();

    final Future<void> first =
        settings.selectDenoiseModel('Hogwash', telepathy);
    await pumpEventQueue();
    final Future<void> second =
        settings.selectDenoiseModel('Vanilla', telepathy);
    await pumpEventQueue();
    parsing.complete();
    await Future.wait(<Future<void>>[first, second]);

    expect(telepathy.models, <Object?>[
      <int>[7, 8, 9],
      null,
    ]);
  });

  test('only a model that is still chosen reports a failure', () async {
    final Completer<void> disk = Completer<void>();
    stubRootBundle((String key) async {
      await disk.future;
      return null;
    });
    final _ModelTelepathy telepathy = _ModelTelepathy();

    final Future<void> dropped =
        settings.selectDenoiseModel('Hogwash', telepathy);
    await settings.selectDenoiseModel('Vanilla', telepathy);
    disk.complete();
    await dropped;
    expect(settings.denoiseModel, 'Vanilla');

    await expectLater(settings.selectDenoiseModel('Hogwash', telepathy),
        throwsA(isA<FlutterError>()));
    expect(telepathy.models, <Uint8List?>[null]);
  });

  test('a refused model makes room for the one in use, whichever that is',
      () async {
    final _ModelTelepathy telepathy = _ModelTelepathy();
    await settings.selectDenoiseModel('Hogwash', telepathy);
    telepathy.refusing = true;

    await expectLater(settings.selectDenoiseModel('Vanilla', telepathy),
        throwsA(isA<DartError>()));

    expect(settings.denoiseModel, 'Hogwash');
  });

  test('a failed choice makes room for a change that was still under way',
      () async {
    final _ModelTelepathy telepathy = _ModelTelepathy();
    await settings.selectDenoiseModel('Hogwash', telepathy);
    final Completer<void> parsing = telepathy.held = Completer<void>();
    final Future<void> earlier =
        settings.selectDenoiseModel('Vanilla', telepathy);
    await pumpEventQueue();
    stubRootBundle((String key) async => null);

    final Future<void> failing = expectLater(
        settings.selectDenoiseModel('Hogwash', telepathy),
        throwsA(isA<FlutterError>()));
    await pumpEventQueue();
    parsing.complete();
    await Future.wait(<Future<void>>[earlier, failing]);
    await settings.settled();

    expect(telepathy.models.last, isNull);
    expect(settings.denoiseModel, 'Vanilla');
    expect(await SharedPreferencesAsync().getString('denoiseModel'), 'Vanilla');
  });

  test('a failed choice leaves one alone that was made after it', () async {
    final _ModelTelepathy telepathy = _ModelTelepathy();
    final Completer<void> parsing = telepathy.held = Completer<void>();
    final Future<void> earlier =
        settings.selectDenoiseModel('Vanilla', telepathy);
    await pumpEventQueue();
    stubRootBundle((String key) async => key.contains('Hogwash')
        ? null
        : ByteData.sublistView(Uint8List.fromList(<int>[4, 2])));

    final Future<void> failing =
        settings.selectDenoiseModel('Hogwash', telepathy);
    await pumpEventQueue();
    final Future<void> later =
        settings.selectDenoiseModel('Somnolent', telepathy);
    await pumpEventQueue();
    parsing.complete();
    await Future.wait(<Future<void>>[earlier, failing, later]);
    await settings.settled();

    expect(telepathy.models.last, <int>[4, 2]);
    expect(settings.denoiseModel, 'Somnolent');
    expect(
        await SharedPreferencesAsync().getString('denoiseModel'), 'Somnolent');
  });

  test('a model that waits for its turn is dropped for a later choice',
      () async {
    final _ModelTelepathy telepathy = _ModelTelepathy();
    final Completer<void> parsing = telepathy.held = Completer<void>();

    final List<Future<void>> choices = <Future<void>>[
      settings.selectDenoiseModel('Vanilla', telepathy),
    ];
    await pumpEventQueue();
    choices.add(settings.selectDenoiseModel('Hogwash', telepathy));
    await pumpEventQueue();
    choices.add(settings.selectDenoiseModel('Vanilla', telepathy));
    await pumpEventQueue();
    parsing.complete();
    await Future.wait(choices);

    expect(telepathy.models, <Uint8List?>[null, null]);
  });
}
