// GENERATED CODE - DO NOT MODIFY BY HAND
// coverage:ignore-file
// ignore_for_file: type=lint
// ignore_for_file: unused_element, deprecated_member_use, deprecated_member_use_from_same_package, use_function_type_syntax_for_parameters, unnecessary_const, avoid_init_to_null, invalid_override_different_default_values_named, prefer_expression_function_bodies, annotate_overrides, invalid_annotation_target, unnecessary_question_mark

part of 'event.dart';

// **************************************************************************
// FreezedGenerator
// **************************************************************************

// dart format off
T _$identity<T>(T value) => value;

/// @nodoc
mixin _$CallState {
  @override
  bool operator ==(Object other) {
    return identical(this, other) ||
        (other.runtimeType == runtimeType && other is CallState);
  }

  @override
  int get hashCode => runtimeType.hashCode;

  @override
  String toString() {
    return 'CallState()';
  }
}

/// @nodoc
class $CallStateCopyWith<$Res> {
  $CallStateCopyWith(CallState _, $Res Function(CallState) __);
}

/// Adds pattern-matching-related methods to [CallState].
extension CallStatePatterns on CallState {
  /// A variant of `map` that fallback to returning `orElse`.
  ///
  /// It is equivalent to doing:
  /// ```dart
  /// switch (sealedClass) {
  ///   case final Subclass value:
  ///     return ...;
  ///   case _:
  ///     return orElse();
  /// }
  /// ```

  @optionalTypeArgs
  TResult maybeMap<TResult extends Object?>({
    TResult Function(CallState_Connected value)? connected,
    TResult Function(CallState_Waiting value)? waiting,
    TResult Function(CallState_RoomJoin value)? roomJoin,
    TResult Function(CallState_RoomLeave value)? roomLeave,
    TResult Function(CallState_CallEnded value)? callEnded,
    required TResult orElse(),
  }) {
    final _that = this;
    switch (_that) {
      case CallState_Connected() when connected != null:
        return connected(_that);
      case CallState_Waiting() when waiting != null:
        return waiting(_that);
      case CallState_RoomJoin() when roomJoin != null:
        return roomJoin(_that);
      case CallState_RoomLeave() when roomLeave != null:
        return roomLeave(_that);
      case CallState_CallEnded() when callEnded != null:
        return callEnded(_that);
      case _:
        return orElse();
    }
  }

  /// A `switch`-like method, using callbacks.
  ///
  /// Callbacks receives the raw object, upcasted.
  /// It is equivalent to doing:
  /// ```dart
  /// switch (sealedClass) {
  ///   case final Subclass value:
  ///     return ...;
  ///   case final Subclass2 value:
  ///     return ...;
  /// }
  /// ```

  @optionalTypeArgs
  TResult map<TResult extends Object?>({
    required TResult Function(CallState_Connected value) connected,
    required TResult Function(CallState_Waiting value) waiting,
    required TResult Function(CallState_RoomJoin value) roomJoin,
    required TResult Function(CallState_RoomLeave value) roomLeave,
    required TResult Function(CallState_CallEnded value) callEnded,
  }) {
    final _that = this;
    switch (_that) {
      case CallState_Connected():
        return connected(_that);
      case CallState_Waiting():
        return waiting(_that);
      case CallState_RoomJoin():
        return roomJoin(_that);
      case CallState_RoomLeave():
        return roomLeave(_that);
      case CallState_CallEnded():
        return callEnded(_that);
    }
  }

  /// A variant of `map` that fallback to returning `null`.
  ///
  /// It is equivalent to doing:
  /// ```dart
  /// switch (sealedClass) {
  ///   case final Subclass value:
  ///     return ...;
  ///   case _:
  ///     return null;
  /// }
  /// ```

  @optionalTypeArgs
  TResult? mapOrNull<TResult extends Object?>({
    TResult? Function(CallState_Connected value)? connected,
    TResult? Function(CallState_Waiting value)? waiting,
    TResult? Function(CallState_RoomJoin value)? roomJoin,
    TResult? Function(CallState_RoomLeave value)? roomLeave,
    TResult? Function(CallState_CallEnded value)? callEnded,
  }) {
    final _that = this;
    switch (_that) {
      case CallState_Connected() when connected != null:
        return connected(_that);
      case CallState_Waiting() when waiting != null:
        return waiting(_that);
      case CallState_RoomJoin() when roomJoin != null:
        return roomJoin(_that);
      case CallState_RoomLeave() when roomLeave != null:
        return roomLeave(_that);
      case CallState_CallEnded() when callEnded != null:
        return callEnded(_that);
      case _:
        return null;
    }
  }

  /// A variant of `when` that fallback to an `orElse` callback.
  ///
  /// It is equivalent to doing:
  /// ```dart
  /// switch (sealedClass) {
  ///   case Subclass(:final field):
  ///     return ...;
  ///   case _:
  ///     return orElse();
  /// }
  /// ```

  @optionalTypeArgs
  TResult maybeWhen<TResult extends Object?>({
    TResult Function()? connected,
    TResult Function()? waiting,
    TResult Function(String field0)? roomJoin,
    TResult Function(String field0)? roomLeave,
    TResult Function(String field0, bool field1)? callEnded,
    required TResult orElse(),
  }) {
    final _that = this;
    switch (_that) {
      case CallState_Connected() when connected != null:
        return connected();
      case CallState_Waiting() when waiting != null:
        return waiting();
      case CallState_RoomJoin() when roomJoin != null:
        return roomJoin(_that.field0);
      case CallState_RoomLeave() when roomLeave != null:
        return roomLeave(_that.field0);
      case CallState_CallEnded() when callEnded != null:
        return callEnded(_that.field0, _that.field1);
      case _:
        return orElse();
    }
  }

  /// A `switch`-like method, using callbacks.
  ///
  /// As opposed to `map`, this offers destructuring.
  /// It is equivalent to doing:
  /// ```dart
  /// switch (sealedClass) {
  ///   case Subclass(:final field):
  ///     return ...;
  ///   case Subclass2(:final field2):
  ///     return ...;
  /// }
  /// ```

  @optionalTypeArgs
  TResult when<TResult extends Object?>({
    required TResult Function() connected,
    required TResult Function() waiting,
    required TResult Function(String field0) roomJoin,
    required TResult Function(String field0) roomLeave,
    required TResult Function(String field0, bool field1) callEnded,
  }) {
    final _that = this;
    switch (_that) {
      case CallState_Connected():
        return connected();
      case CallState_Waiting():
        return waiting();
      case CallState_RoomJoin():
        return roomJoin(_that.field0);
      case CallState_RoomLeave():
        return roomLeave(_that.field0);
      case CallState_CallEnded():
        return callEnded(_that.field0, _that.field1);
    }
  }

