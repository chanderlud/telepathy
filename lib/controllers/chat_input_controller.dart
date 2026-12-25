import 'dart:async';

import 'package:file_picker/file_picker.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter/services.dart';
import 'package:super_clipboard/super_clipboard.dart';
import 'package:telepathy/app.dart';
import 'package:telepathy/controllers/chat_controller.dart';
import 'package:telepathy/core/utils/index.dart';

/// Handles chat input side-effects (paste + file pick) so the UI can stay focused
/// on composition.
/// Reads the clipboard for a paste, or null where no clipboard is available.
typedef ClipboardReaderSource = Future<ClipboardReader>? Function();

Future<ClipboardReader>? _systemClipboard() => SystemClipboard.instance?.read();

class ChatInputController {
  final ChatStateController chatStateController;
  final FocusNode focusNode;

  /// Reads the clipboard when the user pastes. The default is the system
  /// clipboard. A test supplies a source it can hold open, because a paste
  /// must stay with the call it started in and the system reader cannot be
  /// delayed.
  final ClipboardReaderSource readClipboard;

  bool _keyboardHandlerAttached = false;
  bool _pasteListenerAttached = false;

  ChatInputController({
    required this.chatStateController,
    required this.focusNode,
    ClipboardReaderSource? readClipboard,
  }) : readClipboard = readClipboard ?? _systemClipboard;

  void init() {
    focusNode.addListener(_onFocusChanged);
  }

  void dispose() {
    focusNode.removeListener(_onFocusChanged);

    if (_pasteListenerAttached) {
      ClipboardEvents.instance?.unregisterPasteEventListener(_onPasteEvent);
      _pasteListenerAttached = false;
    }

    if (_keyboardHandlerAttached) {
      HardwareKeyboard.instance.removeHandler(_onKeyEvent);
      _keyboardHandlerAttached = false;
    }
  }

  /// Whether a pick or a read for call [generation] has outlasted that
  /// call, so nothing more should be attached or reported for it.
  bool _callEnded(int generation) =>
      !chatStateController.active ||
      generation != chatStateController.callGeneration;

  /// Reports a problem with a file over call [generation], the one it was
  /// meant for.
  void _showError(int generation, String title, String message) {
    if (_callEnded(generation)) return;
    final navigatorState = navigatorKey.currentState;
    if (navigatorState != null && navigatorState.mounted) {
      showErrorDialog(navigatorState.context, title, message);
    }
  }

  void _showDraftFull(int generation) => _showError(
        generation,
        'Too much for one message',
        'A message can carry up to ${ChatStateController.maxDraftFiles} files '
            'and 8 MB in total.',
      );

  Future<void> chooseFile() async {
    // The pick belongs to the call it started in, even if that call ends
    // while the picker is open.
    final int generation = chatStateController.callGeneration;
    try {
      final PlatformFile? picked = await FilePicker.pickFile();
      if (picked == null || _callEnded(generation)) return;

      // Mobile pickers can hand over a file that has no path.
      final String? path = picked.path;
      if (path == null && !Platform.isAndroid && !Platform.isIOS) {
        _showError(generation, 'Failed to load file',
            'Unable to access file path. Please try selecting the file again.');
        return;
      }

      final bool fits = await chatStateController.addAttachment(
        picked.name,
        picked.readAsByteStream,
        generation: generation,
        size: await picked.length(),
        file: path == null ? null : File(path),
      );
      if (!fits) _showDraftFull(generation);
    } catch (e) {
      DebugConsole.error('Failed to attach a picked file: $e');
      _showError(generation, 'Failed to load attachment', e.toString());
    }
  }

  Future<void> _onPasteEvent(ClipboardReadEvent event) async {
    // Reading the clipboard can outlast the call the paste started in.
    final int generation = chatStateController.callGeneration;
    final ClipboardReader reader = await event.getClipboardReader();
    await handlePaste(reader, generation: generation);
  }

  void _onFocusChanged() {
    if (focusNode.hasFocus) {
      if (!_keyboardHandlerAttached) {
        HardwareKeyboard.instance.addHandler(_onKeyEvent);
        _keyboardHandlerAttached = true;
      }
      if (!_pasteListenerAttached) {
        ClipboardEvents.instance?.registerPasteEventListener(_onPasteEvent);
        _pasteListenerAttached = true;
      }
    } else {
      if (_keyboardHandlerAttached) {
        HardwareKeyboard.instance.removeHandler(_onKeyEvent);
        _keyboardHandlerAttached = false;
      }
      if (_pasteListenerAttached) {
        ClipboardEvents.instance?.unregisterPasteEventListener(_onPasteEvent);
        _pasteListenerAttached = false;
      }
    }
  }

  bool _onKeyEvent(KeyEvent event) {
    if (event is! KeyDownEvent) return false;

    if (HardwareKeyboard.instance.isControlPressed &&
        event.logicalKey == LogicalKeyboardKey.keyV) {
      final Future<ClipboardReader>? reading = readClipboard();
      if (reading == null) {
        DebugConsole.debug('Clipboard is null');
        return false;
      }

      // Reading the clipboard can outlast the call the paste started in.
      final int generation = chatStateController.callGeneration;
      unawaited(reading.then(
        (ClipboardReader reader) => handlePaste(reader, generation: generation),
        onError: (Object error) {
          DebugConsole.error('Failed to read the clipboard: $error');
        },
      ));
      return true;
    }

    return false;
  }

  /// The image formats a paste accepts, with the extension each one gets.
  static const Map<DataFormat, String> _imageExtensions = {
    Formats.png: 'png',
    Formats.jpeg: 'jpg',
    Formats.gif: 'gif',
    Formats.webp: 'webp',
    Formats.bmp: 'bmp',
    Formats.tiff: 'tiff',
  };

  /// Adds the images on [reader] to the composer of call [generation], the
  /// call in which the paste was made.
  Future<void> handlePaste(
    ClipboardReader reader, {
    required int generation,
  }) async {
    bool allFit = true;
    for (final item in reader.items) {
      try {
        allFit = await _pasteImage(item, generation) && allFit;
      } catch (e) {
        DebugConsole.error('Failed to process clipboard item: $e');
        // Continue to next item instead of failing completely
      }
    }
    if (!allFit) _showDraftFull(generation);
  }

  /// Attaches [item] when it is an image. Applications offer one image in
  /// several formats, so the first that can be read is the only one taken.
  /// Returns false when it does not fit in the message.
  Future<bool> _pasteImage(ClipboardDataReader item, int generation) async {
    final suggestedName = await item.getSuggestedName();
    for (final format in item.getFormats(_imageExtensions.keys.toList())) {
      final name = suggestedName != null && suggestedName.isNotEmpty
          ? suggestedName
          : 'pasted-image.${_imageExtensions[format]}';
      try {
        final bool? fits = await item.readFile(
          format as FileFormat,
          (file) => chatStateController.addAttachment(
            name,
            file.getStream,
            generation: generation,
            size: file.fileSize,
          ),
        );
        if (fits != null) return fits;
      } catch (e) {
        DebugConsole.error('Failed to read clipboard file format $format: $e');
        // Continue to next format instead of failing completely
      }
    }
    return true;
  }
}
