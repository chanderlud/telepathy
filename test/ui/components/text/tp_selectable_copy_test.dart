import 'dart:ui' as ui;

import 'package:flutter/semantics.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/ui.dart';

import '../../support.dart';

const String _text = 'Peer ID k51qzi5u…xjonzl';
const CustomSemanticsAction _copy = CustomSemanticsAction(label: 'Copy');

/// A semantic long press is never delivered on iOS, Windows and macOS, so
/// selectable text also offers Copy as a named action, which assistive
/// technology lists on every platform.
void main() {
  testWidgets('Copy is a named action that puts the text on the clipboard',
      (WidgetTester tester) async {
    final List<MethodCall> platform = <MethodCall>[];
    final List<Object?> accessibility = <Object?>[];
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        SystemChannels.platform, (MethodCall call) async {
      platform.add(call);
      return null;
    });
    tester.binding.defaultBinaryMessenger.setMockDecodedMessageHandler<Object?>(
        SystemChannels.accessibility, (Object? message) async {
      accessibility.add(message);
      return null;
    });
    addTearDown(() {
      tester.binding.defaultBinaryMessenger
          .setMockMethodCallHandler(SystemChannels.platform, null);
      tester.binding.defaultBinaryMessenger
          .setMockDecodedMessageHandler<Object?>(
              SystemChannels.accessibility, null);
    });
    await tester.pumpWidget(
        tpTestApp(home: const Center(child: TpSelectableText(_text))));

    final SemanticsNode node = tester.getSemantics(find.text(_text));
    final List<CustomSemanticsAction> listed = node
        .getSemanticsData()
        .customSemanticsActionIds!
        .map<CustomSemanticsAction>(
            (int id) => CustomSemanticsAction.getAction(id)!)
        .toList();
    expect(listed, contains(_copy),
        reason: 'assistive technology lists the action by its label');

    // The platform performs the action the way it reports it.
    tester.binding.performSemanticsAction(ui.SemanticsActionEvent(
      type: SemanticsAction.customAction,
      viewId: tester.view.viewId,
      nodeId: node.id,
      arguments: CustomSemanticsAction.getIdentifier(_copy),
    ));
    await tester.pump();

    final MethodCall copied =
        platform.singleWhere((MethodCall c) => c.method == 'Clipboard.setData');
    expect((copied.arguments as Map<Object?, Object?>)['text'], _text);
    expect(
        accessibility.where((Object? event) =>
            event is Map<Object?, Object?> &&
            event['type'] == 'announce' &&
            (event['data'] as Map<Object?, Object?>)['message'] == 'Copied'),
        hasLength(1),
        reason: 'the user hears that the text was copied');
  });
}