  /// A variant of `when` that fallback to returning `null`
  ///
  /// It is equivalent to doing:
  /// ```dart
  /// switch (sealedClass) {
  ///   case Subclass(:final field):
  ///     return ...;
  ///   case _:
  ///     return null;
  /// }
  /// ```

  @optionalTypeArgs
  TResult? whenOrNull<TResult extends Object?>({
    TResult? Function()? connected,
    TResult? Function()? waiting,
    TResult? Function(String field0)? roomJoin,
    TResult? Function(String field0)? roomLeave,
    TResult? Function(String field0, bool field1)? callEnded,
  }) {
    final _that = this;
    switch (_that) {
      case CallState_Connected() when connected != null:
        return connected();
      case CallState_Waiting() when waiting != null:
        return waiting();
      case CallState_RoomJoin() when roomJoin != null:
        return roomJoin(_that.field0);
      case CallState_RoomLeave() when roomLeave != null:
        return roomLeave(_that.field0);
      case CallState_CallEnded() when callEnded != null:
        return callEnded(_that.field0, _that.field1);
      case _:
        return null;
    }
  }
}

/// @nodoc

class CallState_Connected extends CallState {
  const CallState_Connected() : super._();

  @override
  bool operator ==(Object other) {
    return identical(this, other) ||
        (other.runtimeType == runtimeType && other is CallState_Connected);
  }

  @override
  int get hashCode => runtimeType.hashCode;

  @override
  String toString() {
    return 'CallState.connected()';
  }
}

/// @nodoc

class CallState_Waiting extends CallState {
  const CallState_Waiting() : super._();

  @override
  bool operator ==(Object other) {
    return identical(this, other) ||
        (other.runtimeType == runtimeType && other is CallState_Waiting);
  }

  @override
  int get hashCode => runtimeType.hashCode;

  @override
  String toString() {
    return 'CallState.waiting()';
  }
}

/// @nodoc

class CallState_RoomJoin extends CallState {
  const CallState_RoomJoin(this.field0) : super._();

  final String field0;

  /// Create a copy of CallState
  /// with the given fields replaced by the non-null parameter values.
  @JsonKey(includeFromJson: false, includeToJson: false)
  @pragma('vm:prefer-inline')
  $CallState_RoomJoinCopyWith<CallState_RoomJoin> get copyWith =>
      _$CallState_RoomJoinCopyWithImpl<CallState_RoomJoin>(this, _$identity);

  @override
  bool operator ==(Object other) {
    return identical(this, other) ||
        (other.runtimeType == runtimeType &&
            other is CallState_RoomJoin &&
            (identical(other.field0, field0) || other.field0 == field0));
  }

  @override
  int get hashCode => Object.hash(runtimeType, field0);

  @override
  String toString() {
    return 'CallState.roomJoin(field0: $field0)';
  }
}

/// @nodoc
abstract mixin class $CallState_RoomJoinCopyWith<$Res>
    implements $CallStateCopyWith<$Res> {
  factory $CallState_RoomJoinCopyWith(
          CallState_RoomJoin value, $Res Function(CallState_RoomJoin) _then) =
      _$CallState_RoomJoinCopyWithImpl;
  @useResult
  $Res call({String field0});
}

/// @nodoc
class _$CallState_RoomJoinCopyWithImpl<$Res>
    implements $CallState_RoomJoinCopyWith<$Res> {
  _$CallState_RoomJoinCopyWithImpl(this._self, this._then);

  final CallState_RoomJoin _self;
  final $Res Function(CallState_RoomJoin) _then;

  /// Create a copy of CallState
  /// with the given fields replaced by the non-null parameter values.
  @pragma('vm:prefer-inline')
  $Res call({
    Object? field0 = null,
  }) {
    return _then(CallState_RoomJoin(
      null == field0
          ? _self.field0
          : field0 // ignore: cast_nullable_to_non_nullable
              as String,
    ));
  }
}

/// @nodoc

class CallState_RoomLeave extends CallState {
  const CallState_RoomLeave(this.field0) : super._();

  final String field0;

  /// Create a copy of CallState
  /// with the given fields replaced by the non-null parameter values.
  @JsonKey(includeFromJson: false, includeToJson: false)
  @pragma('vm:prefer-inline')
  $CallState_RoomLeaveCopyWith<CallState_RoomLeave> get copyWith =>
      _$CallState_RoomLeaveCopyWithImpl<CallState_RoomLeave>(this, _$identity);

  @override
  bool operator ==(Object other) {
    return identical(this, other) ||
        (other.runtimeType == runtimeType &&
            other is CallState_RoomLeave &&
            (identical(other.field0, field0) || other.field0 == field0));
  }

  @override
  int get hashCode => Object.hash(runtimeType, field0);

  @override
  String toString() {
    return 'CallState.roomLeave(field0: $field0)';
  }
}

/// @nodoc
abstract mixin class $CallState_RoomLeaveCopyWith<$Res>
    implements $CallStateCopyWith<$Res> {
  factory $CallState_RoomLeaveCopyWith(
          CallState_RoomLeave value, $Res Function(CallState_RoomLeave) _then) =
      _$CallState_RoomLeaveCopyWithImpl;
  @useResult
  $Res call({String field0});
}

/// @nodoc
class _$CallState_RoomLeaveCopyWithImpl<$Res>
    implements $CallState_RoomLeaveCopyWith<$Res> {
  _$CallState_RoomLeaveCopyWithImpl(this._self, this._then);

  final CallState_RoomLeave _self;
  final $Res Function(CallState_RoomLeave) _then;

  /// Create a copy of CallState
  /// with the given fields replaced by the non-null parameter values.
  @pragma('vm:prefer-inline')
  $Res call({
    Object? field0 = null,
  }) {
    return _then(CallState_RoomLeave(
      null == field0
          ? _self.field0
          : field0 // ignore: cast_nullable_to_non_nullable
              as String,
    ));
  }
}

/// @nodoc

class CallState_CallEnded extends CallState {
  const CallState_CallEnded(this.field0, this.field1) : super._();

  final String field0;
  final bool field1;

  /// Create a copy of CallState
  /// with the given fields replaced by the non-null parameter values.
  @JsonKey(includeFromJson: false, includeToJson: false)
  @pragma('vm:prefer-inline')
  $CallState_CallEndedCopyWith<CallState_CallEnded> get copyWith =>
      _$CallState_CallEndedCopyWithImpl<CallState_CallEnded>(this, _$identity);

  @override
  bool operator ==(Object other) {
    return identical(this, other) ||
        (other.runtimeType == runtimeType &&
            other is CallState_CallEnded &&
            (identical(other.field0, field0) || other.field0 == field0) &&
            (identical(other.field1, field1) || other.field1 == field1));
  }

