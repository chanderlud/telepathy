// Layout parity between the Telepathy components and the Material widgets
// they replace. This is the only core component test that imports Material,
// and only to measure the old widgets; delete it together with the last
// Material dependency.
// ignore_for_file: deprecated_member_use
import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/core/theme/app_theme.dart';
import 'package:telepathy/ui/components/tp_button.dart';
import 'package:telepathy/ui/components/tp_icon_button.dart';
import 'package:telepathy/ui/components/tp_misc.dart';
import 'package:telepathy/ui/components/tp_slider.dart';
import 'package:telepathy/ui/components/tp_switch.dart';
import 'package:telepathy/ui/foundation/tp_density.dart';

Widget _box(double size) => SizedBox.square(dimension: size);

class _Case {
  const _Case(this.name, this.material, this.telepathy);

  final String name;
  final Widget material;
  final Widget telepathy;
}

final List<_Case> _cases = <_Case>[
  _Case('icon 24', IconButton(onPressed: () {}, icon: _box(24)),
      TpIconButton(onPressed: () {}, icon: _box(24))),
  _Case('icon 32', IconButton(onPressed: () {}, icon: _box(32)),
      TpIconButton(onPressed: () {}, icon: _box(32))),
  _Case('icon 26', IconButton(onPressed: () {}, icon: _box(26)),
      TpIconButton(onPressed: () {}, icon: _box(26))),
  for (final double size in <double>[24, 28, 30, 32])
    _Case(
      'icon ${size.round()} comfortable',
      IconButton(
          visualDensity: VisualDensity.comfortable,
          onPressed: () {},
          icon: _box(size)),
      TpIconButton(
          density: TpDensity.comfortable, onPressed: () {}, icon: _box(size)),
    ),
  _Case(
    'icon tight 32',
    IconButton(
        padding: EdgeInsets.zero,
        constraints: const BoxConstraints.tightFor(width: 32, height: 32),
        onPressed: () {},
        icon: _box(22)),
    TpIconButton(
        padding: EdgeInsets.zero,
        constraints: const BoxConstraints.tightFor(width: 32, height: 32),
        onPressed: () {},
        icon: _box(22)),
  ),
  _Case(
    'icon tight 24',
    IconButton(
        padding: EdgeInsets.zero,
        constraints: const BoxConstraints.tightFor(width: 24, height: 24),
        onPressed: () {},
        icon: _box(14)),
    TpIconButton(
        padding: EdgeInsets.zero,
        constraints: const BoxConstraints.tightFor(width: 24, height: 24),
        onPressed: () {},
        icon: _box(14)),
  ),
  _Case(
    'button label',
    ElevatedButton(onPressed: () {}, child: const Text('Save changes')),
    TpButton(label: 'Save changes', onPressed: () {}),
  ),
  _Case(
    'button fixed label box',
    ElevatedButton(
        onPressed: () {},
        child: const SizedBox(
            width: 100, height: 40, child: Center(child: Text('Save')))),
    TpButton(label: 'Save', width: 100, height: 40, onPressed: () {}),
  ),
  const _Case(
    'button disabled',
    ElevatedButton(onPressed: null, child: Text('Leave')),
    TpButton(label: 'Leave', onPressed: null),
  ),
  _Case(
    'ghost button',
    TextButton(onPressed: () {}, child: const Text('Later')),
    TpButton(label: 'Later', variant: TpButtonVariant.ghost, onPressed: () {}),
  ),
  _Case('switch', Switch(value: true, onChanged: (_) {}),
      TpSwitch(value: true, onChanged: (_) {})),
  _Case(
    'slider',
    SizedBox(width: 300, child: Slider(value: 0.5, onChanged: (_) {})),
    SizedBox(width: 300, child: TpSlider(value: 0.5, onChanged: (_) {})),
  ),
  const _Case('spinner', CircularProgressIndicator(), TpSpinner()),
  const _Case('divider', SizedBox(width: 100, child: Divider()),
      SizedBox(width: 100, child: TpDivider())),
  const _Case('avatar', CircleAvatar(maxRadius: 17, child: SizedBox()),
      TpAvatar(radius: 17, child: SizedBox())),
];

Future<Size> _measure(WidgetTester tester, Widget child) async {
  final GlobalKey key = GlobalKey();
  await tester.pumpWidget(MaterialApp(
    theme: ThemeData(
      colorScheme: const ColorScheme.dark(),
      textTheme: AppTheme.textTheme,
    ),
    home: Scaffold(
      // A column, like the call sites: unbounded height, loose width.
      body: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[KeyedSubtree(key: key, child: child)],
      ),
    ),
  ));
  return tester.getSize(find.byKey(key));
}

void main() {
  for (final TargetPlatform platform in <TargetPlatform>[
    TargetPlatform.linux,
    TargetPlatform.windows,
    TargetPlatform.android,
    TargetPlatform.iOS,
  ]) {
    for (final _Case c in _cases) {
      testWidgets('${c.name} matches Material on ${platform.name}',
          (WidgetTester tester) async {
        debugDefaultTargetPlatformOverride = platform;
        try {
          final Size material = await _measure(tester, c.material);
          final Size telepathy = await _measure(tester, c.telepathy);
          expect(telepathy, material);
        } finally {
          debugDefaultTargetPlatformOverride = null;
        }
      });
    }
  }
}
