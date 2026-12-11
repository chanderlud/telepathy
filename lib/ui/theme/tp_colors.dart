import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/theme/tp_color_utils.dart';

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
  /// darkened by 10%.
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

  /// The accent lightened for the top of gradient fills (primary buttons,
  /// avatars), so accent surfaces read as lit from above.
  Color get accentLight => Color.lerp(accent, const Color(0xFFFFFFFF), 0.12)!;

  /// A faint accent wash for selected rows and ghost button hovers.
  Color get accentSoft => accent.withValues(alpha: 0.16);

  /// Outline of selected or live items, such as the contact in a call.
  Color get accentBorder => accent.withValues(alpha: 0.6);

  /// Soft glow under hovered accent buttons and focused fields.
  Color get accentGlow => accent.withValues(alpha: 0.35);

  /// The bright end of the signature edge that panels and dialogs draw
  /// from their top-left corner.
  Color get accentEdge =>
      Color.lerp(accent, const Color(0xFFFFFFFF), 0.3)!.withValues(alpha: 0.9);

  // Surfaces, from darkest to lightest. The window background is the
  // deepest layer; panels, rows, and floating surfaces rise above it in
  // cool neutral steps.
  Color get bgSunken => const Color(0xFF111216);
  Color get bgApp => const Color(0xFF131418);
  Color get bgPanel => const Color(0xFF1A1B20);
  Color get bgRaised => const Color(0xFF23252B);

  /// Floating surfaces such as menus and dropdown lists. Lighter than
  /// [bgRaised] so they lift off the fields and cards that open them.
  Color get bgOverlay => const Color(0xFF2C2E35);
  Color get scrim => const Color(0x9E000000);

  /// Drop shadow under floating surfaces.
  Color get shadow => const Color(0x8C000000);
  Color get transparent => const Color(0x00000000);

  // Text.
  Color get textPrimary => const Color(0xFFF5F6F8);
  Color get textMuted => const Color(0xFFC3C6CE);
  Color get textHint => const Color(0xFFA2A6B0);
  Color get textDisabled => const Color(0xFF6F737D);

  // Lines and tracks.
  Color get outline => const Color(0xFFFFFFFF);

  /// Hovered field outlines and other emphasized edges.
  Color get borderStrong => const Color(0xFFA4A8B2);

  /// Resting outline of fields and selects.
  Color get borderMuted => const Color(0xFF545862);

  /// Hairline edge of rows, chips, and buttons; brightens on hover to
  /// [borderHover].
  Color get borderDefault => const Color(0x24FFFFFF);
  Color get borderHover => const Color(0x47FFFFFF);

  /// Panel edges, dividers, and disabled outlines.
  Color get borderSubtle => const Color(0x17FFFFFF);

  /// The unfilled part of sliders, the off switch, and unlit meter bars.
  Color get track => const Color(0xFF3A3D45);

  // Status.
  Color get danger => const Color(0xFFE0353A);
  Color get dangerText => const Color(0xFFF07A8A);
  Color get success => const Color(0xFF22C55E);
  Color get warning => const Color(0xFFFFC107);
  Color get warningText => const Color(0xFFFF8F00);
  Color get offline => const Color(0xFF6B7280);

  // Audio level meter.
  Color get meterLow => const Color(0xFF4CAF50);
  Color get meterMid => const Color(0xFFFFEB3B);
  Color get meterHigh => const Color(0xFFF44336);

  // Interaction state overlays drawn over a component's own fill.
  Color get hoverOverlay => const Color(0x14FFFFFF);
  Color get pressedOverlay => const Color(0x24FFFFFF);

  /// Hover and keyboard highlight for rows in menus and dropdown lists.
  Color get menuHighlight => const Color(0x1FFFFFFF);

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
