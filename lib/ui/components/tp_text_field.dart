import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:telepathy/ui/components/tp_field_frame.dart';
import 'package:telepathy/ui/components/tp_text_magnifier.dart';
import 'package:telepathy/ui/components/tp_text_selection.dart';
import 'package:telepathy/ui/theme/tp_theme.dart';

bool _isDesktop(TargetPlatform platform) => switch (platform) {
      TargetPlatform.linux ||
      TargetPlatform.macOS ||
      TargetPlatform.windows =>
        true,
      _ => false,
    };

bool _isApple(TargetPlatform platform) =>
    platform == TargetPlatform.iOS || platform == TargetPlatform.macOS;

/// Smallest height of a field, matching the 48 px Material reserved for
/// every text field on all platforms.
const double _kMinFieldHeight = 48;

/// Horizontal inset of the text inside an outlined field.
const double _kOutlinedInset = 14;

/// Gap between the field and its error message.
const double _kErrorGap = 4;

enum _Variant { outlined, bare }

/// Telepathy's text input, built on [EditableText].
///
/// The default constructor draws the outlined field used in forms and
/// settings: a filled surface, a 1 px outline that turns into a 2 px accent
/// outline on focus, a [label] that rests inside the field and floats into a
/// notch in the outline when the field is focused or has text, an optional
/// [hint] shown while focused and empty, and an [errorText] line below.
///
/// [TpTextField.bare] draws only the text and its [hint], for inputs that
/// sit inside their own container such as the chat composer.
///
/// Selection, the right-click menu, touch handles, and the touch toolbar
/// come from [tpTextSelectionControls] and [tpEditableTextContextMenu];
/// editing shortcuts come from the app's DefaultTextEditingShortcuts.
class TpTextField extends StatefulWidget {
  const TpTextField({
    super.key,
    this.controller,
    this.focusNode,
    this.label,
    this.hint,
    this.errorText,
    this.enabled = true,
    this.obscureText = false,
    this.maxLines = 1,
    this.minLines,
    this.autofocus = false,
    this.onChanged,
    this.onSubmitted,
    this.keyboardType,
    this.textInputAction,
    this.inputFormatters,
  })  : _variant = _Variant.outlined,
        padding = null;

  /// A field without outline, fill, label, or error line. [padding]
  /// surrounds the text; the field is at least 48 px tall with the text
  /// centered, like the borderless Material field it replaces, and a
  /// multi-line field keeps the vertical padding around its lines.
  const TpTextField.bare({
    super.key,
    this.controller,
    this.focusNode,
    this.hint,
    this.enabled = true,
    this.obscureText = false,
    this.maxLines = 1,
    this.minLines,
    this.autofocus = false,
    this.onChanged,
    this.onSubmitted,
    this.keyboardType,
    this.textInputAction,
    this.inputFormatters,
    EdgeInsets this.padding =
        const EdgeInsets.symmetric(horizontal: 6, vertical: 12),
  })  : _variant = _Variant.bare,
        label = null,
        errorText = null;

  final _Variant _variant;
  final TextEditingController? controller;
  final FocusNode? focusNode;

  /// Field name. Rests inside an empty field and floats into the outline.
  final String? label;

  /// Placeholder shown while the field is empty (outlined fields with a
  /// label show it only once focused).
  final String? hint;

  /// When non-null the field is in its error state and this message is
  /// shown below it.
  final String? errorText;
  final bool enabled;
  final bool obscureText;

  /// Maximum visible lines; null grows without limit. Obscured fields are
  /// always one line.
  final int? maxLines;
  final int? minLines;
  final bool autofocus;
  final ValueChanged<String>? onChanged;
  final ValueChanged<String>? onSubmitted;
  final TextInputType? keyboardType;
  final TextInputAction? textInputAction;
  final List<TextInputFormatter>? inputFormatters;

  /// Space around the text of a bare field.
  final EdgeInsets? padding;

  @override
  State<TpTextField> createState() => _TpTextFieldState();
}

