import unittest

from simreality.model import NPC
from simreality.npc_save_state import NPCStateSnapshot
from simreality.npc_lifecycle import (
    NPCBirth, NPCRetirement, NPCRosterTransition,
    apply_npc_roster_transition,
)


class NPCRosterLifecycleTests(unittest.TestCase):
    def test_transition_births_and_retires_in_stable_order_and_preserves_survivors(self):
        survivor = NPC("survivor")
        retired = NPC("retired")
        roster = {"survivor": survivor, "retired": retired}
        transition = NPCRosterTransition(
            births=(
                NPCBirth(NPCStateSnapshot.capture(NPC("new-b"))),
                NPCBirth(NPCStateSnapshot.capture(NPC("new-a"))),
            ),
            retirements=(NPCRetirement("retired"),),
            expected_active_ids=("retired", "survivor"),
        )

        result = apply_npc_roster_transition(roster, transition)

        self.assertEqual(result.born_ids, ("new-a", "new-b"))
        self.assertEqual(result.retired_ids, ("retired",))
        self.assertEqual(set(roster), {"survivor", "new-a", "new-b"})
        self.assertIs(roster["survivor"], survivor)
        self.assertEqual(roster["new-a"], NPC("new-a"))
        self.assertNotIn("retired", roster)

    def test_invalid_transition_does_not_mutate_roster(self):
        survivor = NPC("survivor")
        roster = {"survivor": survivor}
        before = dict(roster)
        invalid = NPCRosterTransition(
            retirements=(NPCRetirement("missing"),), expected_active_ids=("survivor",),
        )

        with self.assertRaisesRegex(ValueError, "active entity"):
            apply_npc_roster_transition(roster, invalid)

        self.assertEqual(roster, before)
        self.assertIs(roster["survivor"], survivor)

    def test_birth_cannot_reuse_active_id(self):
        roster = {"survivor": NPC("survivor")}
        transition = NPCRosterTransition(
            births=(NPCBirth(NPCStateSnapshot.capture(NPC("survivor"))),),
            expected_active_ids=("survivor",),
        )
        with self.assertRaisesRegex(ValueError, "reuse an active"):
            apply_npc_roster_transition(roster, transition)

    def test_same_id_cannot_be_born_and_retired_in_one_transition(self):
        state = NPCStateSnapshot.capture(NPC("same"))
        with self.assertRaisesRegex(ValueError, "cannot be born and retired"):
            NPCRosterTransition(
                births=(NPCBirth(state),),
                retirements=(NPCRetirement("same"),),
                expected_active_ids=(),
            )


if __name__ == "__main__":
    unittest.main()