  @override
  int get hashCode => Object.hash(runtimeType, field0, field1);

  @override
  String toString() {
    return 'CallState.callEnded(field0: $field0, field1: $field1)';
  }
}

/// @nodoc
abstract mixin class $CallState_CallEndedCopyWith<$Res>
    implements $CallStateCopyWith<$Res> {
  factory $CallState_CallEndedCopyWith(
          CallState_CallEnded value, $Res Function(CallState_CallEnded) _then) =
      _$CallState_CallEndedCopyWithImpl;
  @useResult
  $Res call({String field0, bool field1});
}

/// @nodoc
class _$CallState_CallEndedCopyWithImpl<$Res>
    implements $CallState_CallEndedCopyWith<$Res> {
  _$CallState_CallEndedCopyWithImpl(this._self, this._then);

  final CallState_CallEnded _self;
  final $Res Function(CallState_CallEnded) _then;

  /// Create a copy of CallState
  /// with the given fields replaced by the non-null parameter values.
  @pragma('vm:prefer-inline')
  $Res call({
    Object? field0 = null,
    Object? field1 = null,
  }) {
    return _then(CallState_CallEnded(
      null == field0
          ? _self.field0
          : field0 // ignore: cast_nullable_to_non_nullable
              as String,
      null == field1
          ? _self.field1
          : field1 // ignore: cast_nullable_to_non_nullable
              as bool,
    ));
  }
}

/// @nodoc
mixin _$CoreEvent {
  @override
  bool operator ==(Object other) {
    return identical(this, other) ||
        (other.runtimeType == runtimeType && other is CoreEvent);
  }

  @override
  int get hashCode => runtimeType.hashCode;

  @override
  String toString() {
    return 'CoreEvent()';
  }
}

/// @nodoc
class $CoreEventCopyWith<$Res> {
  $CoreEventCopyWith(CoreEvent _, $Res Function(CoreEvent) __);
}

/// Adds pattern-matching-related methods to [CoreEvent].
extension CoreEventPatterns on CoreEvent {
  /// A variant of `map` that fallback to returning `orElse`.
  ///
  /// It is equivalent to doing:
  /// ```dart
  /// switch (sealedClass) {
  ///   case final Subclass value:
  ///     return ...;
  ///   case _:
  ///     return orElse();
  /// }
  /// ```

  @optionalTypeArgs
  TResult maybeMap<TResult extends Object?>({
    TResult Function(CoreEvent_Manager value)? manager,
    TResult Function(CoreEvent_Session value)? session,
    TResult Function(CoreEvent_Call value)? call,
    TResult Function(CoreEvent_IncomingCall value)? incomingCall,
    TResult Function(CoreEvent_IncomingCallClosed value)? incomingCallClosed,
    TResult Function(CoreEvent_Chat value)? chat,
    TResult Function(CoreEvent_Video value)? video,
    TResult Function(CoreEvent_Statistics value)? statistics,
    required TResult orElse(),
  }) {
    final _that = this;
    switch (_that) {
      case CoreEvent_Manager() when manager != null:
        return manager(_that);
      case CoreEvent_Session() when session != null:
        return session(_that);
      case CoreEvent_Call() when call != null:
        return call(_that);
      case CoreEvent_IncomingCall() when incomingCall != null:
        return incomingCall(_that);
      case CoreEvent_IncomingCallClosed() when incomingCallClosed != null:
        return incomingCallClosed(_that);
      case CoreEvent_Chat() when chat != null:
        return chat(_that);
      case CoreEvent_Video() when video != null:
        return video(_that);
      case CoreEvent_Statistics() when statistics != null:
        return statistics(_that);
      case _:
        return orElse();
    }
  }

  /// A `switch`-like method, using callbacks.
  ///
  /// Callbacks receives the raw object, upcasted.
  /// It is equivalent to doing:
  /// ```dart
  /// switch (sealedClass) {
  ///   case final Subclass value:
  ///     return ...;
  ///   case final Subclass2 value:
  ///     return ...;
  /// }
  /// ```

  @optionalTypeArgs
  TResult map<TResult extends Object?>({
    required TResult Function(CoreEvent_Manager value) manager,
    required TResult Function(CoreEvent_Session value) session,
    required TResult Function(CoreEvent_Call value) call,
    required TResult Function(CoreEvent_IncomingCall value) incomingCall,
    required TResult Function(CoreEvent_IncomingCallClosed value)
        incomingCallClosed,
    required TResult Function(CoreEvent_Chat value) chat,
    required TResult Function(CoreEvent_Video value) video,
    required TResult Function(CoreEvent_Statistics value) statistics,
  }) {
    final _that = this;
    switch (_that) {
      case CoreEvent_Manager():
        return manager(_that);
      case CoreEvent_Session():
        return session(_that);
      case CoreEvent_Call():
        return call(_that);
      case CoreEvent_IncomingCall():
        return incomingCall(_that);
      case CoreEvent_IncomingCallClosed():
        return incomingCallClosed(_that);
      case CoreEvent_Chat():
        return chat(_that);
      case CoreEvent_Video():
        return video(_that);
      case CoreEvent_Statistics():
        return statistics(_that);
    }
  }

  /// A variant of `map` that fallback to returning `null`.
  ///
  /// It is equivalent to doing:
  /// ```dart
  /// switch (sealedClass) {
  ///   case final Subclass value:
  ///     return ...;
  ///   case _:
  ///     return null;
  /// }
  /// ```

  @optionalTypeArgs
  TResult? mapOrNull<TResult extends Object?>({
    TResult? Function(CoreEvent_Manager value)? manager,
    TResult? Function(CoreEvent_Session value)? session,
    TResult? Function(CoreEvent_Call value)? call,
    TResult? Function(CoreEvent_IncomingCall value)? incomingCall,
    TResult? Function(CoreEvent_IncomingCallClosed value)? incomingCallClosed,
    TResult? Function(CoreEvent_Chat value)? chat,
    TResult? Function(CoreEvent_Video value)? video,
    TResult? Function(CoreEvent_Statistics value)? statistics,
  }) {
    final _that = this;
    switch (_that) {
      case CoreEvent_Manager() when manager != null:
        return manager(_that);
      case CoreEvent_Session() when session != null:
        return session(_that);
      case CoreEvent_Call() when call != null:
        return call(_that);
      case CoreEvent_IncomingCall() when incomingCall != null:
        return incomingCall(_that);
      case CoreEvent_IncomingCallClosed() when incomingCallClosed != null:
        return incomingCallClosed(_that);
      case CoreEvent_Chat() when chat != null:
        return chat(_that);
      case CoreEvent_Video() when video != null:
        return video(_that);
      case CoreEvent_Statistics() when statistics != null:
        return statistics(_that);
      case _:
        return null;
    }
  }

