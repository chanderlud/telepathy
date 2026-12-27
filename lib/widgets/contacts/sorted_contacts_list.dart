import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';
import 'package:telepathy/controllers/index.dart';
import 'package:telepathy/core/rust/types.dart';
import 'package:telepathy/widgets/contacts/contacts_list.dart';

/// Caches the sorted contacts, because [StateController] notifies far more
/// often than their order changes.
class SortedContactsList extends StatefulWidget {
  const SortedContactsList({super.key});

  @override
  State<SortedContactsList> createState() => _SortedContactsListState();
}

class _SortedContactsListState extends State<SortedContactsList> {
  List<Contact>? _cachedSortedContacts;
  int? _previousContactsHashCode;
  int? _previousSessionsHashCode;

  List<Contact> _sortContacts(
      ProfilesController profilesController, StateController stateController) {
    final List<Contact> contacts = profilesController.contacts.values.toList();

    contacts.sort((a, b) {
      final SessionStatus aStatus = stateController.sessionStatus(a);
      final SessionStatus bStatus = stateController.sessionStatus(b);

      if (aStatus == bStatus) {
        return a.nickname().compareTo(b.nickname());
      } else if (aStatus.runtimeType == SessionStatus_Connected) {
        return -1;
      } else if (bStatus.runtimeType == SessionStatus_Connected) {
        return 1;
      } else if (aStatus.runtimeType == SessionStatus_Connecting) {
        return -1;
      } else if (bStatus.runtimeType == SessionStatus_Connecting) {
        return 1;
      } else {
        return 0;
      }
    });

    return contacts;
  }

  int _computeSessionsHash(StateController stateController) {
    return Object.hashAllUnordered(
      stateController.sessions.entries.map(
        (e) => Object.hash(e.key, e.value.runtimeType),
      ),
    );
  }

  void _refreshCacheIfNeeded(
      ProfilesController profilesController, StateController stateController,
      {required bool force}) {
    final int contactsHash = Object.hashAll(
      profilesController.contacts.entries.map(
        (e) => Object.hash(e.key, e.value.nickname()),
      ),
    );
    final int sessionsHash = _computeSessionsHash(stateController);

    final bool contactsChanged = _previousContactsHashCode != contactsHash;
    final bool sessionsChanged = _previousSessionsHashCode != sessionsHash;

    if (force ||
        _cachedSortedContacts == null ||
        contactsChanged ||
        sessionsChanged) {
      _cachedSortedContacts =
          _sortContacts(profilesController, stateController);
      _previousContactsHashCode = contactsHash;
      _previousSessionsHashCode = sessionsHash;
    }
  }

  @override
  Widget build(BuildContext context) {
    final profilesController = context.watch<ProfilesController>();
    final stateController = context.watch<StateController>();

    _refreshCacheIfNeeded(profilesController, stateController, force: false);

    return ContactsList(
      contacts: _cachedSortedContacts ?? const <Contact>[],
      rooms: profilesController.rooms.values.toList(),
    );
  }
}
