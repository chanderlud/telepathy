import 'package:flutter/widgets.dart';
import 'package:telepathy/controllers/interface_controller.dart'
    show darkenColor;

/// Color tokens for Telepathy's dark theme.
///
/// Token types are intentionally transparent immutable values: they carry no
/// invariants beyond the values themselves, so getters over constants are
/// the clearest API. Only the accent pair varies at runtime (the user picks
/// the accent in settings).
@immutable
class TpColors {
  const TpColors._({required this.accent, required this.accentHover});

  /// Builds the palette for [accent]. [accentHover] defaults to the accent
  /// darkened by 10%, matching [InterfaceController.secondaryColor].
  factory TpColors.dark({required Color accent, Color? accentHover}) {
    return TpColors._(
      accent: accent,
      accentHover: accentHover ?? Color(darkenColor(accent.toARGB32(), 0.1)),
    );
  }

  /// The default accent used before preferences load and in tests.
  static const Color defaultAccent = Color(0xFF5538E5);

  /// User-selected brand color.
  final Color accent;

  /// The accent darkened 10%: hover and pressed fills on accent surfaces,
  /// sent chat bubbles, and active switch tracks.
  final Color accentHover;

  Color get onAccent => const Color(0xFFFFFFFF);

  /// The accent lightened for text on dark surfaces, where the raw accent
  /// can be too dark to read (ghost button labels, links).
  Color get accentText => Color.lerp(accent, const Color(0xFFFFFFFF), 0.3)!;
  Color get selection => accent.withValues(alpha: 0.4);

  /// Text selection on accent-filled surfaces such as sent chat bubbles,
  /// where [selection] would be invisible.
  Color get selectionOnAccent => const Color(0x59FFFFFF);
  Color get focusRing => Color.lerp(accent, const Color(0xFFFFFFFF), 0.35)!;

  // Surfaces, from darkest to lightest.
  Color get bgSunken => const Color(0xFF121212);
  Color get bgPanel => const Color(0xFF191919);
  Color get bgApp => const Color(0xFF222425);
  Color get bgRaised => const Color(0xFF27292A);

  /// Floating surfaces such as menus and dropdown lists. Lighter than
  /// [bgRaised] so they lift off the fields and cards that open them.
  Color get bgOverlay => const Color(0xFF323437);
  Color get scrim => const Color(0x8A000000);
  Color get transparent => const Color(0x00000000);

  // Text.
  Color get textPrimary => const Color(0xFFFFFFFF);
  Color get textMuted => const Color(0xFFBDBDBD);
  Color get textHint => const Color(0xFFA9A9AA);
  Color get textDisabled => const Color(0xFF757575);

  // Lines and tracks.
  Color get outline => const Color(0xFFFFFFFF);
  Color get borderStrong => const Color(0xFFBDBDBD);
  Color get borderMuted => const Color(0xFF757575);
  Color get borderSubtle => const Color(0x1FFFFFFF);
  Color get track => const Color(0xFF80848E);

  // Status.
  Color get danger => const Color(0xFFDC2626);
  Color get dangerText => const Color(0xFFCF6679);
  Color get success => const Color(0xFF22C55E);
  Color get warning => const Color(0xFFFFC107);
  Color get warningText => const Color(0xFFFF8F00);
  Color get offline => const Color(0xFF6B7280);

  // Audio level meter.
  Color get meterLow => const Color(0xFF4CAF50);
  Color get meterMid => const Color(0xFFFFEB3B);
  Color get meterHigh => const Color(0xFFF44336);

  // Interaction state overlays drawn over a component's own fill.
  Color get hoverOverlay => const Color(0x0DFFFFFF);
  Color get pressedOverlay => const Color(0x17FFFFFF);

  /// Hover and keyboard highlight for rows in menus and dropdown lists.
  Color get menuHighlight => const Color(0x1AFFFFFF);

  /// The selected row in a menu or dropdown list: a solid accent fill with
  /// [onAccent] text, matching selected navigation items.
  Color get menuSelected => accent;

  static TpColors lerp(TpColors a, TpColors b, double t) {
    return TpColors._(
      accent: Color.lerp(a.accent, b.accent, t)!,
      accentHover: Color.lerp(a.accentHover, b.accentHover, t)!,
    );
  }

  @override
  bool operator ==(Object other) =>
      other is TpColors &&
      other.accent == accent &&
      other.accentHover == accentHover;

  @override
  int get hashCode => Object.hash(accent, accentHover);
}
