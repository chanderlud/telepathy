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

/// Exact Material palette values that call sites still use while the
/// migration is in progress. Each entry must be folded into a [TpColors]
/// token, and this class deleted, before the migration lands.
abstract final class TpLegacyColors {
  static const Color grey = Color(0xFF9E9E9E);
  static const Color white60 = Color(0x99FFFFFF);
  static const Color red = Color(0xFFF44336);
  static const Color red700 = Color(0xFFD32F2F);
  static const Color green = Color(0xFF4CAF50);
  static const Color green700 = Color(0xFF388E3C);
  static const Color blue = Color(0xFF2196F3);
  static const Color black = Color(0xFF000000);
}
