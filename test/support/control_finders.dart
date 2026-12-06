import 'dart:ui' show Tristate;

import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_svg/flutter_svg.dart';
import 'package:flutter_test/flutter_test.dart';

/// Finders that locate controls by what a user or screen reader perceives
/// (icon asset, visible label, semantics role) instead of by widget class,
/// so tests keep working when a Material widget is swapped for a Telepathy
/// component that renders the same thing.

/// Whether [element]'s render object owns a semantics node matching [test].
bool _ownsSemantics(Element element, bool Function(SemanticsData data) test) {
  if (element is! RenderObjectElement) return false;
  final SemanticsNode? node = element.renderObject.debugSemantics;
  return node != null && test(node.getSemanticsData());
}

bool _isButton(SemanticsData data) => data.flagsCollection.isButton;

/// The element whose render object owns a semantics node matching [test].
Finder findSemanticsOwner(
  bool Function(SemanticsData data) test, {
  String? description,
  bool skipOffstage = true,
}) {
  return find.byElementPredicate(
    (Element element) => _ownsSemantics(element, test),
    description: description ?? 'element owning a matching semantics node',
    skipOffstage: skipOffstage,
  );
}

/// For each match of [content] (an icon or label inside a control), the
/// nearest enclosing button by semantics role. Its rect is the button's full
/// layout box, whichever widget implements it.
Finder buttonOf(Finder content) => _NearestButtonFinder(content);

class _NearestButtonFinder extends ChainedFinder {
  _NearestButtonFinder(super.parent);

  @override
  String get description =>
      'button containing ${parent.describeMatch(Plurality.many)}';

  @override
  String describeMatch(Plurality plurality) =>
      'button containing ${parent.describeMatch(plurality)}';

  @override
  Iterable<Element> filter(Iterable<Element> parentCandidates) sync* {
    final Set<Element> seen = <Element>{};
    for (final Element candidate in parentCandidates) {
      Element? button = _ownsSemantics(candidate, _isButton) ? candidate : null;
      if (button == null) {
        candidate.visitAncestorElements((Element ancestor) {
          if (!_ownsSemantics(ancestor, _isButton)) return true;
          button = ancestor;
          return false;
        });
      }
      if (button != null && seen.add(button!)) yield button!;
    }
  }
}

/// An `SvgPicture` showing `assets/icons/<name>.svg`. Use for icon-only
/// controls that expose no semantics label.
Finder svgIcon(String name, {bool skipOffstage = true}) {
  final String asset = 'assets/icons/$name.svg';
  return find.byWidgetPredicate(
    (Widget widget) {
      if (widget is! SvgPicture) return false;
      final loader = widget.bytesLoader;
      return loader is SvgAssetLoader && loader.assetName == asset;
    },
    description: 'SVG icon $asset',
    skipOffstage: skipOffstage,
  );
}

/// The text-entry field whose label or hint reads [label]: the
/// [EditableText] that, walking up the tree, first shares an ancestor with a
/// `Text(label)` and is the only editable field under that ancestor.
Finder textFieldLabelled(String label, {bool skipOffstage = true}) {
  return find.byElementPredicate(
    (Element element) {
      if (element.widget is! EditableText) return false;
      bool matched = false;
      element.visitAncestorElements((Element ancestor) {
        final _SubtreeScan scan = _SubtreeScan.of(ancestor, label);
        if (!scan.hasLabel) return true;
        matched = scan.editableCount == 1;
        return false;
      });
      return matched;
    },
    description: 'text field labelled "$label"',
    skipOffstage: skipOffstage,
  );
}

/// A switch-like control (anything exposing a toggled semantics state)
/// inside [scope].
Finder toggleIn(Finder scope) {
  return find.descendant(
    of: scope,
    matching: findSemanticsOwner(
      (SemanticsData data) => data.flagsCollection.isToggled != Tristate.none,
      description: 'toggle',
    ),
  );
}

/// A slider-like control (anything exposing slider semantics).
Finder findSlider() {
  return findSemanticsOwner(
    (SemanticsData data) => data.flagsCollection.isSlider,
    description: 'slider',
  );
}

/// The single semantics node labelled exactly [label], for controls such
/// as selects whose label is part of their own semantics node.
SemanticsNode semanticsLabelled(String label) {
  return find.semantics.byLabel(label).evaluate().single;
}

/// Matches a semantics node that reports an enabled state of [enabled].
Matcher isEnabledControl(bool enabled) {
  return isSemantics(hasEnabledState: true, isEnabled: enabled);
}

class _SubtreeScan {
  _SubtreeScan._();

  factory _SubtreeScan.of(Element root, String label) {
    final _SubtreeScan scan = _SubtreeScan._();
    void visit(Element element) {
      final Widget widget = element.widget;
      if (widget is EditableText) scan.editableCount++;
      if (widget is Text &&
          (widget.data ?? widget.textSpan?.toPlainText()) == label) {
        scan.hasLabel = true;
      }
      element.visitChildren(visit);
    }

    visit(root);
    return scan;
  }

  int editableCount = 0;
  bool hasLabel = false;
}
