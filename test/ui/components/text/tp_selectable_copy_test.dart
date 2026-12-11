import 'dart:ui' as ui;

import 'package:flutter/semantics.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/ui.dart';

import '../../support.dart';

const String _text = 'Peer ID k51qzi5u…xjonzl';
const CustomSemanticsAction _copy = CustomSemanticsAction(label: 'Copy');

/// Assistive technology can copy selectable text without a long press. iOS
/// and Android list the Copy action; every platform delivers activate.
void main() {
  late List<MethodCall> platform;
  late List<Object?> accessibility;

  setUp(() {
    platform = <MethodCall>[];
    accessibility = <Object?>[];
    TestWidgetsFlutterBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(SystemChannels.platform,
            (MethodCall call) async {
      platform.add(call);
      return null;
    });
    TestWidgetsFlutterBinding.instance.defaultBinaryMessenger
        .setMockDecodedMessageHandler<Object?>(SystemChannels.accessibility,
            (Object? message) async {
      accessibility.add(message);
      return null;
    });
  });

  tearDown(() {
    TestWidgetsFlutterBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(SystemChannels.platform, null);
    TestWidgetsFlutterBinding.instance.defaultBinaryMessenger
        .setMockDecodedMessageHandler<Object?>(
            SystemChannels.accessibility, null);
  });

  /// The row's semantics node, reached through its text.
  SemanticsNode row(WidgetTester tester) =>
      tester.getSemantics(find.text(_text));

  List<CustomSemanticsAction> listed(WidgetTester tester) => row(tester)
      .getSemanticsData()
      .customSemanticsActionIds!
      .map<CustomSemanticsAction>(
          (int id) => CustomSemanticsAction.getAction(id)!)
      .toList();

  /// The platform performs [action] on the row the way it reports it.
  void perform(WidgetTester tester, SemanticsAction action, {Object? args}) {
    tester.binding.performSemanticsAction(ui.SemanticsActionEvent(
      type: action,
      viewId: tester.view.viewId,
      nodeId: row(tester).id,
      arguments: args,
    ));
  }

  Future<void> pump(WidgetTester tester) => tester.pumpWidget(
      tpTestApp(home: const Center(child: TpSelectableText(_text))));

  Iterable<Object?> announcements(String message) =>
      accessibility.where((Object? event) =>
          event is Map<Object?, Object?> &&
          event['type'] == 'announce' &&
          (event['data'] as Map<Object?, Object?>)['message'] == message);

  testWidgets('Copy is a named action that copies the text and says so',
      (WidgetTester tester) async {
    await pump(tester);
    expect(listed(tester), contains(_copy));

    perform(tester, SemanticsAction.customAction,
        args: CustomSemanticsAction.getIdentifier(_copy));
    await tester.pump();

    expect(_copiedText(platform), _text);
    expect(announcements('Copied'), hasLength(1));
  });

  testWidgets('activating the row copies, which every platform delivers',
      (WidgetTester tester) async {
    await pump(tester);
    expect(
        row(tester).getSemanticsData().hasAction(SemanticsAction.tap), isTrue);

    perform(tester, SemanticsAction.tap);
    await tester.pump();

    expect(_copiedText(platform), _text);
  });

  testWidgets('the long-press hint reads as the rest of a sentence',
      (WidgetTester tester) async {
    await pump(tester);

    expect(
        listed(tester),
        contains(const CustomSemanticsAction.overridingAction(
          hint: 'select the text and show Copy',
          action: SemanticsAction.longPress,
        )));
  });

  testWidgets('a clipboard that refuses leaves no error and says so',
      (WidgetTester tester) async {
    TestWidgetsFlutterBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(SystemChannels.platform,
            (MethodCall call) async {
      platform.add(call);
      if (call.method == 'Clipboard.setData') {
        throw PlatformException(code: 'clipboard-busy');
      }
      return null;
    });
    await pump(tester);

    perform(tester, SemanticsAction.customAction,
        args: CustomSemanticsAction.getIdentifier(_copy));
    await tester.pump();

    expect(tester.takeException(), isNull,
        reason: 'the failure stays inside the design system');
    expect(announcements('Copy failed'), hasLength(1));
  });
}

String? _copiedText(List<MethodCall> calls) {
  for (final MethodCall call in calls) {
    if (call.method == 'Clipboard.setData') {
      return (call.arguments as Map<Object?, Object?>)['text'] as String?;
    }
  }
  return null;
}