  /// A variant of `when` that fallback to an `orElse` callback.
  ///
  /// It is equivalent to doing:
  /// ```dart
  /// switch (sealedClass) {
  ///   case Subclass(:final field):
  ///     return ...;
  ///   case _:
  ///     return orElse();
  /// }
  /// ```

  @optionalTypeArgs
  TResult maybeWhen<TResult extends Object?>({
    TResult Function(ManagerState field0)? manager,
    TResult Function(String peerId, SessionStatus status)? session,
    TResult Function(int callId, CallState state)? call,
    TResult Function(IncomingCall field0)? incomingCall,
    TResult Function(int promptId)? incomingCallClosed,
    TResult Function(ReceivedChat field0)? chat,
    TResult Function(VideoLifecycleEvent field0)? video,
    TResult Function(Statistics field0)? statistics,
    required TResult orElse(),
  }) {
    final _that = this;
    switch (_that) {
      case CoreEvent_Manager() when manager != null:
        return manager(_that.field0);
      case CoreEvent_Session() when session != null:
        return session(_that.peerId, _that.status);
      case CoreEvent_Call() when call != null:
        return call(_that.callId, _that.state);
      case CoreEvent_IncomingCall() when incomingCall != null:
        return incomingCall(_that.field0);
      case CoreEvent_IncomingCallClosed() when incomingCallClosed != null:
        return incomingCallClosed(_that.promptId);
      case CoreEvent_Chat() when chat != null:
        return chat(_that.field0);
      case CoreEvent_Video() when video != null:
        return video(_that.field0);
      case CoreEvent_Statistics() when statistics != null:
        return statistics(_that.field0);
      case _:
        return orElse();
    }
  }

  /// A `switch`-like method, using callbacks.
  ///
  /// As opposed to `map`, this offers destructuring.
  /// It is equivalent to doing:
  /// ```dart
  /// switch (sealedClass) {
  ///   case Subclass(:final field):
  ///     return ...;
  ///   case Subclass2(:final field2):
  ///     return ...;
  /// }
  /// ```

  @optionalTypeArgs
  TResult when<TResult extends Object?>({
    required TResult Function(ManagerState field0) manager,
    required TResult Function(String peerId, SessionStatus status) session,
    required TResult Function(int callId, CallState state) call,
    required TResult Function(IncomingCall field0) incomingCall,
    required TResult Function(int promptId) incomingCallClosed,
    required TResult Function(ReceivedChat field0) chat,
    required TResult Function(VideoLifecycleEvent field0) video,
    required TResult Function(Statistics field0) statistics,
  }) {
    final _that = this;
    switch (_that) {
      case CoreEvent_Manager():
        return manager(_that.field0);
      case CoreEvent_Session():
        return session(_that.peerId, _that.status);
      case CoreEvent_Call():
        return call(_that.callId, _that.state);
      case CoreEvent_IncomingCall():
        return incomingCall(_that.field0);
      case CoreEvent_IncomingCallClosed():
        return incomingCallClosed(_that.promptId);
      case CoreEvent_Chat():
        return chat(_that.field0);
      case CoreEvent_Video():
        return video(_that.field0);
      case CoreEvent_Statistics():
        return statistics(_that.field0);
    }
  }

  /// A variant of `when` that fallback to returning `null`
  ///
  /// It is equivalent to doing:
  /// ```dart
  /// switch (sealedClass) {
  ///   case Subclass(:final field):
  ///     return ...;
  ///   case _:
  ///     return null;
  /// }
  /// ```

  @optionalTypeArgs
  TResult? whenOrNull<TResult extends Object?>({
    TResult? Function(ManagerState field0)? manager,
    TResult? Function(String peerId, SessionStatus status)? session,
    TResult? Function(int callId, CallState state)? call,
    TResult? Function(IncomingCall field0)? incomingCall,
    TResult? Function(int promptId)? incomingCallClosed,
    TResult? Function(ReceivedChat field0)? chat,
    TResult? Function(VideoLifecycleEvent field0)? video,
    TResult? Function(Statistics field0)? statistics,
  }) {
    final _that = this;
    switch (_that) {
      case CoreEvent_Manager() when manager != null:
        return manager(_that.field0);
      case CoreEvent_Session() when session != null:
        return session(_that.peerId, _that.status);
      case CoreEvent_Call() when call != null:
        return call(_that.callId, _that.state);
      case CoreEvent_IncomingCall() when incomingCall != null:
        return incomingCall(_that.field0);
      case CoreEvent_IncomingCallClosed() when incomingCallClosed != null:
        return incomingCallClosed(_that.promptId);
      case CoreEvent_Chat() when chat != null:
        return chat(_that.field0);
      case CoreEvent_Video() when video != null:
        return video(_that.field0);
      case CoreEvent_Statistics() when statistics != null:
        return statistics(_that.field0);
      case _:
        return null;
    }
  }
}

/// @nodoc

class CoreEvent_Manager extends CoreEvent {
  const CoreEvent_Manager(this.field0) : super._();

  final ManagerState field0;

  /// Create a copy of CoreEvent
  /// with the given fields replaced by the non-null parameter values.
  @JsonKey(includeFromJson: false, includeToJson: false)
  @pragma('vm:prefer-inline')
  $CoreEvent_ManagerCopyWith<CoreEvent_Manager> get copyWith =>
      _$CoreEvent_ManagerCopyWithImpl<CoreEvent_Manager>(this, _$identity);

  @override
  bool operator ==(Object other) {
    return identical(this, other) ||
        (other.runtimeType == runtimeType &&
            other is CoreEvent_Manager &&
            (identical(other.field0, field0) || other.field0 == field0));
  }

  @override
  int get hashCode => Object.hash(runtimeType, field0);

  @override
  String toString() {
    return 'CoreEvent.manager(field0: $field0)';
  }
}

/// @nodoc
abstract mixin class $CoreEvent_ManagerCopyWith<$Res>
    implements $CoreEventCopyWith<$Res> {
  factory $CoreEvent_ManagerCopyWith(
          CoreEvent_Manager value, $Res Function(CoreEvent_Manager) _then) =
      _$CoreEvent_ManagerCopyWithImpl;
  @useResult
  $Res call({ManagerState field0});
}

/// @nodoc
class _$CoreEvent_ManagerCopyWithImpl<$Res>
    implements $CoreEvent_ManagerCopyWith<$Res> {
  _$CoreEvent_ManagerCopyWithImpl(this._self, this._then);

  final CoreEvent_Manager _self;
  final $Res Function(CoreEvent_Manager) _then;

  /// Create a copy of CoreEvent
  /// with the given fields replaced by the non-null parameter values.
  @pragma('vm:prefer-inline')
  $Res call({
    Object? field0 = null,
  }) {
    return _then(CoreEvent_Manager(
      null == field0
          ? _self.field0
          : field0 // ignore: cast_nullable_to_non_nullable
              as ManagerState,
    ));
  }
}

