import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:telepathy/ui/ui.dart';

void main() {
  const TpTypography type = TpTypography();

  final Map<String, (TextStyle, double, FontWeight)> roles =
      <String, (TextStyle, double, FontWeight)>{
    'heading': (type.heading, 20, FontWeight.w700),
    'subheading': (type.subheading, 16, FontWeight.w600),
    'strong': (type.strong, 14, FontWeight.w600),
    'base': (type.base, 14, FontWeight.w400),
    'small': (type.small, 12, FontWeight.w400),
  };

  roles.forEach((String name, (TextStyle, double, FontWeight) role) {
    test('$name keeps its size and weight', () {
      expect(role.$1.fontSize, role.$2);
      expect(role.$1.fontWeight, role.$3);
    });
  });

  test('every role inherits the bundled font from the base style', () {
    expect(type.base.fontFamily, 'Nunito');
    for (final TextStyle style in <TextStyle>[
      type.heading,
      type.subheading,
      type.strong,
      type.body,
      type.small,
      type.input,
      type.title,
      type.label,
      type.large,
      type.caption,
      type.hint,
      type.micro,
    ]) {
      expect(style.inherit, isTrue, reason: 'roles build on the base style');
      expect(type.base.merge(style).fontFamily, 'Nunito');
    }
  });

  test('the default text style carries the metrics inline styles inherit', () {
    expect(type.base.inherit, isFalse);
    expect(type.base.height, 1.43);
    expect(type.base.letterSpacing, 0.25);
    expect(type.base.color, const Color(0xFFFFFFFF));
  });
}
