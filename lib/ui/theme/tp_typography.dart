import 'package:flutter/widgets.dart';

/// Nunito type scale.
///
/// [base] is the app-wide default text style. It reproduces the metrics the
/// app rendered with under Material (14/400, 0.25 letter spacing, 1.43 line
/// height), so inline styles that only set a size or weight keep their
/// current layout.
///
/// The "complete" roles ([heading], [subheading], [strong], [small],
/// [input]) carry their own spacing and line height. The "sized" roles
/// ([title], [label], [large], [caption], [micro]) set only size and weight
/// and inherit spacing from [base], which matches how inline styles behave
/// today.
@immutable
class TpTypography {
  const TpTypography();

  static const String fontFamily = 'Nunito';

  TextStyle get base => const TextStyle(
        inherit: false,
        fontFamily: fontFamily,
        fontSize: 14,
        fontWeight: FontWeight.w400,
        fontStyle: FontStyle.normal,
        letterSpacing: 0.25,
        height: 1.43,
        color: Color(0xFFFFFFFF),
        textBaseline: TextBaseline.alphabetic,
        leadingDistribution: TextLeadingDistribution.even,
        decoration: TextDecoration.none,
      );

  /// Panel and dialog titles (20/700).
  TextStyle get heading => const TextStyle(
      fontSize: 20,
      fontWeight: FontWeight.w700,
      letterSpacing: 0,
      height: 1.27);

  /// 16/600.
  TextStyle get subheading => const TextStyle(
      fontSize: 16,
      fontWeight: FontWeight.w600,
      letterSpacing: 0.15,
      height: 1.5);

  /// Buttons and field labels (14/600).
  TextStyle get strong => const TextStyle(
      fontSize: 14,
      fontWeight: FontWeight.w600,
      letterSpacing: 0.1,
      height: 1.43);

  /// Default body text (14/400). Same as [base] when inherited.
  TextStyle get body =>
      const TextStyle(fontSize: 14, fontWeight: FontWeight.w400);

  /// Stats and counts (12/400).
  TextStyle get small => const TextStyle(
      fontSize: 12,
      fontWeight: FontWeight.w400,
      letterSpacing: 0.4,
      height: 1.33);

  /// Text typed into fields (16/400).
  TextStyle get input => const TextStyle(
      fontSize: 16,
      fontWeight: FontWeight.w400,
      letterSpacing: 0.5,
      height: 1.5);

  /// Status readouts and section headers (20/400).
  TextStyle get title => const TextStyle(fontSize: 20);

  /// Settings labels (18/400).
  TextStyle get label => const TextStyle(fontSize: 18);

  /// Row names and slider labels (16/400).
  TextStyle get large => const TextStyle(fontSize: 16);

  /// Chips, errors, and banners (13/400).
  TextStyle get caption => const TextStyle(fontSize: 13);

  /// Input hints (13/600).
  TextStyle get hint =>
      const TextStyle(fontSize: 13, fontWeight: FontWeight.w600);

  /// Message timestamps (10/400).
  TextStyle get micro => const TextStyle(fontSize: 10);
}
