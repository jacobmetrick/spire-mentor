"""Infer each enemy's hidden move from what the referee shows.

The referee hides ``move_state`` (the id of the move an enemy telegraphs) and
its move machine's ``ai`` state; it shows the telegraphed intents. A search
bot needs the move id: without it the engine rebuilds the enemy AI-less.

A player who watched the fight can work it out, and so can this tracker. It
keeps, per enemy, the moves it inferred so far (the move machine's log), and
on each new telegraph asks the engine which moves can follow the last one
(``peek_intents`` on a board where the enemy stands on that move). The
candidate whose engine-rendered intents equal the shown ones is the move. An
enemy's first move is matched among the moves the catalog marks ``initial``,
then among all its moves.

Where two candidates render identically the first (most likely) is taken and
the call is counted as ambiguous; they telegraph the same thing now, and
the next telegraph usually tells them apart.
"""

from __future__ import annotations

import copy
from collections import Counter
from dataclasses import dataclass, field
from typing import Any

import sts2_rs
from sts2_hint import adapter


def _shown(intents: list[dict[str, Any]] | None) -> list[tuple[str, int | None, int]]:
    """The referee's intents as comparable tuples."""
    out = []
    for it in intents or []:
        kind = str(it.get("type"))
        # The engine has no CardDebuff intent and reads it as Debuff
        # (`state_dict.rs` `parse_intent`): the Queen's opening Puppet
        # Strings (GH #1933).
        kind = "Debuff" if kind == "CardDebuff" else kind
        out.append((kind, it.get("damage"), int(it.get("hits") or 1)))
    return sorted(out, key=repr)


def _rendered(intents: list[dict[str, Any]] | None) -> list[tuple[str, int | None, int]]:
    """The engine's intents in the same shape (damage only for attacks)."""
    out = []
    for it in intents or []:
        kind = str(it.get("kind"))
        dmg = it.get("effective_amount", it.get("amount")) if kind == "Attack" else None
        out.append((kind, dmg, int(it.get("times") or 1)))
    return sorted(out, key=repr)


def _kinds(t: list[tuple[str, int | None, int]]) -> list[str]:
    return sorted(k for k, _, _ in t)


def _distance(rendered: list, shown: list) -> tuple[int, int]:
    """How far the engine's intents are from the shown ones: hit counts that
    differ first, then the damage gap (modifiers move the shown number)."""
    hits = dmg = 0
    for (k, d, h), (k2, d2, h2) in zip(sorted(rendered), sorted(shown), strict=False):
        if k == k2 == "Attack":
            hits += h != h2
            dmg += abs((d or 0) - (d2 or 0))
    return hits, dmg


def _shape(t: list[tuple[str, int | None, int]]) -> list[tuple[str, int]]:
    """Intent kinds with hit counts: what a move fixes, unlike the damage,
    which Strength, Weak and the like move inside a round."""
    return sorted((k, h) for k, _, h in t)


# TestSubject.cs: the form is public through max HP (111/212/313 at
# ToughEnemies) and each form has its own moves; Respawn moves it to the next.
# MULTI_CLAW and PHASE3_LACERATE telegraph the same 11x3, so without the form
# the second form's log runs on into the third.
_FORM_MAX_HP = {"TestSubject": (111, 212, 313)}
_FORM_MOVES = {
    "TestSubject": (
        {"BITE", "SKULL_BASH", "RESPAWN"},
        {"MULTI_CLAW", "RESPAWN"},
        {"PHASE3_LACERATE", "BIG_POUNCE", "BURNING_GROWL", "RESPAWN"},
    )
}


# Moves a monster is forced onto mid-round with SetMoveImmediate (TestSubject.cs
# 171, WaterfallGiant.cs, Queen.cs, ReattachPower.cs:62). The move it had
# rolled stays in its StateLog (MonsterMoveStateMachine.ForceCurrentState logs
# nothing), so the forced move is added after it instead of replacing it.
FORCED_MOVES = {
    "TestSubject": "RESPAWN",
    "WaterfallGiant": "ABOUT_TO_BLOW",
    "Queen": "ENRAGE",
    "DecimillipedeSegment": "DEAD",
}


def _forced(kind: str) -> str | None:
    if kind.startswith("DecimillipedeSegment"):
        kind = "DecimillipedeSegment"  # Front / Middle / Back share the model
    return FORCED_MOVES.get(kind)


def _form_moves(kind: str, enemy: dict[str, Any]) -> set[str] | None:
    hps = _FORM_MAX_HP.get(kind)
    mhp = int(enemy.get("max_hp") or 0)
    if not hps or not mhp:
        return None
    form = min(range(len(hps)), key=lambda k: abs(hps[k] - mhp))
    return _FORM_MOVES[kind][form]


@dataclass
class _Enemy:
    kind: str
    log: list[str] = field(default_factory=list)
    shown: list[tuple[str, int | None, int]] | None = None
    round: int | None = None


