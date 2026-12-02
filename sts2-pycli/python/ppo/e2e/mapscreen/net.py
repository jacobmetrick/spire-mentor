"""Small attention encoder over the stored map/STATE tokens (Gate B arm net).

Tokens: the STATE (RUNCTX) token, the MAPNODE tokens and the OPT_MOVE tokens of
one stored map-decision row. Each token is ``type embedding + room embedding +
Linear(features)``; a tiny transformer encoder mixes them and a per-token head
scores every OPT_MOVE token. Which features reach the net is the *arm*:
``arm_mask`` zeroes the columns an arm does not expose (baseline = all current
features; later arms add columns / tokens and extend ``ARM_FEATURES``).
"""

from __future__ import annotations

from typing import Any

import numpy as np

#: Token type ids (0 = padding).
T_PAD, T_STATE, T_NODE, T_MOVE = 0, 1, 2, 3
N_TYPES = 4
N_ROOMS = 16  # contracts X_ROOM vocabulary width

#: Float feature columns of the unified token vector.
FEATURES: tuple[str, ...] = (
    "HP_ABS", "HP_FRAC", "MAXHP",  # STATE token (swept by edit_hp)
    "N_ROW_OFF", "N_COL", "N_NEXT", "N_PATHS",  # MAPNODE tokens; N_COL also = move col / 6
    "M_ELITE_MIN", "M_ELITE_MAX", "M_REST_MIN", "M_REST_MAX",
    "M_SHOP_MAX", "M_UNKNOWN_MAX", "M_FIGHTS_TO_REST", "M_ROWS_LEFT",
    # R5b: the same eight route aggregates, per MAPNODE token (python-computed).
    "R_ELITE_MIN", "R_ELITE_MAX", "R_REST_MIN", "R_REST_MAX",
    "R_SHOP_MAX", "R_UNKNOWN_MAX", "R_FIGHTS_TO_REST", "R_ROWS_LEFT",
    # Edges arm: child count (/3) + up to 3 children's (dx/6, dy/17), masked slots 0.
    "E_NCHILD", "E_C0_DX", "E_C0_DY", "E_C1_DX", "E_C1_DY", "E_C2_DX", "E_C2_DY",
)  # fmt: skip
N_FEAT = len(FEATURES)

#: arm -> exposed feature names. ``baseline`` is the current encoding.
R5B_FEATURES: tuple[str, ...] = tuple(f for f in FEATURES if f.startswith("R_"))
EDGE_FEATURES: tuple[str, ...] = tuple(f for f in FEATURES if f.startswith("E_"))
_BASE = tuple(f for f in FEATURES if f not in R5B_FEATURES and f not in EDGE_FEATURES)
ARM_FEATURES: dict[str, tuple[str, ...]] = {
    "baseline": _BASE,
    "r5b": _BASE + R5B_FEATURES,  # baseline + per-node route aggregates
    "edges": _BASE + EDGE_FEATURES,  # baseline + explicit child offsets (no R5b)
    "gnn": _BASE,  # baseline node features; aggregation is learned over rec["edges"]
}
#: Arms reserved by the screen's contract; built by later tasks.
PLANNED_ARMS: tuple[str, ...] = ()
#: Arms whose net message-passes over the adjacency (take ``adj`` / ``dest``).
GRAPH_ARMS: tuple[str, ...] = ("gnn",)


def arm_mask(arm: str) -> np.ndarray:
    if arm in ARM_FEATURES:
        names = ARM_FEATURES[arm]
        return np.asarray([f in names for f in FEATURES], np.float32)
    if arm in PLANNED_ARMS:
        raise NotImplementedError(f"arm {arm!r} is built by a later task")
    raise ValueError(f"unknown arm {arm!r}; expected baseline|r5b|edges|gnn")


