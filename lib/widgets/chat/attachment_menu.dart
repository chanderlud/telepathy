import 'package:flutter/foundation.dart' show kIsWeb;
import 'package:flutter/widgets.dart';
import 'package:super_clipboard/super_clipboard.dart';
import 'package:telepathy/core/utils/console.dart';
import 'package:telepathy/core/utils/io_shim.dart';
import 'package:telepathy/core/utils/shell_runner.dart';
import 'package:telepathy/ui/ui.dart';

/// Opens the right-click menu of a chat attachment with its corner at
/// [globalPosition].
///
/// Copy puts the saved file on the clipboard and View in Folder reveals it
/// in the desktop file manager. Both need the saved [file]; attachments that
/// only exist in memory get a disabled Copy row. On the web a saved file went to
/// the browser's downloads, which the menu says instead.
Future<void> showChatAttachmentMenu(
  BuildContext context, {
  required Offset globalPosition,
  required File? file,
}) {
  final bool canReveal = !kIsWeb &&
      file != null &&
      (Platform.isMacOS || Platform.isLinux || Platform.isWindows);
  final bool downloaded = kIsWeb && file != null;

  return showTpContextMenu(
    context: context,
    globalPosition: globalPosition,
    menuChildren: <Widget>[
      TpMenuItem(
        label: 'Copy',
        onPressed: file == null || kIsWeb ? null : () => _copyToClipboard(file),
      ),
      if (canReveal || downloaded) const TpMenuDivider(),
      if (canReveal)
        TpMenuItem(
          label: 'View in Folder',
          onPressed: () => _revealInFolder(file),
        ),
      if (downloaded)
        const TpMenuItem(
            label: "File downloaded to browser's Downloads folder"),
    ],
  );
}

Future<void> _copyToClipboard(File file) async {
  final SystemClipboard? clipboard = SystemClipboard.instance;
  if (clipboard == null) {
    DebugConsole.warn('Clipboard not supported on this platform');
    return;
  }
  // A file URL: file managers and the clipboard library's own reader take
  // nothing else for a copied file.
  final DataWriterItem item = DataWriterItem()
    ..add(Formats.fileUri(Uri.file(file.path)));
  try {
    await clipboard.write(<DataWriterItem>[item]);
  } catch (error) {
    DebugConsole.warn('Copying attachment to the clipboard failed: $error');
  }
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
