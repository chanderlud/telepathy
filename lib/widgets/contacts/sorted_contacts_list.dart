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

  /// Connected contacts lead, then the ones that are connecting. Two connected
  /// statuses are never equal, because each has its own address.
  static int _rank(SessionStatus status) => switch (status) {
        SessionStatus_Connected() => 0,
        SessionStatus_Connecting() => 1,
        SessionStatus_Inactive() || SessionStatus_Unknown() => 2,
      };

  List<Contact> _sortContacts(
      ProfilesController profilesController, StateController stateController) {
    final List<Contact> contacts = profilesController.contacts.values.toList();

    contacts.sort((a, b) {
      final int byStatus = _rank(stateController.sessionStatus(a))
          .compareTo(_rank(stateController.sessionStatus(b)));
      return byStatus != 0 ? byStatus : a.nickname().compareTo(b.nickname());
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
