/// Saves received files and the custom ringtone, per platform.
library;

export 'file_name.dart';
export 'file_utils_web.dart' if (dart.library.io) 'file_utils_native.dart';