class _TpTextFieldState extends State<TpTextField>
    with SingleTickerProviderStateMixin
    implements TextSelectionGestureDetectorBuilderDelegate {
  TextEditingController? _ownController;
  FocusNode? _ownFocusNode;
  late final TextSelectionGestureDetectorBuilder _gestureBuilder =
      TextSelectionGestureDetectorBuilder(delegate: this);
  late final AnimationController _float;
  bool _hovering = false;
  bool _showSelectionHandles = false;

  TextEditingController get _controller =>
      widget.controller ?? (_ownController ??= TextEditingController());
  FocusNode get _focusNode =>
      widget.focusNode ?? (_ownFocusNode ??= FocusNode());

  @override
  final GlobalKey<EditableTextState> editableTextKey =
      GlobalKey<EditableTextState>();

  @override
  bool get forcePressEnabled => defaultTargetPlatform == TargetPlatform.iOS;

  @override
  bool get selectionEnabled => widget.enabled;

  bool get _floating =>
      _focusNode.hasFocus || _controller.value.text.isNotEmpty;

  bool get _hasError => widget.errorText != null;

  int? get _maxLines => widget.obscureText ? 1 : widget.maxLines;
  int? get _minLines => widget.obscureText ? null : widget.minLines;

  @override
  void initState() {
    super.initState();
    _float = AnimationController(vsync: this, value: _floating ? 1 : 0);
    _controller.addListener(_handleChange);
    _focusNode.addListener(_handleChange);
  }

  @override
  void didUpdateWidget(TpTextField oldWidget) {
    super.didUpdateWidget(oldWidget);
    final TextEditingController oldController =
        oldWidget.controller ?? _ownController!;
    if (oldWidget.controller != widget.controller) {
      oldController.removeListener(_handleChange);
      if (widget.controller != null) {
        _ownController?.dispose();
        _ownController = null;
      }
      _controller.addListener(_handleChange);
    }
    if (oldWidget.focusNode != widget.focusNode) {
      (oldWidget.focusNode ?? _ownFocusNode)?.removeListener(_handleChange);
      if (widget.focusNode != null) {
        _ownFocusNode?.dispose();
        _ownFocusNode = null;
      }
      _focusNode.addListener(_handleChange);
    }
    if (!widget.enabled) _hovering = false;
    _syncFloat();
  }

  @override
  void dispose() {
    _controller.removeListener(_handleChange);
    _focusNode.removeListener(_handleChange);
    _ownController?.dispose();
    _ownFocusNode?.dispose();
    _float.dispose();
    super.dispose();
  }

  void _handleChange() {
    _syncFloat();
    setState(() {});
  }

  void _syncFloat() {
    final double target = _floating ? 1 : 0;
    if (_float.value != target) {
      _float.animateTo(target, duration: _floatDuration);
    }
  }

  Duration get _floatDuration {
    final TpThemeData theme = context.tp;
    return theme.motion.scaled(theme.motion.base,
        disableAnimations:
            MediaQuery.maybeDisableAnimationsOf(context) ?? false);
  }

  EditableTextState? get _editableText => editableTextKey.currentState;

  bool _shouldShowSelectionHandles(SelectionChangedCause? cause) {
    if (!_gestureBuilder.shouldShowSelectionToolbar ||
        !_gestureBuilder.shouldShowSelectionHandles) {
      return false;
    }
    if (cause == SelectionChangedCause.keyboard || !widget.enabled) {
      return false;
    }
    if (cause == SelectionChangedCause.longPress ||
        cause == SelectionChangedCause.stylusHandwriting) {
      return true;
    }
    return _controller.text.isNotEmpty;
  }

  void _handleSelectionChanged(
      TextSelection selection, SelectionChangedCause? cause) {
    final bool show = _shouldShowSelectionHandles(cause);
    if (show != _showSelectionHandles) {
      setState(() => _showSelectionHandles = show);
    }
    if (cause == SelectionChangedCause.longPress) {
      _editableText?.bringIntoView(selection.extent);
    }
    if (_isDesktop(defaultTargetPlatform) &&
        cause == SelectionChangedCause.drag) {
      _editableText?.hideToolbar();
    }
  }

  void _handleSelectionHandleTapped() {
    if (_controller.selection.isCollapsed) {
      _editableText?.toggleToolbar();
    }
  }

  void _setHovering(bool value) {
    if (widget.enabled && value != _hovering) {
      setState(() => _hovering = value);
    }
  }

  /// The error color darkened 16% on hover, as the old field did.
  static Color _darken(Color color) => Color.from(
        alpha: color.a,
        red: color.r * 0.84,
        green: color.g * 0.84,
        blue: color.b * 0.84,
      );

  @override
  Widget build(BuildContext context) {
    final TpThemeData theme = context.tp;
    final TargetPlatform platform = defaultTargetPlatform;
    final TextScaler textScaler = MediaQuery.textScalerOf(context);
    final bool focused = _focusNode.hasFocus;
    final bool enabled = widget.enabled;
    final bool outlined = widget._variant == _Variant.outlined;

    final TextStyle inputStyle = theme.type.base
        .merge(theme.type.input)
        .copyWith(
          color: enabled ? theme.colors.textPrimary : theme.colors.textDisabled,
        );

    final Color errorColor = _hovering && !focused
        ? _darken(theme.colors.dangerText)
        : theme.colors.dangerText;

    final Widget editable = EditableText(
      key: editableTextKey,
      controller: _controller,
      focusNode: _focusNode,
      readOnly: !enabled,
      obscureText: widget.obscureText,
      autofocus: widget.autofocus,
      maxLines: _maxLines,
      minLines: _minLines,
      keyboardType: widget.keyboardType,
      textInputAction: widget.textInputAction,
      inputFormatters: widget.inputFormatters,
      style: inputStyle,
      cursorColor: _hasError ? theme.colors.dangerText : theme.colors.accent,
      backgroundCursorColor: theme.colors.textDisabled,
      cursorWidth: 2,
      cursorRadius: _isApple(platform) ? const Radius.circular(2) : null,
      cursorOffset: _isApple(platform)
          ? Offset(-2 / MediaQuery.devicePixelRatioOf(context), 0)
          : null,
      paintCursorAboveText: _isApple(platform),
      cursorOpacityAnimates: platform == TargetPlatform.iOS,
      selectionColor: focused ? theme.colors.selection : null,
      selectionControls: enabled ? tpTextSelectionControls : null,
      magnifierConfiguration: tpTextMagnifierConfiguration,
      contextMenuBuilder: tpEditableTextContextMenu,
      showSelectionHandles: _showSelectionHandles,
      onSelectionChanged: _handleSelectionChanged,
      onSelectionHandleTapped: _handleSelectionHandleTapped,
      onChanged: widget.onChanged,
      onSubmitted: widget.onSubmitted,
      rendererIgnoresPointer: true,
      mouseCursor: MouseCursor.defer,
      keyboardAppearance: Brightness.dark,
      textScaler: textScaler,
    );

    // Line metrics of the input style, used to place the hint on the text
    // baseline and the resting label on the first line.
    final TextPainter linePainter = TextPainter(
      text: TextSpan(text: ' ', style: inputStyle),
      textDirection: TextDirection.ltr,
      textScaler: textScaler,
    )..layout();
    final double lineHeight = linePainter.preferredLineHeight;
    final double inputBaseline =
        linePainter.computeDistanceToActualBaseline(TextBaseline.alphabetic);
    linePainter.dispose();

    final bool empty = _controller.value.text.isEmpty;
    final bool showHint = widget.hint != null &&
        empty &&
        (!outlined || widget.label == null || focused);
    final TextStyle hintStyle = outlined
        ? inputStyle
            .merge(theme.type.hint)
            .copyWith(color: theme.colors.textHint)
        : inputStyle.copyWith(color: theme.colors.textHint);

    final Widget content = Stack(
      children: <Widget>[
        if (widget.hint != null)
          Positioned(
            top: 0,
            left: 0,
            right: 0,
            child: IgnorePointer(
              child: AnimatedOpacity(
                opacity: showHint ? 1 : 0,
                duration: theme.motion.scaled(theme.motion.fast,
                    disableAnimations:
                        MediaQuery.maybeDisableAnimationsOf(context) ?? false),
                child: Baseline(
                  baseline: inputBaseline,
                  baselineType: TextBaseline.alphabetic,
                  child: ExcludeSemantics(
                    child: Text(
                      widget.hint!,
                      style: hintStyle,
                      // Multi-line fields can show multi-line hints.
                      maxLines: _maxLines,
                      overflow: TextOverflow.ellipsis,
                      textScaler: textScaler,
                    ),
                  ),
                ),
              ),
            ),
          ),
        editable,
      ],
    );

    final double verticalPadding = outlined
        ? (_isDesktop(platform) ? 6 : 10)
        : widget.padding!.vertical / 2;
    final EdgeInsets padding = outlined
        ? EdgeInsets.symmetric(
            horizontal: _kOutlinedInset, vertical: verticalPadding)
        : widget.padding!;

    Widget field = ConstrainedBox(
      constraints: const BoxConstraints(minHeight: _kMinFieldHeight),
      child: Padding(
        padding: padding,
        child: Align(
          alignment: AlignmentDirectional.centerStart,
          heightFactor: 1,
          child: content,
        ),
      ),
    );

    if (outlined) {
      field = _decorateOutlined(
        theme: theme,
        field: field,
        focused: focused,
        errorColor: errorColor,
        lineHeight: lineHeight,
        verticalPadding: verticalPadding,
        textScaler: textScaler,
      );
    }

    field = _gestureBuilder.buildGestureDetector(
      behavior: HitTestBehavior.translucent,
      child: field,
    );

    if (outlined && widget.errorText != null) {
      field = Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: <Widget>[
          field,
          Padding(
            padding: const EdgeInsets.fromLTRB(
                _kOutlinedInset, _kErrorGap, _kOutlinedInset, 0),
            child: Align(
              alignment: AlignmentDirectional.centerStart,
              child: Text(
                widget.errorText!,
                style: theme.type.base.merge(theme.type.small).copyWith(
                    color: enabled
                        ? theme.colors.dangerText
                        : theme.colors.textDisabled),
                textScaler: textScaler,
              ),
            ),
          ),
        ],
      );
    }

    return MouseRegion(
      cursor: enabled ? SystemMouseCursors.text : SystemMouseCursors.basic,
      onEnter: (_) => _setHovering(true),
      onExit: (_) => _setHovering(false),
      child: TextFieldTapRegion(
        child: IgnorePointer(
          ignoring: !enabled,
          child: ExcludeFocus(
            excluding: !enabled,
            child: Semantics(
              label: widget.label ?? (outlined ? null : widget.hint),
              hint: widget.label != null ? widget.hint : null,
              enabled: enabled,
              onTap: enabled
                  ? () {
                      if (!_controller.selection.isValid) {
                        _controller.selection = TextSelection.collapsed(
                            offset: _controller.text.length);
                      }
                      _editableText?.requestKeyboard();
                    }
                  : null,
              child: field,
            ),
          ),
        ),
      ),
    );
  }

  Widget _decorateOutlined({
    required TpThemeData theme,
    required Widget field,
    required bool focused,
    required Color errorColor,
    required double lineHeight,
    required double verticalPadding,
    required TextScaler textScaler,
  }) {
    final bool enabled = widget.enabled;
    final bool hovering = _hovering && enabled;
    final Color borderColor = !enabled
        ? theme.colors.borderSubtle
        : _hasError
            ? errorColor
            : focused
                ? theme.colors.accent
                : hovering
                    ? theme.colors.textPrimary
                    : theme.colors.borderStrong;
    final Color fill = hovering && !focused
        ? Color.alphaBlend(theme.colors.hoverOverlay, theme.colors.bgRaised)
        : theme.colors.bgRaised;
    final Color labelColor = !enabled
        ? theme.colors.textDisabled
        : _hasError
            ? errorColor
            : focused
                // The lightened accent stays readable on the dark field fill.
                ? theme.colors.accentText
                : theme.colors.textMuted;
    final TextStyle labelStyle = theme.type.base
        .merge(theme.type.input)
        .copyWith(height: 1, color: labelColor);
    final double labelHeight =
        textScaler.scale(labelStyle.fontSize!) * labelStyle.height!;

    // The resting label sits on the first line of an empty field.
    final int emptyLines = _minLines ?? _maxLines ?? 1;
    final double emptyInputHeight = lineHeight * emptyLines;
    final double emptyFieldHeight = (emptyInputHeight + 2 * verticalPadding)
        .clamp(_kMinFieldHeight, double.infinity);
    final double restTop = (emptyFieldHeight - emptyInputHeight) / 2 +
        (lineHeight - labelHeight) / 2;

    return AnimatedBuilder(
      animation: _float,
      builder: (BuildContext context, Widget? child) {
        return TpFieldFrame(
          fill: fill,
          borderColor: borderColor,
          borderWidth: enabled && focused ? 2 : 1,
          label: widget.label,
          labelStyle: labelStyle,
          floatProgress: theme.motion.standard.transform(_float.value),
          restTop: restTop,
          inset: _kOutlinedInset,
          child: child!,
        );
      },
      child: field,
    );
  }
}
