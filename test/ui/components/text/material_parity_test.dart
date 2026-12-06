// Layout parity between the Material text widgets and their Telepathy
// replacements. This is the one test in test/ui/components that imports
// Material: it renders the old TextInput, chat TextField, DropDown, and
// SelectableText next to TpTextField, TpSelect, and TpSelectableText with the
// same parameters and compares only rendered geometry, so that migrating a
// call site cannot shift the surrounding layout. Delete it together with
// the Material widgets once every call site has moved.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/components/tp_select.dart';
import 'package:telepathy/ui/components/tp_selectable_text.dart';
import 'package:telepathy/ui/components/tp_text_field.dart';
import 'package:telepathy/widgets/common/dropdown.dart';
import 'package:telepathy/widgets/common/text_input.dart';

import '../../../support/app_shell_harness.dart';
import '../../../widgets/home/support/layout_harness.dart';

/// Geometry of one field, relative to its own top-left corner.
class _FieldGeometry {
  _FieldGeometry({
    required this.size,
    required this.editable,
    required this.baseline,
  });

  final Size size;
  final Rect? editable;
  final double? baseline;

  @override
  String toString() => 'size=$size editable=$editable baseline=$baseline';
}

Rect _globalRect(RenderBox box) {
  final Matrix4 transform = box.getTransformTo(null);
  return Rect.fromPoints(
    MatrixUtils.transformPoint(transform, Offset.zero),
    MatrixUtils.transformPoint(transform, box.size.bottomRight(Offset.zero)),
  );
}

double _baselineOf(RenderBox box) {
  // Reading a baseline outside layout trips a debug assertion meant for
  // layout-time callers; the value itself is final once layout is done.
  RenderObject.debugCheckingIntrinsics = true;
  try {
    return box.getDistanceToBaseline(TextBaseline.alphabetic)!;
  } finally {
    RenderObject.debugCheckingIntrinsics = false;
  }
}

_FieldGeometry _measure(WidgetTester tester, Finder root) {
  final Rect origin = tester.getRect(root);
  final Iterable<RenderEditable> editables = tester.allRenderObjects
      .whereType<RenderEditable>()
      .where((RenderEditable e) => origin
          .contains(e.localToGlobal(Offset.zero) + const Offset(0.01, 0.01)));
  if (editables.isEmpty) {
    return _FieldGeometry(size: origin.size, editable: null, baseline: null);
  }
  final RenderEditable editable = editables.first;
  final Rect rect = _globalRect(editable).shift(-origin.topLeft);
  return _FieldGeometry(
    size: origin.size,
    editable: rect,
    baseline: rect.top + _baselineOf(editable),
  );
}

/// The rect of the text [label] inside [root], relative to [root].
///
/// Uses the first match: DropdownMenu also lays out a hidden copy of its
/// label to measure its width.
Rect _textRect(WidgetTester tester, Finder root, String label) {
  final Rect origin = tester.getRect(root);
  final RenderBox box = tester.renderObject<RenderBox>(
      find.descendant(of: root, matching: find.text(label)).first);
  return _globalRect(box).shift(-origin.topLeft);
}

/// Distance from [root]'s top to the baseline of the text [label].
double _textBaseline(WidgetTester tester, Finder root, String label) {
  final Rect origin = tester.getRect(root);
  final RenderBox box = tester.renderObject<RenderBox>(
      find.descendant(of: root, matching: find.text(label)).last);
  return box.localToGlobal(Offset.zero).dy - origin.top + _baselineOf(box);
}

void _expectRect(Rect actual, Rect expected, {double tolerance = 0.01}) {
  expect(actual.left, moreOrLessEquals(expected.left, epsilon: tolerance),
      reason: 'left of $actual vs $expected');
  expect(actual.top, moreOrLessEquals(expected.top, epsilon: tolerance),
      reason: 'top of $actual vs $expected');
  expect(actual.width, moreOrLessEquals(expected.width, epsilon: tolerance),
      reason: 'width of $actual vs $expected');
  expect(actual.height, moreOrLessEquals(expected.height, epsilon: tolerance),
      reason: 'height of $actual vs $expected');
}

void _expectSameField(_FieldGeometry actual, _FieldGeometry expected) {
  expect(actual.size, expected.size, reason: 'field size');
  _expectRect(actual.editable!, expected.editable!);
  expect(actual.baseline, moreOrLessEquals(expected.baseline!, epsilon: 0.01),
      reason: 'text baseline');
}

