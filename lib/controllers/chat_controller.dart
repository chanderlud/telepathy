import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:path/path.dart' as p;
import 'package:telepathy/app.dart';
import 'package:telepathy/controllers/state_controller.dart';
import 'package:telepathy/core/utils/index.dart';
import 'package:telepathy/core/rust/player.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/models/index.dart';

Future<Uint8List> _readFileBytes(String path) async {
  final file = File(path);
  return await file.readAsBytes();
}

/// A file waiting in the composer: its name, its bytes, and where it was read
/// from when it came from disk.
typedef DraftAttachment = (String, Uint8List, {File? file});

/// A send's claim on the composer. [ChatStateController.beginSend] hands one
/// to the send that takes it, and only that send can end it with
/// [ChatStateController.endSend]. No other code can make one.
final class SendClaim {
  SendClaim._();
}

/// Manages the state of chat messages and attachments.
class ChatStateController extends ChangeNotifier {
  static const int _maxCachedImages = 50;

  /// How much memory the previews may hold. Each keeps the file it shows, which
  /// can be as large as one message.
  static const int _maxCachedImageBytes = 64 * 1024 * 1024;
  static const int _maxMessages = 500;

  /// What one contact can have saved without the user asking, for as long as
  /// the app runs.
  static const int maxAutoSavedFiles = 200;
  static const int maxAutoSavedBytes = 512 * 1024 * 1024;

  /// What each contact has used of that, by contact id. It outlasts the call,
  /// or a contact could call again to start over.
  final Map<String?, ({int files, int bytes})> _autoSaved = {};

  /// a list of messages in the chat
  List<ChatEntry> messages = [];

  /// a list of attachments to be sent with the next message
  List<DraftAttachment> attachments = [];

  /// a flag indicating if the chat is active and should be enabled; once
  /// it is true while a direct call is active
  bool get active => _active;
  bool _active = false;

  /// the input field for the chat
  TextEditingController messageInput = TextEditingController();

  final SoundPlayer soundPlayer;

  /// The calls this chat follows.
  final StateController _calls;

  /// The id of the contact in the direct call that the conversation and
  /// draft belong to, or null outside a direct call.
  String? _callContactId;

  /// Whether a message is with the backend. A second send would hand it
  /// the same draft again, so it waits for the first to finish.
  bool get sending => _claim != null;
  SendClaim? _claim;

  /// Starts a send; null when one is already in flight or the chat is
  /// closed. What comes back ends it with [endSend].
  SendClaim? beginSend() {
    if (_claim != null || !active) return null;
    final SendClaim claim = _claim = SendClaim._();
    notifyListeners();
    return claim;
  }

  /// Ends the send that took [claim], delivered or not. Nothing else
  /// releases a send: a claim that has ended one is spent, and a send that
  /// outlasted its call lost its claim when that call ended.
  void endSend(SendClaim claim) {
    if (_claim != claim) return;
    _claim = null;
    notifyListeners();
  }

  /// Identifies the current call. It changes whenever the chat moves to
  /// another call or to no call, so work that started in one call, such as
  /// a file being picked or a message being sent, can tell whether that
  /// call is still the one on screen. The same contact calling again is a
  /// new call.
  int get callGeneration => _callGeneration;
  int _callGeneration = 0;

  /// Keeps the chat in step with the calls [calls] tracks, for as long as
  /// this controller lives: the chat is [active] during a direct call, and
  /// the conversation, draft and attachments of a call are dropped when it
  /// ends or gives way to a call with someone else. This holds while no chat
  /// panel is built, so nothing written for one contact can reach another.
  ChatStateController(this.soundPlayer, StateController calls)
      : _calls = calls {
    calls.addListener(_followCalls);
    _adoptCall(calls.activeContact?.id());
  }

  void _followCalls() {
    if (_adoptCall(_calls.activeContact?.id())) notifyListeners();
  }

  /// Makes the chat belong to the direct call with [contactId], or to no
  /// call when it is null. Returns whether anything changed.
  bool _adoptCall(String? contactId) {
    final bool callActive = contactId != null;
    if (contactId == _callContactId && active == callActive) return false;
    _callGeneration++;
    _claim = null;
    if (_callContactId != null && contactId != _callContactId) {
      // The call the conversation and draft belong to is over.
      _clear();
    }
    _callContactId = contactId;
    _active = callActive;
    return true;
  }