def make_net(
    arm: str, dim: int = 32, layers: int = 2, heads: int = 4, rounds: int | None = None
) -> Any:
    import torch
    import torch.nn as nn

    mask = torch.from_numpy(arm_mask(arm))
    if arm in GRAPH_ARMS:
        # ``rounds`` is the gnn's message-passing depth; default = ``layers`` (as before).
        return _make_gnn(mask, dim, layers if rounds is None else rounds)

    class MapNet(nn.Module):
        def __init__(self) -> None:
            super().__init__()
            self.register_buffer("mask", mask)
            self.proj = nn.Linear(N_FEAT, dim)
            self.room = nn.Embedding(N_ROOMS, dim)
            self.ttype = nn.Embedding(N_TYPES, dim)
            layer = nn.TransformerEncoderLayer(
                dim, heads, 2 * dim, dropout=0.0, batch_first=True, norm_first=True
            )
            self.enc = nn.TransformerEncoder(layer, layers, enable_nested_tensor=False)
            self.head = nn.Linear(dim, 1)

        def forward(self, x: Any, room: Any, ttype: Any) -> Any:
            """``[B, T]`` per-token scores (read the OPT_MOVE ones)."""
            h = self.proj(x * self.mask) + self.room(room) + self.ttype(ttype)
            h = self.enc(h, src_key_padding_mask=(ttype == T_PAD))
            return self.head(h).squeeze(-1)

    return MapNet()


def _make_gnn(mask: Any, dim: int, rounds: int) -> Any:
    """Message-passing net over the cone DAG, scoring each move by its destination node.

    Directionality: BIDIRECTIONAL with separate weights. Information a node's
    routing value needs (elites / rests / rows left downstream) flows child ->
    parent, so the "from children" channel is the essential one; the "from
    parents" channel adds upstream context (how a node is reached). Mean
    aggregation (degree-normalised) keeps scale independent of fan-in. Residual
    + LayerNorm update, ``rounds`` rounds (the cone is ~15 rows deep; the
    horizon the champion cares about is a few rows, and the net stays small).

    HP: the STATE token has no edges, so its embedding is injected twice: added
    to every node before message passing (HP-aware aggregation) and
    concatenated into the final per-move scorer.
    """
    import torch
    import torch.nn as nn

    class GnnNet(nn.Module):
        graph = True

        def __init__(self) -> None:
            super().__init__()
            self.register_buffer("mask", mask)
            self.proj = nn.Linear(N_FEAT, dim)
            self.room = nn.Embedding(N_ROOMS, dim)
            self.ttype = nn.Embedding(N_TYPES, dim)
            self.hp_in = nn.Linear(dim, dim)
            self.msg_down = nn.ModuleList(
                nn.Linear(dim, dim) for _ in range(rounds)
            )  # from children
            self.msg_up = nn.ModuleList(nn.Linear(dim, dim) for _ in range(rounds))  # from parents
            self.upd = nn.ModuleList(nn.Linear(3 * dim, dim) for _ in range(rounds))
            self.norm = nn.ModuleList(nn.LayerNorm(dim) for _ in range(rounds))
            self.score = nn.Sequential(nn.Linear(3 * dim, dim), nn.GELU(), nn.Linear(dim, 1))

        def forward(self, x: Any, room: Any, ttype: Any, adj: Any, mt: Any, dest: Any) -> Any:
            """``[B, K]`` move scores. ``adj[b, p, c]`` = 1 for a parent->child edge."""
            h0 = self.proj(x * self.mask) + self.room(room) + self.ttype(ttype)
            a = adj.to(h0.dtype)
            n_child = a.sum(2, keepdim=True).clamp(min=1.0)
            n_par = a.sum(1).unsqueeze(-1).clamp(min=1.0)
            state = h0[:, 0]  # STATE token: carries HP
            h = h0 + self.hp_in(state).unsqueeze(1)
            for k in range(len(self.upd)):
                down = (a @ self.msg_down[k](h)) / n_child  # mean over children
                up = (a.transpose(1, 2) @ self.msg_up[k](h)) / n_par  # mean over parents
                h = self.norm[k](h + torch.relu(self.upd[k](torch.cat([h, down, up], -1))))
            take = lambda t, i: t.gather(1, i.unsqueeze(-1).expand(-1, -1, t.shape[-1]))  # noqa: E731
            feat = torch.cat(
                [take(h, dest), take(h0, mt), state.unsqueeze(1).expand(-1, dest.shape[1], -1)], -1
            )
            return self.score(feat).squeeze(-1)

    return GnnNet()
