import 'dart:js_interop';

@JS('onTelepathyPageExit')
external void _onPageExit(JSFunction leave);

/// Calls [leave] when the user closes the tab or goes to another page in it. The backend
/// can still send what follows from it, but nothing gets a reply any more.
void onPageExit(void Function() leave) => _onPageExit(leave.toJS);