/// @nodoc

class CoreEvent_Session extends CoreEvent {
  const CoreEvent_Session({required this.peerId, required this.status})
      : super._();

  final String peerId;
  final SessionStatus status;

  /// Create a copy of CoreEvent
  /// with the given fields replaced by the non-null parameter values.
  @JsonKey(includeFromJson: false, includeToJson: false)
  @pragma('vm:prefer-inline')
  $CoreEvent_SessionCopyWith<CoreEvent_Session> get copyWith =>
      _$CoreEvent_SessionCopyWithImpl<CoreEvent_Session>(this, _$identity);

  @override
  bool operator ==(Object other) {
    return identical(this, other) ||
        (other.runtimeType == runtimeType &&
            other is CoreEvent_Session &&
            (identical(other.peerId, peerId) || other.peerId == peerId) &&
            (identical(other.status, status) || other.status == status));
  }

  @override
  int get hashCode => Object.hash(runtimeType, peerId, status);

  @override
  String toString() {
    return 'CoreEvent.session(peerId: $peerId, status: $status)';
  }
}

/// @nodoc
abstract mixin class $CoreEvent_SessionCopyWith<$Res>
    implements $CoreEventCopyWith<$Res> {
  factory $CoreEvent_SessionCopyWith(
          CoreEvent_Session value, $Res Function(CoreEvent_Session) _then) =
      _$CoreEvent_SessionCopyWithImpl;
  @useResult
  $Res call({String peerId, SessionStatus status});

  $SessionStatusCopyWith<$Res> get status;
}

/// @nodoc
class _$CoreEvent_SessionCopyWithImpl<$Res>
    implements $CoreEvent_SessionCopyWith<$Res> {
  _$CoreEvent_SessionCopyWithImpl(this._self, this._then);

  final CoreEvent_Session _self;
  final $Res Function(CoreEvent_Session) _then;

  /// Create a copy of CoreEvent
  /// with the given fields replaced by the non-null parameter values.
  @pragma('vm:prefer-inline')
  $Res call({
    Object? peerId = null,
    Object? status = null,
  }) {
    return _then(CoreEvent_Session(
      peerId: null == peerId
          ? _self.peerId
          : peerId // ignore: cast_nullable_to_non_nullable
              as String,
      status: null == status
          ? _self.status
          : status // ignore: cast_nullable_to_non_nullable
              as SessionStatus,
    ));
  }

  /// Create a copy of CoreEvent
  /// with the given fields replaced by the non-null parameter values.
  @override
  @pragma('vm:prefer-inline')
  $SessionStatusCopyWith<$Res> get status {
    return $SessionStatusCopyWith<$Res>(_self.status, (value) {
      return _then(_self.copyWith(status: value));
    });
  }
}

/// @nodoc

class CoreEvent_Call extends CoreEvent {
  const CoreEvent_Call({required this.callId, required this.state}) : super._();

  final int callId;
  final CallState state;

  /// Create a copy of CoreEvent
  /// with the given fields replaced by the non-null parameter values.
  @JsonKey(includeFromJson: false, includeToJson: false)
  @pragma('vm:prefer-inline')
  $CoreEvent_CallCopyWith<CoreEvent_Call> get copyWith =>
      _$CoreEvent_CallCopyWithImpl<CoreEvent_Call>(this, _$identity);

  @override
  bool operator ==(Object other) {
    return identical(this, other) ||
        (other.runtimeType == runtimeType &&
            other is CoreEvent_Call &&
            (identical(other.callId, callId) || other.callId == callId) &&
            (identical(other.state, state) || other.state == state));
  }

  @override
  int get hashCode => Object.hash(runtimeType, callId, state);

  @override
  String toString() {
    return 'CoreEvent.call(callId: $callId, state: $state)';
  }
}

/// @nodoc
abstract mixin class $CoreEvent_CallCopyWith<$Res>
    implements $CoreEventCopyWith<$Res> {
  factory $CoreEvent_CallCopyWith(
          CoreEvent_Call value, $Res Function(CoreEvent_Call) _then) =
      _$CoreEvent_CallCopyWithImpl;
  @useResult
  $Res call({int callId, CallState state});

  $CallStateCopyWith<$Res> get state;
}

/// @nodoc
class _$CoreEvent_CallCopyWithImpl<$Res>
    implements $CoreEvent_CallCopyWith<$Res> {
  _$CoreEvent_CallCopyWithImpl(this._self, this._then);

  final CoreEvent_Call _self;
  final $Res Function(CoreEvent_Call) _then;

  /// Create a copy of CoreEvent
  /// with the given fields replaced by the non-null parameter values.
  @pragma('vm:prefer-inline')
  $Res call({
    Object? callId = null,
    Object? state = null,
  }) {
    return _then(CoreEvent_Call(
      callId: null == callId
          ? _self.callId
          : callId // ignore: cast_nullable_to_non_nullable
              as int,
      state: null == state
          ? _self.state
          : state // ignore: cast_nullable_to_non_nullable
              as CallState,
    ));
  }

  /// Create a copy of CoreEvent
  /// with the given fields replaced by the non-null parameter values.
  @override
  @pragma('vm:prefer-inline')
  $CallStateCopyWith<$Res> get state {
    return $CallStateCopyWith<$Res>(_self.state, (value) {
      return _then(_self.copyWith(state: value));
    });
  }
}

/// @nodoc

class CoreEvent_IncomingCall extends CoreEvent {
  const CoreEvent_IncomingCall(this.field0) : super._();

  final IncomingCall field0;

  /// Create a copy of CoreEvent
  /// with the given fields replaced by the non-null parameter values.
  @JsonKey(includeFromJson: false, includeToJson: false)
  @pragma('vm:prefer-inline')
  $CoreEvent_IncomingCallCopyWith<CoreEvent_IncomingCall> get copyWith =>
      _$CoreEvent_IncomingCallCopyWithImpl<CoreEvent_IncomingCall>(
          this, _$identity);

  @override
  bool operator ==(Object other) {
    return identical(this, other) ||
        (other.runtimeType == runtimeType &&
            other is CoreEvent_IncomingCall &&
            (identical(other.field0, field0) || other.field0 == field0));
  }

  @override
  int get hashCode => Object.hash(runtimeType, field0);

  @override
  String toString() {
    return 'CoreEvent.incomingCall(field0: $field0)';
  }
}

