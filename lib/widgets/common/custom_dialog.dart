import 'package:flutter/foundation.dart';
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:super_clipboard/super_clipboard.dart';
import 'package:telepathy/core/utils/console.dart';
import 'package:telepathy/core/utils/io_shim.dart';
import 'package:telepathy/core/utils/shell_runner.dart';
import 'package:telepathy/ui/ui.dart';

/// A custom right click dialog.
class CustomPositionedDialog extends StatelessWidget {
  final Offset position;
  final File? file;

  const CustomPositionedDialog(
      {super.key, required this.position, required this.file});

  @override
  Widget build(BuildContext context) {
    return GestureDetector(
      onTap: () {
        Navigator.of(context).pop();
      },
      onSecondaryTap: () {
        Navigator.of(context).pop();
      },
      child: Stack(
        children: [
          Positioned(
            left: position.dx,
            top: position.dy,
            child: Container(
              decoration: BoxDecoration(
                color: context.tp.colors.bgRaised,
                borderRadius: BorderRadius.circular(5.0),
              ),
              padding: const EdgeInsets.all(10),
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  InkWell(
                    onTap: () async {
                      final clipboard = SystemClipboard.instance;

                      if (clipboard == null) {
                        DebugConsole.warn(
                            'Clipboard not supported on this platform');
                      } else {
                        final item = DataWriterItem();

                        if (file != null) {
                          item.add(Formats.fileUri(Uri(path: file!.path)));
                        } else {
                          DebugConsole.warn('File is null');
                        }

                        clipboard.write([item]);
                      }

                      if (context.mounted) {
                        Navigator.of(context).pop();
                      }
                    },
                    child: const SizedBox(
                      width: 125,
                      child: Text('Copy'),
                    ),
                  ),
                  const SizedBox(height: 5),
                  const Divider(),
                  const SizedBox(height: 5),
                  if ((Platform.isMacOS ||
                          Platform.isLinux ||
                          Platform.isWindows) &&
                      file != null &&
                      !kIsWeb)
                    InkWell(
                      onTap: () {
                        final shell = TelepathyShellRunner();

                        if (Platform.isWindows) {
                          shell.runArguments('explorer.exe', [
                            '/select,${file!.path.replaceAll("/", "\\\\")}'
                          ]);
                        } else if (Platform.isMacOS) {
                          shell.runArguments('open', ['-R', file!.path]);
                        } else if (Platform.isLinux) {
                          shell.runArguments('xdg-open', [file!.parent.path]);
                        } else {
                          DebugConsole.warn(
                              'Opening file in folder not supported on this platform');
                        }

                        Navigator.of(context).pop();
                      },
                      child: const SizedBox(
                        width: 125,
                        child: Text('View in Folder'),
                      ),
                    ),
                  if (kIsWeb)
                    const SizedBox(
                      width: 200,
                      child: Text(
                        "File downloaded to browser's Downloads folder",
                      ),
                    ),
                ],
              ),
            ),
          ),
        ],
      ),
    );
  }
}
