import 'package:flutter/widgets.dart';
import 'package:path/path.dart' as p;
import 'package:telepathy/core/files/saved_files.dart';
import 'package:telepathy/ui/ui.dart';

/// A file as the chat and the settings show it: its kind, name and [detail].
class FileRow extends StatelessWidget {
  const FileRow({
    super.key,
    required this.name,
    this.detail,
    this.trailing,
    this.warning = false,
    this.dimmed = false,
    this.onAccent = false,
  });

  final String name;
  final String? detail;
  final Widget? trailing;

  /// Whether [detail] explains a problem, and so has to be read in full.
  final bool warning;

  /// Whether the file is gone.
  final bool dimmed;

  /// Whether the row sits on the accent color.
  final bool onAccent;

  @override
  Widget build(BuildContext context) {
    final TpThemeData theme = context.tp;
    final TpColors colors = theme.colors;
    final Color nameColor = dimmed ? colors.textHint : colors.textPrimary;

    return Row(
      children: <Widget>[
        Container(
          width: 40,
          height: 40,
          alignment: Alignment.center,
          decoration: BoxDecoration(
            color: onAccent
                ? colors.pressedOverlay
                : dimmed || warning
                    ? colors.hoverOverlay
                    : colors.accentSoft,
            borderRadius: BorderRadius.circular(theme.radii.md),
          ),
          child: TpIcon(
            warning
                ? TpIcons.warning
                : isImageName(name)
                    ? TpIcons.image
                    : TpIcons.file,
            size: 20,
            color: onAccent
                ? colors.onAccent
                : warning
                    ? colors.warning
                    : dimmed
                        ? colors.textDisabled
                        : colors.accentText,
          ),
        ),
        SizedBox(width: theme.space.base),
        Expanded(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: <Widget>[
              FileName(name,
                  style: theme.type.strong.copyWith(color: nameColor)),
              if (detail != null)
                Text(
                  detail!,
                  maxLines: warning ? null : 2,
                  overflow: warning ? null : TextOverflow.ellipsis,
                  style: theme.type.small.copyWith(
                      color: onAccent
                          ? colors.onAccent
                          : dimmed
                              ? colors.textHint
                              : colors.textMuted),
                ),
            ],
          ),
        ),
        if (trailing != null) ...<Widget>[
          SizedBox(width: theme.space.md),
          trailing!,
        ],
      ],
    );
  }
}

/// What the user can do with a file that is not saved yet.
class WaitingFileActions extends StatelessWidget {
  const WaitingFileActions({
    super.key,
    required this.name,
    required this.saving,
    required this.onSave,
    required this.onDiscard,
  });

  final String name;
  final bool saving;
  final VoidCallback onSave;
  final VoidCallback onDiscard;

  @override
  Widget build(BuildContext context) {
    return Wrap(
      alignment: WrapAlignment.end,
      spacing: context.tp.space.md,
      children: <Widget>[
        TpButton(
          label: 'Discard',
          semanticLabel: 'Discard $name',
          variant: TpButtonVariant.dangerGhost,
          onPressed: saving ? null : onDiscard,
        ),
        TpButton(
          label: 'Save',
          semanticLabel: 'Save $name',
          onPressed: saving ? null : onSave,
        ),
      ],
    );
  }
}

/// The name of a file on one line. A name that is too long is cut in the middle,
/// so that a sender cannot hide what kind of file it is.
class FileName extends StatelessWidget {
  const FileName(this.name, {super.key, this.style, this.oneLine = false});

  final String name;
  final TextStyle? style;

  /// Cuts even the extension rather than wrap, for the user's own files.
  final bool oneLine;

  /// The longest extension that is kept whole. A longer one is no known type, and
  /// the name then wraps.
  static const int _maxExtension = 12;

  /// How much of the name stays in front of the extension, where versions and
  /// copy numbers are.
  static const int _tail = 6;

  @override
  Widget build(BuildContext context) {
    final String extension = p.extension(name);
    final Widget whole = Text(
      name,
      maxLines: oneLine ? 1 : null,
      overflow: oneLine ? TextOverflow.ellipsis : null,
      style: style,
    );
    if (extension.length > _maxExtension) return whole;

    return LayoutBuilder(
      builder: (BuildContext context, BoxConstraints constraints) {
        final String? fitted = _fit(context, extension, constraints.maxWidth);
        // Not even the extension fits, with a large text size.
        if (fitted == null) return whole;

        final Widget text = Text(
          fitted,
          semanticsLabel: name,
          maxLines: 1,
          softWrap: false,
          style: style,
        );
        return fitted == name
            ? text
            : TpTooltip(
                message: name,
                excludeFromSemantics: true,
                child: text,
              );
      },
    );
  }

  /// [name], or its start and end as far as they fit in [maxWidth]. Returns null
  /// when not even the end fits.
  String? _fit(BuildContext context, String extension, double maxWidth) {
    final TextPainter painter = TextPainter(
      textDirection: Directionality.of(context),
      textScaler: MediaQuery.textScalerOf(context),
      locale: Localizations.maybeLocaleOf(context),
      maxLines: 1,
    );
    bool fits(String text) {
      painter
        ..text = TextSpan(
            text: text, style: DefaultTextStyle.of(context).style.merge(style))
        ..layout();
      return painter.width <= maxWidth;
    }

    final Characters stem = p.basenameWithoutExtension(name).characters;
    // Dots and spaces beside the ellipsis would blur into it.
    final String end =
        stem.takeLast(_tail).string.replaceFirst(RegExp(r'^[. ]+'), '');
    String shortened(int length) {
      final String start =
          stem.take(length).string.replaceFirst(RegExp(r'[. ]+$'), '');
      return '$start…$end$extension';
    }

    String? fitted = name;
    if (!fits(name)) {
      int low = 0;
      int high = stem.length > _tail ? stem.length - _tail : 0;
      while (low < high) {
        final int middle = (low + high + 1) ~/ 2;
        if (fits(shortened(middle))) {
          low = middle;
        } else {
          high = middle - 1;
        }
      }
      fitted = low > 0 || fits(shortened(0)) ? shortened(low) : null;
    }
    painter.dispose();
    return fitted;
  }
}