/// @nodoc
abstract mixin class $CoreEvent_IncomingCallCopyWith<$Res>
    implements $CoreEventCopyWith<$Res> {
  factory $CoreEvent_IncomingCallCopyWith(CoreEvent_IncomingCall value,
          $Res Function(CoreEvent_IncomingCall) _then) =
      _$CoreEvent_IncomingCallCopyWithImpl;
  @useResult
  $Res call({IncomingCall field0});
}

/// @nodoc
class _$CoreEvent_IncomingCallCopyWithImpl<$Res>
    implements $CoreEvent_IncomingCallCopyWith<$Res> {
  _$CoreEvent_IncomingCallCopyWithImpl(this._self, this._then);

  final CoreEvent_IncomingCall _self;
  final $Res Function(CoreEvent_IncomingCall) _then;

  /// Create a copy of CoreEvent
  /// with the given fields replaced by the non-null parameter values.
  @pragma('vm:prefer-inline')
  $Res call({
    Object? field0 = null,
  }) {
    return _then(CoreEvent_IncomingCall(
      null == field0
          ? _self.field0
          : field0 // ignore: cast_nullable_to_non_nullable
              as IncomingCall,
    ));
  }
}

/// @nodoc

class CoreEvent_IncomingCallClosed extends CoreEvent {
  const CoreEvent_IncomingCallClosed({required this.promptId}) : super._();

  final int promptId;

  /// Create a copy of CoreEvent
  /// with the given fields replaced by the non-null parameter values.
  @JsonKey(includeFromJson: false, includeToJson: false)
  @pragma('vm:prefer-inline')
  $CoreEvent_IncomingCallClosedCopyWith<CoreEvent_IncomingCallClosed>
      get copyWith => _$CoreEvent_IncomingCallClosedCopyWithImpl<
          CoreEvent_IncomingCallClosed>(this, _$identity);

  @override
  bool operator ==(Object other) {
    return identical(this, other) ||
        (other.runtimeType == runtimeType &&
            other is CoreEvent_IncomingCallClosed &&
            (identical(other.promptId, promptId) ||
                other.promptId == promptId));
  }

  @override
  int get hashCode => Object.hash(runtimeType, promptId);

  @override
  String toString() {
    return 'CoreEvent.incomingCallClosed(promptId: $promptId)';
  }
}

/// @nodoc
abstract mixin class $CoreEvent_IncomingCallClosedCopyWith<$Res>
    implements $CoreEventCopyWith<$Res> {
  factory $CoreEvent_IncomingCallClosedCopyWith(
          CoreEvent_IncomingCallClosed value,
          $Res Function(CoreEvent_IncomingCallClosed) _then) =
      _$CoreEvent_IncomingCallClosedCopyWithImpl;
  @useResult
  $Res call({int promptId});
}

/// @nodoc
class _$CoreEvent_IncomingCallClosedCopyWithImpl<$Res>
    implements $CoreEvent_IncomingCallClosedCopyWith<$Res> {
  _$CoreEvent_IncomingCallClosedCopyWithImpl(this._self, this._then);

  final CoreEvent_IncomingCallClosed _self;
  final $Res Function(CoreEvent_IncomingCallClosed) _then;

  /// Create a copy of CoreEvent
  /// with the given fields replaced by the non-null parameter values.
  @pragma('vm:prefer-inline')
  $Res call({
    Object? promptId = null,
  }) {
    return _then(CoreEvent_IncomingCallClosed(
      promptId: null == promptId
          ? _self.promptId
          : promptId // ignore: cast_nullable_to_non_nullable
              as int,
    ));
  }
}

/// @nodoc

class CoreEvent_Chat extends CoreEvent {
  const CoreEvent_Chat(this.field0) : super._();

  final ReceivedChat field0;

  /// Create a copy of CoreEvent
  /// with the given fields replaced by the non-null parameter values.
  @JsonKey(includeFromJson: false, includeToJson: false)
  @pragma('vm:prefer-inline')
  $CoreEvent_ChatCopyWith<CoreEvent_Chat> get copyWith =>
      _$CoreEvent_ChatCopyWithImpl<CoreEvent_Chat>(this, _$identity);

  @override
  bool operator ==(Object other) {
    return identical(this, other) ||
        (other.runtimeType == runtimeType &&
            other is CoreEvent_Chat &&
            (identical(other.field0, field0) || other.field0 == field0));
  }

  @override
  int get hashCode => Object.hash(runtimeType, field0);

  @override
  String toString() {
    return 'CoreEvent.chat(field0: $field0)';
  }
}

/// @nodoc
abstract mixin class $CoreEvent_ChatCopyWith<$Res>
    implements $CoreEventCopyWith<$Res> {
  factory $CoreEvent_ChatCopyWith(
          CoreEvent_Chat value, $Res Function(CoreEvent_Chat) _then) =
      _$CoreEvent_ChatCopyWithImpl;
  @useResult
  $Res call({ReceivedChat field0});
}

/// @nodoc
class _$CoreEvent_ChatCopyWithImpl<$Res>
    implements $CoreEvent_ChatCopyWith<$Res> {
  _$CoreEvent_ChatCopyWithImpl(this._self, this._then);

  final CoreEvent_Chat _self;
  final $Res Function(CoreEvent_Chat) _then;

  /// Create a copy of CoreEvent
  /// with the given fields replaced by the non-null parameter values.
  @pragma('vm:prefer-inline')
  $Res call({
    Object? field0 = null,
  }) {
    return _then(CoreEvent_Chat(
      null == field0
          ? _self.field0
          : field0 // ignore: cast_nullable_to_non_nullable
              as ReceivedChat,
    ));
  }
}

/// @nodoc

class CoreEvent_Video extends CoreEvent {
  const CoreEvent_Video(this.field0) : super._();

  final VideoLifecycleEvent field0;

  /// Create a copy of CoreEvent
  /// with the given fields replaced by the non-null parameter values.
  @JsonKey(includeFromJson: false, includeToJson: false)
  @pragma('vm:prefer-inline')
  $CoreEvent_VideoCopyWith<CoreEvent_Video> get copyWith =>
      _$CoreEvent_VideoCopyWithImpl<CoreEvent_Video>(this, _$identity);

  @override
  bool operator ==(Object other) {
    return identical(this, other) ||
        (other.runtimeType == runtimeType &&
            other is CoreEvent_Video &&
            (identical(other.field0, field0) || other.field0 == field0));
  }

  @override
  int get hashCode => Object.hash(runtimeType, field0);

  @override
  String toString() {
    return 'CoreEvent.video(field0: $field0)';
  }
}

/// @nodoc
abstract mixin class $CoreEvent_VideoCopyWith<$Res>
    implements $CoreEventCopyWith<$Res> {
  factory $CoreEvent_VideoCopyWith(
          CoreEvent_Video value, $Res Function(CoreEvent_Video) _then) =
      _$CoreEvent_VideoCopyWithImpl;
  @useResult
  $Res call({VideoLifecycleEvent field0});
}

