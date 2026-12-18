"""Explicit, deterministic NPC roster lifecycle transitions.

Apply these transitions from inside a PopulationTickTransactionCoordinator
operation. The roster checkpoint participant then makes births and retirements
atomic with the rest of the population tick and can undo them on rollback.
"""
from __future__ import annotations

from collections.abc import MutableMapping
from dataclasses import dataclass

from .model import NPC
from .npc_save_state import NPCStateSnapshot


@dataclass(frozen=True)
class NPCBirth:
    """A new NPC represented by its canonical, validated state snapshot."""

    state: NPCStateSnapshot

    def __post_init__(self) -> None:
        if not isinstance(self.state, NPCStateSnapshot):
            raise TypeError("NPC birth state must be an NPCStateSnapshot")


@dataclass(frozen=True)
class NPCRetirement:
    """Retire an active NPC from the simulation roster."""

    entity_id: str

    def __post_init__(self) -> None:
        if not isinstance(self.entity_id, str) or not self.entity_id.strip():
            raise ValueError("retired entity_id must be non-empty text")


@dataclass(frozen=True)
class NPCRosterTransition:
    """A deterministic set of births and retirements at one tick boundary."""

    births: tuple[NPCBirth, ...] = ()
    retirements: tuple[NPCRetirement, ...] = ()
    expected_active_ids: tuple[str, ...] | None = None

    def __post_init__(self) -> None:
        if not isinstance(self.births, tuple) or any(not isinstance(item, NPCBirth) for item in self.births):
            raise TypeError("births must be a tuple of NPCBirth values")
        if not isinstance(self.retirements, tuple) or any(not isinstance(item, NPCRetirement) for item in self.retirements):
            raise TypeError("retirements must be a tuple of NPCRetirement values")
        if (self.expected_active_ids is not None and (not isinstance(self.expected_active_ids, tuple)
                or any(not isinstance(value, str) or not value.strip() for value in self.expected_active_ids)
                or tuple(sorted(set(self.expected_active_ids))) != self.expected_active_ids)):
            raise ValueError("expected_active_ids must be a unique, sorted tuple of non-empty IDs")
        birth_ids = [item.state.entity_id for item in self.births]
        retirement_ids = [item.entity_id for item in self.retirements]
        if len(birth_ids) != len(set(birth_ids)):
            raise ValueError("NPC birth IDs must be unique")
        if len(retirement_ids) != len(set(retirement_ids)):
            raise ValueError("NPC retirement IDs must be unique")
        if set(birth_ids) & set(retirement_ids):
            raise ValueError("an NPC cannot be born and retired in the same transition")


@dataclass(frozen=True)
class NPCRosterTransitionResult:
    born_ids: tuple[str, ...]
    retired_ids: tuple[str, ...]


def apply_npc_roster_transition(
    roster: MutableMapping[str, NPC],
    transition: NPCRosterTransition,
) -> NPCRosterTransitionResult:
    """Apply validated roster changes without replacing surviving NPC objects.

    Call only while the roster's NPC checkpoint participant is protected by
    the active whole-tick transaction. All preconditions and newborn objects
    are prepared before the first mutation.
    """
    if not isinstance(roster, MutableMapping):
        raise TypeError("roster must be a mutable mapping")
    if not isinstance(transition, NPCRosterTransition):
        raise TypeError("transition must be an NPCRosterTransition")
    if any(
        not isinstance(entity_id, str) or not isinstance(npc, NPC)
        or npc.entity_id != entity_id
        for entity_id, npc in roster.items()
    ):
        raise ValueError("roster must map each NPC entity ID to its matching NPC instance")

    if transition.expected_active_ids is not None and tuple(sorted(roster)) != transition.expected_active_ids:
        raise ValueError("NPC roster does not match the transition expected_active_ids")
    birth_ids = tuple(sorted(item.state.entity_id for item in transition.births))
    retirement_ids = tuple(sorted(item.entity_id for item in transition.retirements))
    if any(entity_id in roster for entity_id in birth_ids):
        raise ValueError("NPC birth cannot reuse an active entity ID")
    if any(entity_id not in roster for entity_id in retirement_ids):
        raise ValueError("NPC retirement must reference an active entity")

    newborns = {
        item.state.entity_id: item.state.restore()
        for item in sorted(transition.births, key=lambda value: value.state.entity_id)
    }
    for entity_id in retirement_ids:
        del roster[entity_id]
    for entity_id in birth_ids:
        roster[entity_id] = newborns[entity_id]
    return NPCRosterTransitionResult(born_ids=birth_ids, retired_ids=retirement_ids)