  /// called when a new chat message is received by the backend
  void messageReceived(ChatMessage message) async {
    final List<(String, Uint8List)> received = message.attachments();
    // A save can outlast the call, and counts for the contact it was for.
    final String? contactId = _callContactId;
    final ChatEntry entry = ChatEntry(message, [
      // Counted before the first save starts, because messages overlap.
      for (final (String name, Uint8List data) in received)
        ChatAttachment(
          sanitizeFileName(name),
          notSaved: !_reserveAutoSave(data.length),
        ),
    ]);
    _addEntry(entry);

    // A save can outlast the call. By then the entry has left the chat, so
    // what is recorded on it reaches nobody.
    for (final (int index, (String name, Uint8List data)) in received.indexed) {
      final ChatAttachment attachment = entry.attachments[index];
      if (attachment.notSaved) continue;
      final File? file = await saveToDownloads(data, name);
      if (file != null) {
        attachment.file = file;
        attachment.name = p.basename(file.path);
        _showPreview(attachment, data);
      } else {
        attachment.notSaved = true;
        _countAutoSave(contactId, files: -1, bytes: -data.length);
      }
    }

    // remove attachment data from memory
    message.clearAttachments();
    notifyListeners();

    // TODO there is no message received sound asset
    // // play the received sound
    // otherSoundHandle = await soundPlayer.play(bytes: await readSeaBytes(''));
  }

  /// adds a file to the list of attachments; a file is dropped when the
  /// chat is not active, or when [generation] is not the call on screen by
  /// the time the file has been read
  Future<void> addAttachmentFile(
    String name,
    File file, {
    required int generation,
  }) async {
    if (kIsWeb) {
      final context = navigatorKey.currentState?.context;
      if (context != null && navigatorKey.currentState!.mounted) {
        showErrorDialog(
          context,
          'Attachments not supported on web',
          'Uploading files from disk is not supported in the web build.',
        );
      }
      return;
    }

    if (!active || generation != _callGeneration) return;

    final lastDot = name.lastIndexOf('.');
    final nowMs = DateTime.now().millisecondsSinceEpoch;

    final String newName;
    if (lastDot == -1) {
      // No extension; keep the original name and append the timestamp suffix.
      newName = '$name-$nowMs';
    } else {
      final fileNameWithoutExtension = name.substring(0, lastDot);
      final fileExtension = name.substring(lastDot);
      newName = '$fileNameWithoutExtension-$nowMs$fileExtension';
    }

    Uint8List bytes;
    try {
      bytes = await compute(_readFileBytes, file.path);
    } catch (e) {
      // Reading can outlast the call the file was picked for, and a file
      // that cannot be read must not interrupt whichever call is on screen.
      if (!active || generation != _callGeneration) return;
      if (navigatorKey.currentState != null &&
          navigatorKey.currentState!.mounted) {
        showErrorDialog(
          navigatorKey.currentState!.context,
          'Failed to load attachment',
          e.toString(),
        );
      }
      return;
    }
    // Reading can outlast the call the file was picked for.
    if (!active || generation != _callGeneration) return;

    attachments.add((newName, bytes, file: file));
    notifyListeners();
  }

  /// adds an attachment from memory to the list of attachments; it is
  /// dropped when the chat is not active or [generation] is not the call on
  /// screen, since picked or pasted data can arrive after the call it was
  /// meant for has ended
  void addAttachmentMemory(
    String name,
    Uint8List data, {
    required int generation,
  }) {
    if (!active || generation != _callGeneration) return;

    final lastDot = name.lastIndexOf('.');
    final nowMs = DateTime.now().millisecondsSinceEpoch;

    final String newName;
    if (lastDot == -1) {
      // No extension; keep the original name and append the timestamp suffix.
      newName = '$name-$nowMs';
    } else {
      final fileNameWithoutExtension = name.substring(0, lastDot);
      final fileExtension = name.substring(lastDot);
      newName = '$fileNameWithoutExtension-$nowMs$fileExtension';
    }

    attachments.add((newName, data, file: null));
    notifyListeners();
  }