/// @nodoc
class _$CoreEvent_VideoCopyWithImpl<$Res>
    implements $CoreEvent_VideoCopyWith<$Res> {
  _$CoreEvent_VideoCopyWithImpl(this._self, this._then);

  final CoreEvent_Video _self;
  final $Res Function(CoreEvent_Video) _then;

  /// Create a copy of CoreEvent
  /// with the given fields replaced by the non-null parameter values.
  @pragma('vm:prefer-inline')
  $Res call({
    Object? field0 = null,
  }) {
    return _then(CoreEvent_Video(
      null == field0
          ? _self.field0
          : field0 // ignore: cast_nullable_to_non_nullable
              as VideoLifecycleEvent,
    ));
  }
}

/// @nodoc

class CoreEvent_Statistics extends CoreEvent {
  const CoreEvent_Statistics(this.field0) : super._();

  final Statistics field0;

  /// Create a copy of CoreEvent
  /// with the given fields replaced by the non-null parameter values.
  @JsonKey(includeFromJson: false, includeToJson: false)
  @pragma('vm:prefer-inline')
  $CoreEvent_StatisticsCopyWith<CoreEvent_Statistics> get copyWith =>
      _$CoreEvent_StatisticsCopyWithImpl<CoreEvent_Statistics>(
          this, _$identity);

  @override
  bool operator ==(Object other) {
    return identical(this, other) ||
        (other.runtimeType == runtimeType &&
            other is CoreEvent_Statistics &&
            (identical(other.field0, field0) || other.field0 == field0));
  }

  @override
  int get hashCode => Object.hash(runtimeType, field0);

  @override
  String toString() {
    return 'CoreEvent.statistics(field0: $field0)';
  }
}

/// @nodoc
abstract mixin class $CoreEvent_StatisticsCopyWith<$Res>
    implements $CoreEventCopyWith<$Res> {
  factory $CoreEvent_StatisticsCopyWith(CoreEvent_Statistics value,
          $Res Function(CoreEvent_Statistics) _then) =
      _$CoreEvent_StatisticsCopyWithImpl;
  @useResult
  $Res call({Statistics field0});
}

/// @nodoc
class _$CoreEvent_StatisticsCopyWithImpl<$Res>
    implements $CoreEvent_StatisticsCopyWith<$Res> {
  _$CoreEvent_StatisticsCopyWithImpl(this._self, this._then);

  final CoreEvent_Statistics _self;
  final $Res Function(CoreEvent_Statistics) _then;

  /// Create a copy of CoreEvent
  /// with the given fields replaced by the non-null parameter values.
  @pragma('vm:prefer-inline')
  $Res call({
    Object? field0 = null,
  }) {
    return _then(CoreEvent_Statistics(
      null == field0
          ? _self.field0
          : field0 // ignore: cast_nullable_to_non_nullable
              as Statistics,
    ));
  }
}

/// @nodoc
mixin _$SessionStatus {
  @override
  bool operator ==(Object other) {
    return identical(this, other) ||
        (other.runtimeType == runtimeType && other is SessionStatus);
  }

  @override
  int get hashCode => runtimeType.hashCode;

  @override
  String toString() {
    return 'SessionStatus()';
  }
}

/// @nodoc
class $SessionStatusCopyWith<$Res> {
  $SessionStatusCopyWith(SessionStatus _, $Res Function(SessionStatus) __);
}

/// Adds pattern-matching-related methods to [SessionStatus].
extension SessionStatusPatterns on SessionStatus {
  /// A variant of `map` that fallback to returning `orElse`.
  ///
  /// It is equivalent to doing:
  /// ```dart
  /// switch (sealedClass) {
  ///   case final Subclass value:
  ///     return ...;
  ///   case _:
  ///     return orElse();
  /// }
  /// ```

  @optionalTypeArgs
  TResult maybeMap<TResult extends Object?>({
    TResult Function(SessionStatus_Connecting value)? connecting,
    TResult Function(SessionStatus_Connected value)? connected,
    TResult Function(SessionStatus_Inactive value)? inactive,
    TResult Function(SessionStatus_Unknown value)? unknown,
    required TResult orElse(),
  }) {
    final _that = this;
    switch (_that) {
      case SessionStatus_Connecting() when connecting != null:
        return connecting(_that);
      case SessionStatus_Connected() when connected != null:
        return connected(_that);
      case SessionStatus_Inactive() when inactive != null:
        return inactive(_that);
      case SessionStatus_Unknown() when unknown != null:
        return unknown(_that);
      case _:
        return orElse();
    }
  }

  /// A `switch`-like method, using callbacks.
  ///
  /// Callbacks receives the raw object, upcasted.
  /// It is equivalent to doing:
  /// ```dart
  /// switch (sealedClass) {
  ///   case final Subclass value:
  ///     return ...;
  ///   case final Subclass2 value:
  ///     return ...;
  /// }
  /// ```

  @optionalTypeArgs
  TResult map<TResult extends Object?>({
    required TResult Function(SessionStatus_Connecting value) connecting,
    required TResult Function(SessionStatus_Connected value) connected,
    required TResult Function(SessionStatus_Inactive value) inactive,
    required TResult Function(SessionStatus_Unknown value) unknown,
  }) {
    final _that = this;
    switch (_that) {
      case SessionStatus_Connecting():
        return connecting(_that);
      case SessionStatus_Connected():
        return connected(_that);
      case SessionStatus_Inactive():
        return inactive(_that);
      case SessionStatus_Unknown():
        return unknown(_that);
    }
  }

  /// A variant of `map` that fallback to returning `null`.
  ///
  /// It is equivalent to doing:
  /// ```dart
  /// switch (sealedClass) {
  ///   case final Subclass value:
  ///     return ...;
  ///   case _:
  ///     return null;
  /// }
  /// ```

  @optionalTypeArgs
  TResult? mapOrNull<TResult extends Object?>({
    TResult? Function(SessionStatus_Connecting value)? connecting,
    TResult? Function(SessionStatus_Connected value)? connected,
    TResult? Function(SessionStatus_Inactive value)? inactive,
    TResult? Function(SessionStatus_Unknown value)? unknown,
  }) {
    final _that = this;
    switch (_that) {
      case SessionStatus_Connecting() when connecting != null:
        return connecting(_that);
      case SessionStatus_Connected() when connected != null:
        return connected(_that);
      case SessionStatus_Inactive() when inactive != null:
        return inactive(_that);
      case SessionStatus_Unknown() when unknown != null:
        return unknown(_that);
      case _:
        return null;
    }
  }

