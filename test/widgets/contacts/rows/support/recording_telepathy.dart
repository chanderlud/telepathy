import 'dart:async';

import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/types.dart';

import '../../../home/support/layout_harness.dart';

/// Records the backend calls the contact and room dialogs make. Everything
/// else falls through to the harness fake.
class RecordingTelepathy extends FakeTelepathy {
  final List<String> stoppedSessions = <String>[];
  int outputVolumeUpdates = 0;

  /// The nickname and volume of each contact version the backend was given.
  final List<(String, double)> updated = <(String, double)>[];

  @override
  void updateContact({required Contact contact}) =>
      updated.add((contact.nickname(), contact.outputVolume()));

  @override
  Future<void> stopSession({required Contact contact}) async {
    stoppedSessions.add(contact.id());
  }

  @override
  void setContactOutputVolume({required Contact contact}) {
    outputVolumeUpdates += 1;
  }
}