  /// Counts a file of [size] bytes against what the contact in this call can
  /// have saved. Returns false when it does not fit.
  bool _reserveAutoSave(int size) {
    final (:int files, :int bytes) =
        _autoSaved[_callContactId] ?? (files: 0, bytes: 0);
    if (files >= maxAutoSavedFiles || bytes + size > maxAutoSavedBytes) {
      return false;
    }
    _countAutoSave(_callContactId, files: 1, bytes: size);
    return true;
  }

  void _countAutoSave(String? contactId,
      {required int files, required int bytes}) {
    final ({int files, int bytes}) used =
        _autoSaved[contactId] ?? (files: 0, bytes: 0);
    _autoSaved[contactId] =
        (files: used.files + files, bytes: used.bytes + bytes);
  }

  /// Adds [entry] to the conversation, which drops its oldest message once
  /// it is full.
  void _addEntry(ChatEntry entry) {
    messages.add(entry);
    if (messages.length > _maxMessages) _dropPreviews(messages.removeAt(0));
  }

  void _dropPreviews(ChatEntry entry) {
    for (final ChatAttachment attachment in entry.attachments) {
      attachment.dropPreview();
    }
  }

  /// Shows [data] in the row of [attachment] when it is an image. The oldest
  /// previews give way once there are too many to keep in memory.
  void _showPreview(ChatAttachment attachment, Uint8List data) {
    if (!isValidImageFormat(attachment.name)) return;
    attachment.preview = Image.memory(
      data,
      fit: BoxFit.contain,
      cacheWidth: 800,
      cacheHeight: 800,
      filterQuality: FilterQuality.medium,
    );
    attachment.previewBytes = data.length;

    int images = 0;
    int bytes = 0;
    for (final ChatEntry entry in messages.reversed) {
      for (final ChatAttachment attachment in entry.attachments.reversed) {
        if (attachment.preview == null) continue;
        images++;
        bytes += attachment.previewBytes;
        if (images > _maxCachedImages || bytes > _maxCachedImageBytes) {
          attachment.dropPreview();
        }
      }
    }
  }

  /// clears the state of the chat
  void clearState() {
    _clear();
    notifyListeners();
  }

  void _clear() {
    messages.forEach(_dropPreviews);
    messages.clear();
    attachments.clear();
    messageInput.clear();
  }

  /// clears the input field and attachments
  void clearInput() {
    messageInput.clear();
    attachments.clear();
    notifyListeners();
  }

  /// Shows [message] in the conversation and clears what it was sent from,
  /// [sentText] and [sentAttachments]. Text typed and files attached since
  /// the send started stay in the composer: the sent text is removed from
  /// the start of the input, leaving what was typed after it.
  void messageSent(
    ChatMessage message, {
    required String sentText,
    required List<DraftAttachment> sentAttachments,
  }) {
    final ChatEntry entry = ChatEntry(message, [
      for (final (String name, _, :File? file) in sentAttachments)
        ChatAttachment(name, file: file),
    ]);
    _addEntry(entry);
    for (final (int index, (_, Uint8List data, file: _))
        in sentAttachments.indexed) {
      _showPreview(entry.attachments[index], data);
    }
    // Attachment names are unique, and the bytes are re-created when the
    // chat panel is rebuilt, so match on the name.
    attachments.removeWhere(
      (DraftAttachment attachment) => sentAttachments
          .any((DraftAttachment sent) => sent.$1 == attachment.$1),
    );
    final String current = messageInput.text;
    if (sentText.isNotEmpty && current.startsWith(sentText)) {
      final String rest = current.substring(sentText.length);
      messageInput.value = TextEditingValue(
        text: rest,
        selection: TextSelection.collapsed(offset: rest.length),
      );
    } else if (current == sentText) {
      messageInput.clear();
    }
    notifyListeners();
  }

  bool isValidImageFormat(String fileName) {
    const validExtensions = [
      'jpg',
      'jpeg',
      'png',
      'gif',
      'bmp',
      'webp',
      'tiff'
    ];
    final extension = fileName.split('.').last.toLowerCase();
    return validExtensions.contains(extension);
  }

  /// removes an attachment before being sent
  void removeAttachment(String name) {
    attachments.removeWhere((attachment) => attachment.$1 == name);
    notifyListeners();
  }

  @override
  void dispose() {
    _calls.removeListener(_followCalls);
    super.dispose();
  }
}