  /// A variant of `when` that fallback to an `orElse` callback.
  ///
  /// It is equivalent to doing:
  /// ```dart
  /// switch (sealedClass) {
  ///   case Subclass(:final field):
  ///     return ...;
  ///   case _:
  ///     return orElse();
  /// }
  /// ```

  @optionalTypeArgs
  TResult maybeWhen<TResult extends Object?>({
    TResult Function()? connecting,
    TResult Function(bool relayed, String remoteAddress)? connected,
    TResult Function()? inactive,
    TResult Function()? unknown,
    required TResult orElse(),
  }) {
    final _that = this;
    switch (_that) {
      case SessionStatus_Connecting() when connecting != null:
        return connecting();
      case SessionStatus_Connected() when connected != null:
        return connected(_that.relayed, _that.remoteAddress);
      case SessionStatus_Inactive() when inactive != null:
        return inactive();
      case SessionStatus_Unknown() when unknown != null:
        return unknown();
      case _:
        return orElse();
    }
  }

  /// A `switch`-like method, using callbacks.
  ///
  /// As opposed to `map`, this offers destructuring.
  /// It is equivalent to doing:
  /// ```dart
  /// switch (sealedClass) {
  ///   case Subclass(:final field):
  ///     return ...;
  ///   case Subclass2(:final field2):
  ///     return ...;
  /// }
  /// ```

  @optionalTypeArgs
  TResult when<TResult extends Object?>({
    required TResult Function() connecting,
    required TResult Function(bool relayed, String remoteAddress) connected,
    required TResult Function() inactive,
    required TResult Function() unknown,
  }) {
    final _that = this;
    switch (_that) {
      case SessionStatus_Connecting():
        return connecting();
      case SessionStatus_Connected():
        return connected(_that.relayed, _that.remoteAddress);
      case SessionStatus_Inactive():
        return inactive();
      case SessionStatus_Unknown():
        return unknown();
    }
  }

  /// A variant of `when` that fallback to returning `null`
  ///
  /// It is equivalent to doing:
  /// ```dart
  /// switch (sealedClass) {
  ///   case Subclass(:final field):
  ///     return ...;
  ///   case _:
  ///     return null;
  /// }
  /// ```

  @optionalTypeArgs
  TResult? whenOrNull<TResult extends Object?>({
    TResult? Function()? connecting,
    TResult? Function(bool relayed, String remoteAddress)? connected,
    TResult? Function()? inactive,
    TResult? Function()? unknown,
  }) {
    final _that = this;
    switch (_that) {
      case SessionStatus_Connecting() when connecting != null:
        return connecting();
      case SessionStatus_Connected() when connected != null:
        return connected(_that.relayed, _that.remoteAddress);
      case SessionStatus_Inactive() when inactive != null:
        return inactive();
      case SessionStatus_Unknown() when unknown != null:
        return unknown();
      case _:
        return null;
    }
  }
}

/// @nodoc

class SessionStatus_Connecting extends SessionStatus {
  const SessionStatus_Connecting() : super._();

  @override
  bool operator ==(Object other) {
    return identical(this, other) ||
        (other.runtimeType == runtimeType && other is SessionStatus_Connecting);
  }

  @override
  int get hashCode => runtimeType.hashCode;

  @override
  String toString() {
    return 'SessionStatus.connecting()';
  }
}

/// @nodoc

class SessionStatus_Connected extends SessionStatus {
  const SessionStatus_Connected(
      {required this.relayed, required this.remoteAddress})
      : super._();

  final bool relayed;
  final String remoteAddress;

  /// Create a copy of SessionStatus
  /// with the given fields replaced by the non-null parameter values.
  @JsonKey(includeFromJson: false, includeToJson: false)
  @pragma('vm:prefer-inline')
  $SessionStatus_ConnectedCopyWith<SessionStatus_Connected> get copyWith =>
      _$SessionStatus_ConnectedCopyWithImpl<SessionStatus_Connected>(
          this, _$identity);

  @override
  bool operator ==(Object other) {
    return identical(this, other) ||
        (other.runtimeType == runtimeType &&
            other is SessionStatus_Connected &&
            (identical(other.relayed, relayed) || other.relayed == relayed) &&
            (identical(other.remoteAddress, remoteAddress) ||
                other.remoteAddress == remoteAddress));
  }

  @override
  int get hashCode => Object.hash(runtimeType, relayed, remoteAddress);

  @override
  String toString() {
    return 'SessionStatus.connected(relayed: $relayed, remoteAddress: $remoteAddress)';
  }
}

/// @nodoc
abstract mixin class $SessionStatus_ConnectedCopyWith<$Res>
    implements $SessionStatusCopyWith<$Res> {
  factory $SessionStatus_ConnectedCopyWith(SessionStatus_Connected value,
          $Res Function(SessionStatus_Connected) _then) =
      _$SessionStatus_ConnectedCopyWithImpl;
  @useResult
  $Res call({bool relayed, String remoteAddress});
}

/// @nodoc
class _$SessionStatus_ConnectedCopyWithImpl<$Res>
    implements $SessionStatus_ConnectedCopyWith<$Res> {
  _$SessionStatus_ConnectedCopyWithImpl(this._self, this._then);

  final SessionStatus_Connected _self;
  final $Res Function(SessionStatus_Connected) _then;

  /// Create a copy of SessionStatus
  /// with the given fields replaced by the non-null parameter values.
  @pragma('vm:prefer-inline')
  $Res call({
    Object? relayed = null,
    Object? remoteAddress = null,
  }) {
    return _then(SessionStatus_Connected(
      relayed: null == relayed
          ? _self.relayed
          : relayed // ignore: cast_nullable_to_non_nullable
              as bool,
      remoteAddress: null == remoteAddress
          ? _self.remoteAddress
          : remoteAddress // ignore: cast_nullable_to_non_nullable
              as String,
    ));
  }
}

/// @nodoc

class SessionStatus_Inactive extends SessionStatus {
  const SessionStatus_Inactive() : super._();

  @override
  bool operator ==(Object other) {
    return identical(this, other) ||
        (other.runtimeType == runtimeType && other is SessionStatus_Inactive);
  }

  @override
  int get hashCode => runtimeType.hashCode;

  @override
  String toString() {
    return 'SessionStatus.inactive()';
  }
}

/// @nodoc

class SessionStatus_Unknown extends SessionStatus {
  const SessionStatus_Unknown() : super._();

  @override
  bool operator ==(Object other) {
    return identical(this, other) ||
        (other.runtimeType == runtimeType && other is SessionStatus_Unknown);
  }

  @override
  int get hashCode => runtimeType.hashCode;

  @override
  String toString() {
    return 'SessionStatus.unknown()';
  }
}

// dart format on
