import 'dart:async';

import 'package:flutter/foundation.dart' show defaultTargetPlatform;
import 'package:flutter/widgets.dart';
import 'package:path/path.dart' as p;
import 'package:super_clipboard/super_clipboard.dart';
import 'package:telepathy/core/logging/console.dart';
import 'package:telepathy/widgets/dialogs.dart';
import 'package:telepathy/core/files/saved_files.dart';
import 'package:telepathy/core/platform/io_shim.dart';
import 'package:telepathy/core/platform/shell_runner.dart';
import 'package:telepathy/ui/ui.dart';

const double _menuWidth = 160;

/// Where the menu of the row built by [rowContext] opens, which is under its end.
Offset attachmentMenuPosition(BuildContext rowContext) {
  final RenderBox row = rowContext.findRenderObject()! as RenderBox;
  return row.localToGlobal(row.size.bottomRight(const Offset(-_menuWidth, 4)));
}

/// What can be done with [file], which is on this device. Pass [onDeleted] for a
/// received file. A sent one is the user's own, so the menu does not offer to
/// delete it.
Future<void> showChatAttachmentMenu(
  BuildContext context, {
  required Offset globalPosition,
  required File file,
  VoidCallback? onDeleted,
}) {
  final bool desktop = tpIsDesktop(defaultTargetPlatform);

  return showTpContextMenu(
    context: context,
    globalPosition: globalPosition,
    minWidth: _menuWidth,
    menuChildren: <Widget>[
      TpMenuItem(
        label: 'Open',
        onPressed: () => unawaited(_open(context, file)),
      ),
      if (desktop) ...[
        TpMenuItem(
          label: 'Copy',
          onPressed: () => unawaited(_copyToClipboard(context, file)),
        ),
        TpMenuItem(
          label: 'View in Folder',
          onPressed: () => _revealInFolder(file),
        ),
      ] else ...[
        TpMenuItem(
          label: 'Share',
          onPressed: () => unawaited(_reportFailure(
            context,
            'Could not share ${p.basename(file.path)}.',
            () => shareSavedFile(file, origin: globalPosition & _pointSize),
          )),
        ),
        TpMenuItem(
          label: 'Save to',
          onPressed: () => unawaited(_saveCopy(context, file)),
        ),
      ],
      if (onDeleted != null) ...[
        const TpMenuDivider(),
        TpMenuItem(
          label: 'Delete',
          destructive: true,
          onPressed: () => unawaited(_delete(context, file, onDeleted)),
        ),
      ],
    ],
  );
}

/// An iPad needs an area to point its share sheet at.
const Size _pointSize = Size(1, 1);

Future<void> _open(BuildContext context, File file) async {
  final String name = p.basename(file.path);
  if (defaultTargetPlatform == TargetPlatform.android &&
      p.extension(name).toLowerCase() == '.apk') {
    // Android's installer ignores an app without REQUEST_INSTALL_PACKAGES,
    // which Google Play does not allow for this use.
    final bool save = await confirm(
      context,
      title: 'Save this app first?',
      message: "Telepathy can't install apps. Save $name to your device and "
          'open it there, but only if you trust the person who sent it.',
      action: 'Save to',
    );
    if (save && context.mounted) await _saveCopy(context, file);
    return;
  }
  if (canRunCode(name)) {
    final bool open = await confirm(
      context,
      title: 'Open this file?',
      message: '$name can run code or change settings on this device. '
          'Open it only if you trust the person who sent it.',
      action: 'Open',
    );
    if (!open || !context.mounted) return;
  }
  await _reportFailure(context, 'Could not open $name.', () async {
    if (!await openSavedFile(file) && context.mounted) {
      TpToast.show(context, 'No app on this device can open $name.');
    }
  });
}

Future<void> _saveCopy(BuildContext context, File file) => _reportFailure(
      context,
      'Could not save a copy of ${p.basename(file.path)}.',
      () => saveCopyOf(file),
    );

Future<void> _delete(
    BuildContext context, File file, VoidCallback onDeleted) async {
  final String name = p.basename(file.path);
  final bool delete = await confirm(
    context,
    title: 'Delete this file?',
    message: '$name will be deleted from this device.',
    action: 'Delete',
    variant: TpButtonVariant.danger,
  );
  if (!delete || !context.mounted) return;
  await _reportFailure(context, 'Could not delete $name.', () async {
    await deleteSavedFile(file);
    onDeleted();
  });
}

/// Runs [action], and shows [failure] when it throws.
Future<void> _reportFailure(BuildContext context, String failure,
    Future<void> Function() action) async {
  try {
    await action();
  } catch (error) {
    // The error can hold the path, and with it a name the peer chose.
    DebugConsole.warn('A file action failed: ${error.runtimeType}');
    if (context.mounted) TpToast.show(context, failure);
  }
}

Future<void> _copyToClipboard(BuildContext context, File file) async {
  try {
    final SystemClipboard? clipboard = SystemClipboard.instance;
    if (clipboard == null) throw StateError('Clipboard unavailable');
    // File managers and the clipboard reader expect a file URL.
    final DataWriterItem item = DataWriterItem()
      ..add(Formats.fileUri(Uri.file(file.path)));
    await clipboard.write(<DataWriterItem>[item]);
  } catch (error) {
    DebugConsole.warn('Copying attachment to the clipboard failed: $error');
    if (context.mounted) {
      TpToast.show(context, 'Could not copy file', tone: TpToastTone.danger);
    }
    return;
  }
  if (context.mounted) TpToast.show(context, 'File copied');
}

Future<void> _revealInFolder(File file) async {
  final TelepathyShellRunner shell = TelepathyShellRunner();
  try {
    if (Platform.isWindows) {
      await shell.runArguments('explorer.exe',
          <String>['/select,${file.path.replaceAll("/", "\\\\")}']);
    } else if (Platform.isMacOS) {
      await shell.runArguments('open', <String>['-R', file.path]);
    } else if (Platform.isLinux) {
      await shell.runArguments('xdg-open', <String>[file.parent.path]);
    } else {
      DebugConsole.warn(
          'Opening file in folder not supported on this platform');
    }
  } catch (error) {
    DebugConsole.warn('Showing attachment in its folder failed: $error');
  }
}