Future<void> _pumpPair(
    WidgetTester tester, Widget material, Widget telepathy) async {
  await pumpInShell(
    tester,
    Material(
      color: const Color(0xFF222425),
      child: Align(
        alignment: Alignment.topLeft,
        child: Padding(
          padding: const EdgeInsets.all(40),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: <Widget>[
              KeyedSubtree(key: const Key('material'), child: material),
              const SizedBox(height: 40),
              KeyedSubtree(key: const Key('telepathy'), child: telepathy),
            ],
          ),
        ),
      ),
    ),
    size: const Size(900, 700),
  );
  await tester.pumpAndSettle();
}

final Finder _material = find.byKey(const Key('material'));
final Finder _telepathy = find.byKey(const Key('telepathy'));

/// Linux has compact (desktop) density; Android, the test default, has
/// standard density. Every comparison runs on both.
const TargetPlatformVariant _platforms = TargetPlatformVariant(
    <TargetPlatform>{TargetPlatform.linux, TargetPlatform.android});

void main() {
  setUpAll(Harness.loadAppFont);

  testWidgets('empty outlined field matches TextInput', (tester) async {
    await _pumpPair(
      tester,
      SizedBox(
          width: 300,
          child: TextInput(
              labelText: 'Nickname', controller: TextEditingController())),
      const SizedBox(width: 300, child: TpTextField(label: 'Nickname')),
    );
    _expectSameField(_measure(tester, _telepathy), _measure(tester, _material));
    _expectRect(_textRect(tester, _telepathy, 'Nickname'),
        _textRect(tester, _material, 'Nickname'));
  }, variant: _platforms);

  testWidgets('filled field floats the label to the same spot', (tester) async {
    await _pumpPair(
      tester,
      SizedBox(
          width: 300,
          child: TextInput(
              labelText: 'Peer ID',
              controller: TextEditingController(text: 'Zoë 🦊 García'))),
      SizedBox(
          width: 300,
          child: TpTextField(
              label: 'Peer ID',
              controller: TextEditingController(text: 'Zoë 🦊 García'))),
    );
    _expectSameField(_measure(tester, _telepathy), _measure(tester, _material));
    _expectRect(_textRect(tester, _telepathy, 'Peer ID'),
        _textRect(tester, _material, 'Peer ID'),
        tolerance: 0.05);
  }, variant: _platforms);

  testWidgets('error text sits where InputDecorator put it', (tester) async {
    const String error = 'Port must be between 1 and 65535';
    await _pumpPair(
      tester,
      SizedBox(
          width: 300,
          child: TextInput(
              labelText: 'Listen Port',
              controller: TextEditingController(text: '70000'),
              errorText: error)),
      SizedBox(
          width: 300,
          child: TpTextField(
              label: 'Listen Port',
              controller: TextEditingController(text: '70000'),
              errorText: error)),
    );
    _expectSameField(_measure(tester, _telepathy), _measure(tester, _material));
    _expectRect(_textRect(tester, _telepathy, error),
        _textRect(tester, _material, error));
  }, variant: _platforms);

  testWidgets('four-line field keeps its height', (tester) async {
    const String relays =
        'https://relay-eu.telepathy.chat\nhttps://relay-us.telepathy.chat';
    await _pumpPair(
      tester,
      SizedBox(
          width: 400,
          child: TextInput(
              labelText: 'Relay URLs',
              maxLines: 4,
              controller: TextEditingController(text: relays))),
      SizedBox(
          width: 400,
          child: TpTextField(
              label: 'Relay URLs',
              maxLines: 4,
              controller: TextEditingController(text: relays))),
    );
    _expectSameField(_measure(tester, _telepathy), _measure(tester, _material));
  }, variant: _platforms);

  testWidgets('hint sits on the text baseline once focused', (tester) async {
    final FocusNode materialFocus = FocusNode();
    final FocusNode telepathyFocus = FocusNode();
    addTearDown(materialFocus.dispose);
    addTearDown(telepathyFocus.dispose);
    await _pumpPair(
      tester,
      SizedBox(
          width: 300,
          child: TextInput(
              labelText: 'Peer ID',
              hintText: 'string encoded peer ID',
              focusNode: materialFocus,
              controller: TextEditingController())),
      SizedBox(
          width: 300,
          child: TpTextField(
              label: 'Peer ID',
              hint: 'string encoded peer ID',
              focusNode: telepathyFocus)),
    );
    materialFocus.requestFocus();
    await tester.pumpAndSettle();
    final double materialHint =
        _textBaseline(tester, _material, 'string encoded peer ID');
    telepathyFocus.requestFocus();
    await tester.pumpAndSettle();
    expect(_textBaseline(tester, _telepathy, 'string encoded peer ID'),
        moreOrLessEquals(materialHint, epsilon: 0.01));
    expect(_textRect(tester, _telepathy, 'string encoded peer ID').left,
        _textRect(tester, _material, 'string encoded peer ID').left);
  }, variant: _platforms);

  testWidgets('bare field matches the borderless chat TextField',
      (tester) async {
    Widget composer(Widget field) => Container(
          width: 320,
          height: 50,
          padding: const EdgeInsets.symmetric(horizontal: 4),
          child: Row(children: <Widget>[
            Flexible(fit: FlexFit.loose, child: field),
          ]),
        );
    await _pumpPair(
      tester,
      composer(TextField(
        controller: TextEditingController(text: 'see you at 9 🙂'),
        decoration: const InputDecoration(
          labelText: 'Message',
          floatingLabelBehavior: FloatingLabelBehavior.never,
          border: OutlineInputBorder(borderSide: BorderSide.none),
          contentPadding: EdgeInsets.symmetric(horizontal: 2),
        ),
      )),
      composer(TpTextField.bare(
        hint: 'Message',
        controller: TextEditingController(text: 'see you at 9 🙂'),
      )),
    );
    _expectSameField(_measure(tester, _telepathy), _measure(tester, _material));
  }, variant: _platforms);

  testWidgets('select trigger matches DropdownMenu at a fixed width',
      (tester) async {
    await _pumpPair(
      tester,
      DropDown<String>(
        label: 'Input Device',
        width: 240,
        items: const <(String, String)>[
          ('default', 'Default'),
          ('usb', 'Blue Yeti USB Microphone'),
        ],
        initialSelection: 'usb',
        onSelected: (_) {},
      ),
      TpSelect<String>(
        label: 'Input Device',
        width: 240,
        items: const <TpSelectItem<String>>[
          TpSelectItem(value: 'default', label: 'Default'),
          TpSelectItem(value: 'usb', label: 'Blue Yeti USB Microphone'),
        ],
        value: 'usb',
        onSelected: (_) {},
      ),
    );
    final _FieldGeometry material = _measure(tester, _material);
    expect(tester.getSize(_telepathy), material.size);
    final double valueBaseline =
        _textBaseline(tester, _telepathy, 'Blue Yeti USB Microphone');
    expect(valueBaseline, moreOrLessEquals(material.baseline!, epsilon: 0.01));
    expect(_textRect(tester, _telepathy, 'Blue Yeti USB Microphone').left,
        material.editable!.left);
    _expectRect(_textRect(tester, _telepathy, 'Input Device'),
        _textRect(tester, _material, 'Input Device'),
        tolerance: 0.05);
  }, variant: _platforms);

  testWidgets('select without a width sizes to its longest item',
      (tester) async {
    await _pumpPair(
      tester,
      DropDown<String>(
        label: 'Framerate (FPS)',
        items: const <(String, String)>[
          ('30', '30'),
          ('60', '60'),
          ('144', '144'),
        ],
        initialSelection: '60',
        onSelected: (_) {},
      ),
      TpSelect<String>(
        label: 'Framerate (FPS)',
        items: const <TpSelectItem<String>>[
          TpSelectItem(value: '30', label: '30'),
          TpSelectItem(value: '60', label: '60'),
          TpSelectItem(value: '144', label: '144'),
        ],
        value: '60',
        onSelected: (_) {},
      ),
    );
    expect(tester.getSize(_telepathy), tester.getSize(_material));
  }, variant: _platforms);

  testWidgets('selectable text keeps the size of SelectableText',
      (tester) async {
    const String message = 'Ünïcødé 🚀 and a long line that wraps around';
    await _pumpPair(
      tester,
      const SizedBox(width: 160, child: SelectableText(message)),
      const SizedBox(width: 160, child: TpSelectableText(message)),
    );
    final RenderBox material = tester.renderObject<RenderBox>(
        find.descendant(of: _material, matching: find.byType(SelectableText)));
    final RenderBox telepathy = tester.renderObject<RenderBox>(find.descendant(
        of: _telepathy, matching: find.byType(TpSelectableText)));
    expect(telepathy.size, material.size);
  }, variant: _platforms);
}
