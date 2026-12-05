import 'package:flutter/widgets.dart';

/// Color tokens for Telepathy's custom (non-Material) widgets.
///
/// Surfaces match the Material color scheme in [AppTheme] so new and old widgets sit
/// side by side; the accent color still comes from the user's configured primary color.
abstract final class TelepathyColors {
  /// Page background behind panels (Material `surfaceDim`).
  static const Color background = Color(0xFF121212);

  /// Window surface (Material `surface`).
  static const Color surface = Color(0xFF222425);

  /// Panels and cards (Material `secondaryContainer`).
  static const Color panel = Color(0xFF191919);

  /// Raised elements such as popovers (Material `tertiaryContainer`).
  static const Color raised = Color(0xFF27292A);

  static const Color divider = Color(0xFF33363A);
  static const Color foreground = Color(0xFFF2F2F2);
  static const Color muted = Color(0xFFA3A8AD);

  static const Color positive = Color(0xFF3DDC97);
  static const Color caution = Color(0xFFF5B041);
  static const Color danger = Color(0xFFEF5350);
}

/// Text styles for the custom widgets. Each names the app font so text renders the
/// same inside overlays and outside the Material theme.
abstract final class TelepathyText {
  static const String fontFamily = 'Nunito';

  static const TextStyle title = TextStyle(
      fontFamily: fontFamily,
      fontSize: 20,
      fontWeight: FontWeight.w700,
      color: TelepathyColors.foreground);
  static const TextStyle heading = TextStyle(
      fontFamily: fontFamily,
      fontSize: 16,
      fontWeight: FontWeight.w600,
      color: TelepathyColors.foreground);
  static const TextStyle label = TextStyle(
      fontFamily: fontFamily,
      fontSize: 14,
      fontWeight: FontWeight.w600,
      color: TelepathyColors.foreground);
  static const TextStyle body = TextStyle(
      fontFamily: fontFamily,
      fontSize: 14,
      fontWeight: FontWeight.w400,
      color: TelepathyColors.foreground);
  static const TextStyle caption = TextStyle(
      fontFamily: fontFamily,
      fontSize: 12,
      height: 1.4,
      fontWeight: FontWeight.w400,
      color: TelepathyColors.muted);

  /// Identifiers and measurements: aligned digits in the app font. A generic
  /// `monospace` family resolves to fonts whose periods read as commas.
  static const TextStyle mono = TextStyle(
      fontFamily: fontFamily,
      fontSize: 13,
      letterSpacing: 0.2,
      color: TelepathyColors.foreground,
      fontFeatures: [FontFeature.tabularFigures()]);
}
