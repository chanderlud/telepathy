import 'dart:async';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/rust/flutter.dart';
import 'package:telepathy/core/utils/asset_loader.dart';

import '../../support/scripted_backend.dart';

class _ModelTelepathy implements Telepathy {
  /// The models handed to the backend, where null is the built-in one.
  final List<Uint8List?> models = <Uint8List?>[];

  @override
  Future<void> setModel({Uint8List? model}) async => models.add(model);

  @override
  Object? noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late List<String> loaded;

  setUp(() {
    loaded = <String>[];
    stubRootBundle((String key) async {
      loaded.add(key);
      return ByteData.sublistView(Uint8List.fromList(<int>[7, 8, 9]));
    });
  });

  test('sounds and other assets are read from their folders', () async {
    expect(await readSeaBytes('connected'), <int>[7, 8, 9]);
    expect(await readAssetBytes('models/Hogwash.rnn'), <int>[7, 8, 9]);
    expect(loaded,
        <String>['assets/sounds/connected.sea', 'assets/models/Hogwash.rnn']);
  });

  test('Vanilla and no choice select the built-in model without an asset',
      () async {
    final _ModelTelepathy telepathy = _ModelTelepathy();

    await updateDenoiseModel(null, telepathy);
    await updateDenoiseModel('Vanilla', telepathy);

    expect(telepathy.models, <Uint8List?>[null, null]);
    expect(loaded, isEmpty);
  });

  test('another model is read from its asset and handed to the backend',
      () async {
    final _ModelTelepathy telepathy = _ModelTelepathy();

    await updateDenoiseModel('Hogwash', telepathy);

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

    final Future<void> slow = updateDenoiseModel('Hogwash', telepathy);
    await updateDenoiseModel('Vanilla', telepathy);
    disk.complete();
    await slow;

    expect(telepathy.models, <Uint8List?>[null]);
  });
}