@dataclass
class MoveTracker:
    """One per fight. ``infer(obs)`` returns ``[{"move_state", "ai"}]`` per enemy."""

    character: str
    ascension: int
    # The build the referee runs (``GET /v0/info``). Observations do not name
    # it, and the engine would otherwise build the legacy one.
    game_version: str
    enemies: dict[int, _Enemy] = field(default_factory=dict)
    calls: int = 0
    ambiguous: int = 0
    unmatched: int = 0
    overridden: int = 0
    _catalog: dict[str, list[dict[str, Any]]] = field(default_factory=dict, repr=False)

    def _wire(self, obs: dict[str, Any]) -> dict[str, Any]:
        obs = {**obs, "game_version": self.game_version}
        return adapter.translate(obs, character=self.character, ascension=self.ascension)

    def _candidates_after(self, wire: dict[str, Any], i: int, prev: str) -> list[tuple[str, list]]:
        """``[(move id, rendered intents)]`` the engine allows after ``prev``."""
        w = copy.deepcopy(wire)
        w["encounter"][i]["move_state"] = prev
        w["encounter"][i]["intents"] = []
        try:
            peek = sts2_rs.state_from_dict(w).peek_intents()[i]
        except Exception:
            return []
        step1 = [p for p in peek if p.get("step") == 1]
        step1.sort(key=lambda p: -float(p.get("certainty", 0)))
        return [(p["move_id"], _rendered(p.get("intents"))) for p in step1]

    def _moves(self, kind: str) -> list[dict[str, Any]]:
        if kind not in self._catalog:
            self._catalog[kind] = list(
                sts2_rs.monster_moves(kind, self.ascension, self.game_version)
            )
        return self._catalog[kind]

    @staticmethod
    def _expected(mv: dict[str, Any], enc: dict[str, Any]) -> list[tuple[str, int | None, int]]:
        """A catalog move's intents as the view would show them on ``enc``.

        The catalog's damage is the ascension-scaled base; the view's
        carries the enemy's Strength and Weak, both visible in its powers.
        Modifiers on the player's side (Vulnerable) are left out: they
        shift every candidate alike.
        """
        powers = {str(p.get("name")): int(p.get("amount") or 0) for p in enc.get("powers") or []}
        strength, weak = powers.get("STRENGTH", 0), powers.get("WEAK", 0) > 0
        out = []
        for k, d, h in _rendered(mv.get("intents") or []):
            if k == "Attack" and d is not None:
                d = max(0, d + strength)
                d = int(d * 0.75) if weak else d
            out.append((k, d, h))
        return sorted(out, key=repr)

    def _catalog_fit(
        self, kind: str, move: str, shown: list, enc: dict[str, Any]
    ) -> tuple[int, int]:
        """``_distance`` of a catalog move's expected intents to the shown ones."""
        for mv in self._moves(kind):
            if mv["id"] == move and mv.get("intents"):
                return _distance(self._expected(mv, enc), shown)
        return (99, 999)

    def _catalog_match(
        self,
        kind: str,
        shown: list,
        enc: dict[str, Any],
        *,
        prev: str | None,
        only: set[str] | None = None,
    ) -> str | None:
        """The catalog move closest to the shown intents.

        Ranked by, in order: how many intent kinds differ (the catalog lists
        every intent of a move, so HARDENING_STRIKE's Attack + Defend is told
        from PIERCING_GAZE's lone Attack); whether the move can follow
        ``prev`` (Fogmog's SWIPE_RANDOM follows SWIPE, SWIPE does not);
        hit counts and the damage gap after the enemy's Strength and Weak;
        then, for an opening move, the catalog's ``initial`` mark.
        """
        moves = self._moves(kind)
        if not shown:
            # A move with no intent shows nothing: the Battleworn Dummy's
            # only move, NOTHING_MOVE (GH #1933). Without it the dummy is
            # rebuilt AI-less, rolling the stand-in Attack 5.
            quiet = [mv["id"] for mv in moves if not mv.get("intents")]
            return quiet[0] if len(quiet) == 1 else None
        after = next((mv.get("next") for mv in moves if mv["id"] == prev), None)
        want = Counter(_kinds(shown))
        best: tuple | None = None
        pick = None
        for order, mv in enumerate(moves):
            if only is not None and mv["id"] not in only:
                continue
            exp = self._expected(mv, enc)
            have = Counter(_kinds(exp))
            if not have & want:
                continue
            kinds_off = sum(((have - want) + (want - have)).values())
            unreachable = bool(after) and mv["id"] not in after
            hits, dmg = _distance(exp, shown)
            not_opening = prev is None and not mv.get("initial")
            score = (kinds_off, unreachable, hits, dmg, not_opening, order)
            if best is None or score < best:
                best, pick = score, mv["id"]
        return pick

    def infer(self, obs: dict[str, Any]) -> list[dict[str, Any]]:
        """Guesses for ``obs["enemies"]``, the living."""
        return self.infer_board(obs)[0]

    def infer_board(self, obs: dict[str, Any]) -> tuple[list[dict[str, Any]], list[dict[str, Any]]]:
        """Guesses for ``obs["enemies"]`` and for ``obs["dead_enemies"]``.

        A dead enemy the host still lists is a corpse that revives (Test
        Subject, Illusion). It telegraphs its revive move, and the engine
        revives it only through that move: a corpse rebuilt with no move
        comes back AI-less, rolling the stand-in Attack 5 (GH #1933).
        """
        wire = self._wire(obs)
        alive = obs.get("enemies") or []
        board = [*alive, *(obs.get("dead_enemies") or [])]
        out = self._infer_all(wire, board, obs.get("round"))
        return out[: len(alive)], out[len(alive) :]

    def _infer_all(
        self, wire: dict[str, Any], board: list[dict[str, Any]], rnd: Any
    ) -> list[dict[str, Any]]:
        # The adapter lays out ``$.encounter`` as the living, then the
        # corpses, both in the order the observation lists them.
        out = []
        for i, e in enumerate(board):
            kind = wire["encounter"][i]["kind"]
            shown = _shown(e.get("intents"))
            # The creature's fight id survives another enemy's death; its
            # board position does not (GH #1651).
            ident = e.get("combat_id", e.get("index", i))
            st = self.enemies.get(ident)
            if st is None or st.kind != kind:
                st = _Enemy(kind)
                self.enemies[ident] = st
            same_round = bool(st.log) and st.round == rnd
            if same_round and st.shown is not None and _shape(st.shown) == _shape(shown):
                # Same kinds and hits: only the damage moved (Strength, Weak,
                # Debilitate). The move stays; re-inferring it from the new
                # damage alone took Thieving Hopper's Thievery for Nab.
                st.shown = shown
            elif not shown and e.get("is_dead", e.get("hp") == 0):
                pass  # a corpse that shows nothing keeps the move it died with
            else:
                # A new round rolled a new move. Inside a round the move
                # stays, but what it shows can change (Weak, Strength, a
                # stun), so it is inferred again in place.
                popped = st.log.pop() if same_round else None
                self.calls += 1
                move = None
                fit: tuple[int, int] | None = None
                enc = wire["encounter"][i]
                allowed = _form_moves(kind, e)
                if st.log and allowed is not None and st.log[-1] not in allowed:
                    # A new form whose Respawn telegraph was never shown.
                    st.log.clear()
                if st.log:
                    cands = self._candidates_after(wire, i, st.log[-1])
                    scored = sorted(
                        (_distance(r, shown), order, m)
                        for order, (m, r) in enumerate(cands)
                        if _kinds(r) == _kinds(shown)
                    )
                    if (
                        len(scored) > 1
                        and scored[0][0] == scored[1][0]
                        and scored[0][2] != scored[1][2]
                    ):
                        self.ambiguous += 1
                    if allowed is not None:
                        scored = [x for x in scored if x[2] in allowed]
                    move = scored[0][2] if scored else None
                    fit = scored[0][0] if scored else None
                    # The engine's forecast walks only the likeliest branch of
                    # a random move choice (The Obscura's PIERCING_GAZE, never
                    # its equally likely HARDENING_STRIKE); when that branch
                    # fits worse than the catalog's closest move, the
                    # catalog's wins.
                    alt = self._catalog_match(kind, shown, enc, prev=st.log[-1], only=allowed)
                    if alt is not None:
                        alt_fit = self._catalog_fit(kind, alt, shown, enc)
                        if move is None or alt_fit < scored[0][0]:
                            move, fit = alt, alt_fit
                if move is None:
                    move = self._catalog_match(kind, shown, enc, prev=None, only=allowed)
                    if move is not None:
                        fit = self._catalog_fit(kind, move, shown, enc)
                if move is not None and fit is not None and fit[0] > 0:
                    # The shown hit count rules the move out (Corpse Slug's
                    # WHIP_SLAP hits twice, GLOMP once, whatever the log
                    # predicts): take the catalog move that shows it.
                    alt = self._catalog_match(kind, shown, enc, prev=None, only=allowed)
                    if alt is not None and self._catalog_fit(kind, alt, shown, enc)[0] == 0:
                        self.overridden += 1
                        move = alt
                if move is None:
                    self.unmatched += 1
                else:
                    if (
                        popped is not None
                        and popped != move
                        and (_forced(kind) == move or _is_stun(move))
                    ):
                        # A stun mid-round (CreatureCmd.Stun, Creature.cs:525-545
                        # SetMoveImmediate) logs nothing: the telegraphed move
                        # stays StateLog.Last(), the stun's follow-up (diag4:
                        # Ravenous dropped Corpse Slug's Glomp from the log).
                        st.log.append(popped)
                    st.log.append(move)
                st.shown, st.round = shown, rnd
            out.append(
                {
                    "move_state": st.log[-1] if st.log else None,
                    "ai": {"log": list(st.log), "performed_first_move": len(st.log) > 1},
                }
            )
        return out


def _is_stun(move: str) -> bool:
    """A Stun intent's move: the synthetic STUNNED, or a model's own STUN_MOVE
    (Terror Eel, Ceremonial Beast), which the game enters only as that stun."""
    return str(move).upper().removesuffix("_MOVE") in ("STUNNED", "STUN")
