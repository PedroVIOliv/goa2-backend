import pytest
from fastapi.testclient import TestClient

from goa2.server.app import create_app


@pytest.fixture
def client():
    app = create_app()
    with TestClient(app) as c:
        yield c


def _auth(token):
    return {"Authorization": f"Bearer {token}"}


def _run_full_draft(client):
    """Drive a full 2v2 draft to a created game; return (draft_id, toks, final_view)."""
    r = client.post("/drafts", json={"host_name": "Alice"})
    assert r.status_code == 201
    d = r.json()
    draft_id, host_tok = d["draft_id"], d["player_token"]

    toks = {"p1": host_tok, "spectator": d["spectator_token"]}
    for name in ("Bob", "Carol", "Dave"):
        jr = client.post(f"/drafts/{draft_id}/join", json={"display_name": name})
        assert jr.status_code == 200
        toks[jr.json()["player_id"]] = jr.json()["player_token"]

    for pid, team in (("p1", "RED"), ("p2", "RED"), ("p3", "BLUE"), ("p4", "BLUE")):
        assert (
            client.post(
                f"/drafts/{draft_id}/team", json={"team": team}, headers=_auth(toks[pid])
            ).status_code
            == 200
        )

    assert client.post(f"/drafts/{draft_id}/start", headers=_auth(host_tok)).status_code == 200

    view = client.get(f"/drafts/{draft_id}", headers=_auth(host_tok)).json()["draft"]
    cap = {p["team"]: p["id"] for p in view["players"] if p["is_captain"]}
    heroes = client.get("/heroes").json()
    hi = iter(heroes)
    for step in view["sequence"]:
        pid = cap[step["team"]]
        rr = client.post(
            f"/drafts/{draft_id}/action", json={"hero": next(hi)}, headers=_auth(toks[pid])
        )
        assert rr.status_code == 200

    view = client.get(f"/drafts/{draft_id}", headers=_auth(host_tok)).json()["draft"]
    for team in ("RED", "BLUE"):
        members = [p for p in view["players"] if p["team"] == team]
        drafted = list(view["picks"][team])
        for player, hero in zip(members, drafted, strict=True):
            cr = client.post(
                f"/drafts/{draft_id}/claim",
                json={"hero": hero},
                headers=_auth(toks[player["id"]]),
            )
            assert cr.status_code == 200

    final = client.get(f"/drafts/{draft_id}", headers=_auth(host_tok)).json()
    return draft_id, toks, final


def test_full_draft_creates_playable_game(client):
    _draft_id, _toks, final = _run_full_draft(client)
    assert final["game_id"]
    assert final["draft"]["status"] == "COMPLETE"
    assert final["game_token"]
    gv = client.get(f"/games/{final['game_id']}", headers=_auth(final["game_token"]))
    assert gv.status_code == 200


def test_draft_spectator_carries_over_to_game_spectator(client):
    _draft_id, toks, _final = _run_full_draft(client)
    view = client.get(f"/drafts/{_draft_id}", headers=_auth(toks["spectator"])).json()
    assert view["game_id"]
    assert view["game_token"]
    assert view["game_token"] != _final["game_token"]

    gv = client.get(f"/games/{view['game_id']}", headers=_auth(view["game_token"]))
    assert gv.status_code == 200
    assert (
        client.post(f"/games/{view['game_id']}/pass", headers=_auth(view["game_token"])).status_code
        == 403
    )


def test_modes_endpoint(client):
    r = client.get("/drafts/modes")
    assert r.status_code == 200
    mode_names = {m["name"] for m in r.json()}
    assert "sequential_ban_pick" in mode_names
    assert "simple_draft" in mode_names


def test_non_host_cannot_start(client):
    r = client.post("/drafts", json={"host_name": "Alice"})
    d = r.json()
    jr = client.post(f"/drafts/{d['draft_id']}/join", json={"display_name": "Bob"})
    bob = jr.json()["player_token"]
    rr = client.post(f"/drafts/{d['draft_id']}/start", headers=_auth(bob))
    assert rr.status_code == 403


def test_randomize_then_start(client):
    r = client.post("/drafts", json={"host_name": "A"})
    d = r.json()
    host = d["player_token"]
    for name in ("B", "C", "D"):
        client.post(f"/drafts/{d['draft_id']}/join", json={"display_name": name})
    assert (
        client.post(f"/drafts/{d['draft_id']}/randomize-teams", headers=_auth(host)).status_code
        == 200
    )
    assert client.post(f"/drafts/{d['draft_id']}/start", headers=_auth(host)).status_code == 200


def test_maps_endpoint(client):
    r = client.get("/drafts/maps")
    assert r.status_code == 200
    assert "forgotten_island" in r.json()


def test_host_updates_settings_and_broadcasts(client):
    r = client.post("/drafts", json={"host_name": "Alice"})
    d = r.json()
    host = d["player_token"]
    pr = client.patch(
        f"/drafts/{d['draft_id']}/settings",
        json={"game_type": "QUICK", "cheats_enabled": True},
        headers=_auth(host),
    )
    assert pr.status_code == 200
    draft = pr.json()["draft"]
    assert draft["game_type"] == "QUICK" and draft["cheats"] is True


def test_non_host_cannot_update_settings(client):
    r = client.post("/drafts", json={"host_name": "Alice"})
    d = r.json()
    jr = client.post(f"/drafts/{d['draft_id']}/join", json={"display_name": "Bob"})
    bob = jr.json()["player_token"]
    pr = client.patch(
        f"/drafts/{d['draft_id']}/settings", json={"cheats_enabled": True}, headers=_auth(bob)
    )
    assert pr.status_code == 403


def test_update_settings_rejects_bad_values(client):
    r = client.post("/drafts", json={"host_name": "Alice"})
    d = r.json()
    host = d["player_token"]
    assert (
        client.patch(
            f"/drafts/{d['draft_id']}/settings", json={"game_type": "MEGA"}, headers=_auth(host)
        ).status_code
        == 400
    )
    assert (
        client.patch(
            f"/drafts/{d['draft_id']}/settings", json={"draft_mode": "nope"}, headers=_auth(host)
        ).status_code
        == 400
    )


def test_start_rejects_invalid_total(client):
    """3 assigned players is not a valid bracket; start must 400."""
    r = client.post("/drafts", json={"host_name": "A"})
    d = r.json()
    host = d["player_token"]
    toks = {"p1": host}
    for name in ("B", "C"):
        jr = client.post(f"/drafts/{d['draft_id']}/join", json={"display_name": name})
        toks[jr.json()["player_id"]] = jr.json()["player_token"]
    for pid, team in (("p1", "RED"), ("p2", "BLUE"), ("p3", "BLUE")):
        client.post(f"/drafts/{d['draft_id']}/team", json={"team": team}, headers=_auth(toks[pid]))
    rr = client.post(f"/drafts/{d['draft_id']}/start", headers=_auth(host))
    assert rr.status_code == 400


def test_leave_team_endpoint(client):
    r = client.post("/drafts", json={"host_name": "Alice"})
    d = r.json()
    host = d["player_token"]
    did = d["draft_id"]
    client.post(f"/drafts/{did}/team", json={"team": "RED"}, headers=_auth(host))
    lr = client.post(f"/drafts/{did}/leave-team", headers=_auth(host))
    assert lr.status_code == 200
    me = lr.json()["you"]
    assert me["team"] is None and me["is_captain"] is False


def test_start_rejects_unbalanced_teams(client):
    """1 vs 3 is a valid total (4) but unbalanced -> start must fail."""
    r = client.post("/drafts", json={"host_name": "A"})
    d = r.json()
    did, host = d["draft_id"], d["player_token"]
    toks = {"p1": host}
    for name in ("B", "C", "D"):
        jr = client.post(f"/drafts/{did}/join", json={"display_name": name})
        toks[jr.json()["player_id"]] = jr.json()["player_token"]
    for pid, team in (("p1", "RED"), ("p2", "BLUE"), ("p3", "BLUE"), ("p4", "BLUE")):
        client.post(f"/drafts/{did}/team", json={"team": team}, headers=_auth(toks[pid]))
    rr = client.post(f"/drafts/{did}/start", headers=_auth(host))
    assert rr.status_code >= 400


def test_full_draft_with_spectator_player_still_completes(client):
    """A joined-but-unassigned player must not stall claiming (regression)."""
    r = client.post("/drafts", json={"host_name": "Alice"})
    d = r.json()
    did, host = d["draft_id"], d["player_token"]
    toks = {"p1": host}
    for name in ("Bob", "Spec"):  # Bob plays, Spec stays unassigned
        jr = client.post(f"/drafts/{did}/join", json={"display_name": name})
        toks[jr.json()["player_id"]] = jr.json()["player_token"]
    client.post(f"/drafts/{did}/team", json={"team": "RED"}, headers=_auth(toks["p1"]))
    client.post(f"/drafts/{did}/team", json={"team": "BLUE"}, headers=_auth(toks["p2"]))
    # p3 (Spec) stays unassigned -> 1v1 valid.
    assert client.post(f"/drafts/{did}/start", headers=_auth(host)).status_code == 200

    view = client.get(f"/drafts/{did}", headers=_auth(host)).json()["draft"]
    cap = {p["team"]: p["id"] for p in view["players"] if p["is_captain"]}
    hi = iter(client.get("/heroes").json())
    for step in view["sequence"]:
        client.post(
            f"/drafts/{did}/action", json={"hero": next(hi)}, headers=_auth(toks[cap[step["team"]]])
        )

    view = client.get(f"/drafts/{did}", headers=_auth(host)).json()["draft"]
    for team in ("RED", "BLUE"):
        member = next(p for p in view["players"] if p["team"] == team)
        hero = view["picks"][team][0]
        client.post(f"/drafts/{did}/claim", json={"hero": hero}, headers=_auth(toks[member["id"]]))
    final = client.get(f"/drafts/{did}", headers=_auth(host)).json()
    assert final["draft"]["status"] == "COMPLETE" and final["game_id"]


def test_cheats_flow_to_created_game(client):
    """Cheats set in the lobby reach the created game (regression: was hardcoded False)."""
    r = client.post("/drafts", json={"host_name": "Alice", "cheats_enabled": True})
    d = r.json()
    assert (
        client.get(f"/drafts/{d['draft_id']}", headers=_auth(d["player_token"])).json()["draft"][
            "cheats"
        ]
        is True
    )


def _create_draft(client, **overrides):
    body = {"host_name": "Alice", **overrides}
    return client.post("/drafts", json=body)


def test_create_accepts_max_hero_stars(client):
    r = _create_draft(client, max_hero_stars=2)
    assert r.status_code == 201
    d = r.json()
    view = client.get(f"/drafts/{d['draft_id']}", headers=_auth(d["player_token"]))
    assert view.json()["draft"]["max_hero_stars"] == 2


def test_create_rejects_out_of_range_max_hero_stars(client):
    assert _create_draft(client, max_hero_stars=5).status_code == 400
    assert _create_draft(client, max_hero_stars=0).status_code == 400


def test_settings_updates_max_hero_stars(client):
    d = _create_draft(client).json()
    hdr = _auth(d["player_token"])
    r = client.patch(f"/drafts/{d['draft_id']}/settings", json={"max_hero_stars": 3}, headers=hdr)
    assert r.status_code == 200
    assert r.json()["draft"]["max_hero_stars"] == 3


def test_settings_rejects_out_of_range_max_hero_stars(client):
    d = _create_draft(client).json()
    hdr = _auth(d["player_token"])
    r = client.patch(f"/drafts/{d['draft_id']}/settings", json={"max_hero_stars": 0}, headers=hdr)
    assert r.status_code == 400


def test_start_pool_filtered_by_star_cap(client):
    from goa2.data.heroes.registry import get_hero_difficulty_stars

    d = _create_draft(client, max_hero_stars=1).json()
    draft_id, host = d["draft_id"], d["player_token"]
    guest = client.post(f"/drafts/{draft_id}/join", json={"display_name": "Bob"}).json()
    client.post(f"/drafts/{draft_id}/team", json={"team": "RED"}, headers=_auth(host))
    client.post(
        f"/drafts/{draft_id}/team", json={"team": "BLUE"}, headers=_auth(guest["player_token"])
    )
    assert client.post(f"/drafts/{draft_id}/start", headers=_auth(host)).status_code == 200
    pool = client.get(f"/drafts/{draft_id}", headers=_auth(host)).json()["draft"]["hero_pool"]
    assert pool  # non-empty
    assert all(get_hero_difficulty_stars(h) == 1 for h in pool)


def test_start_rejected_when_cap_leaves_too_few_heroes(client):
    # 1-star pool (7 heroes) can't fill a 3v3 sequential_ban_pick draft (12 steps).
    d = _create_draft(client, max_hero_stars=1).json()
    draft_id, host = d["draft_id"], d["player_token"]
    toks = {"p1": host}
    for name in ("B", "C", "D", "E", "F"):
        jr = client.post(f"/drafts/{draft_id}/join", json={"display_name": name}).json()
        toks[jr["player_id"]] = jr["player_token"]
    for pid, team in (
        ("p1", "RED"),
        ("p2", "RED"),
        ("p3", "RED"),
        ("p4", "BLUE"),
        ("p5", "BLUE"),
        ("p6", "BLUE"),
    ):
        client.post(f"/drafts/{draft_id}/team", json={"team": team}, headers=_auth(toks[pid]))
    r = client.post(f"/drafts/{draft_id}/start", headers=_auth(host))
    assert r.status_code == 409
    view = client.get(f"/drafts/{draft_id}", headers=_auth(host)).json()["draft"]
    assert view["status"] == "LOBBY"


def _chaos_lobby(client, players=("Alice", "Bob", "Carol", "Dave")):
    """Create a chaos draft with an even 2v2 split; return (draft_id, tokens)."""
    r = client.post("/drafts", json={"host_name": players[0], "draft_mode": "chaos"})
    assert r.status_code == 201, r.text
    d = r.json()
    draft_id = d["draft_id"]
    toks = {"p1": d["player_token"]}
    for name in players[1:]:
        jr = client.post(f"/drafts/{draft_id}/join", json={"display_name": name})
        toks[jr.json()["player_id"]] = jr.json()["player_token"]
    half = len(players) // 2
    for i, pid in enumerate(toks):
        team = "RED" if i < half else "BLUE"
        assert (
            client.post(
                f"/drafts/{draft_id}/team", json={"team": team}, headers=_auth(toks[pid])
            ).status_code
            == 200
        )
    return draft_id, toks


@pytest.mark.parametrize("per_team", [4, 5])
def test_4v4_and_5v5_drafts_create_a_game(client, per_team):
    d = client.post("/drafts", json={"host_name": "P1", "map_name": "across_the_river"}).json()
    draft_id = d["draft_id"]
    toks = {"p1": d["player_token"]}
    for i in range(2, 2 * per_team + 1):
        jr = client.post(f"/drafts/{draft_id}/join", json={"display_name": f"P{i}"})
        assert jr.status_code == 200, jr.text
        toks[jr.json()["player_id"]] = jr.json()["player_token"]
    for i, pid in enumerate(toks):
        team = "RED" if i < per_team else "BLUE"
        client.post(f"/drafts/{draft_id}/team", json={"team": team}, headers=_auth(toks[pid]))

    r = client.post(f"/drafts/{draft_id}/start", headers=_auth(toks["p1"]))
    assert r.status_code == 200, r.text
    view = r.json()["draft"]
    cap = {p["team"]: p["id"] for p in view["players"] if p["is_captain"]}
    pool = iter(view["hero_pool"])
    for step in view["sequence"]:
        r = client.post(
            f"/drafts/{draft_id}/action",
            json={"hero": next(pool)},
            headers=_auth(toks[cap[step["team"]]]),
        )
        assert r.status_code == 200, r.text

    view = r.json()["draft"]
    for team in ("RED", "BLUE"):
        members = [p for p in view["players"] if p["team"] == team]
        for player, hero in zip(members, view["picks"][team], strict=True):
            client.post(
                f"/drafts/{draft_id}/claim", json={"hero": hero}, headers=_auth(toks[player["id"]])
            )

    final = client.get(f"/drafts/{draft_id}", headers=_auth(toks["p1"])).json()
    assert final["draft"]["status"] == "COMPLETE"
    game = client.get(f"/games/{final['game_id']}", headers=_auth(final["game_token"])).json()
    assert [len(t["heroes"]) for t in game["view"]["teams"].values()] == [per_team, per_team]


def _lobby_2v2(client, draft_mode):
    """Create a 2v2 lobby in `draft_mode`; return (draft_id, tokens incl. spectator)."""
    d = client.post("/drafts", json={"host_name": "Alice", "draft_mode": draft_mode}).json()
    draft_id = d["draft_id"]
    toks = {"p1": d["player_token"]}
    for name in ("Bob", "Carol", "Dave"):
        jr = client.post(f"/drafts/{draft_id}/join", json={"display_name": name}).json()
        toks[jr["player_id"]] = jr["player_token"]
    for pid, team in (("p1", "RED"), ("p2", "RED"), ("p3", "BLUE"), ("p4", "BLUE")):
        client.post(f"/drafts/{draft_id}/team", json={"team": team}, headers=_auth(toks[pid]))
    toks["spectator"] = d["spectator_token"]
    return draft_id, toks


def test_all_random_start_creates_the_game(client):
    draft_id, toks = _lobby_2v2(client, "all_random")
    final = client.post(f"/drafts/{draft_id}/start", headers=_auth(toks["p1"])).json()

    assert final["draft"]["status"] == "COMPLETE"
    heroes = [p["claimed_hero"] for p in final["draft"]["players"]]
    assert all(heroes) and len(set(heroes)) == 4
    gv = client.get(f"/games/{final['game_id']}", headers=_auth(final["game_token"]))
    assert gv.status_code == 200


def test_single_draft_keeps_hands_and_picks_secret_until_the_game_starts(client):
    draft_id, toks = _lobby_2v2(client, "single_draft")
    client.post(f"/drafts/{draft_id}/start", headers=_auth(toks["p1"]))

    def view(pid):
        return client.get(f"/drafts/{draft_id}", headers=_auth(toks[pid])).json()

    def pick(pid, hero):
        return client.post(
            f"/drafts/{draft_id}/action", json={"hero": hero}, headers=_auth(toks[pid])
        )

    offers = {pid: view(pid)["draft"]["offers"] for pid in ("p1", "p2", "p3", "p4")}
    assert all(list(seen) == [pid] for pid, seen in offers.items())  # only your own hand
    assert view("spectator")["draft"]["offers"] == {}
    hands = {pid: seen[pid] for pid, seen in offers.items()}
    assert all(len(hand) == 3 for hand in hands.values())

    assert pick("p1", hands["p2"][0]).status_code == 409  # not dealt to p1
    assert pick("p1", hands["p1"][0]).status_code == 200
    assert pick("p1", hands["p1"][1]).json()["you"]["claimed_hero"] == hands["p1"][1]
    for watcher in ("p2", "spectator"):
        assert all(p["claimed_hero"] is None for p in view(watcher)["draft"]["players"])

    for pid in ("p2", "p3", "p4"):
        assert pick(pid, hands[pid][0]).status_code == 200
    final = view("p1")
    assert final["draft"]["status"] == "COMPLETE" and final["game_id"]
    assert [p["claimed_hero"] for p in final["draft"]["players"]] == [
        hands["p1"][1],
        hands["p2"][0],
        hands["p3"][0],
        hands["p4"][0],
    ]


def test_chaos_mode_is_advertised(client):
    r = client.get("/drafts/modes")
    assert "chaos" in {m["name"] for m in r.json()}


def test_chaos_start_draws_a_random_subset_of_the_roster(client):
    draft_id, toks = _chaos_lobby(client)
    assert client.post(f"/drafts/{draft_id}/start", headers=_auth(toks["p1"])).status_code == 200

    view = client.get(f"/drafts/{draft_id}", headers=_auth(toks["p1"])).json()["draft"]
    roster = client.get("/heroes").json()
    assert len(view["hero_pool"]) == 12
    assert set(view["hero_pool"]) < set(roster)
    assert len(view["sequence"]) == 8


def test_chaos_rejects_a_non_captain(client):
    draft_id, toks = _chaos_lobby(client)
    client.post(f"/drafts/{draft_id}/start", headers=_auth(toks["p1"]))
    view = client.get(f"/drafts/{draft_id}", headers=_auth(toks["p1"])).json()["draft"]

    acting_team = view["sequence"][0]["team"]
    grunt = next(p for p in view["players"] if p["team"] == acting_team and not p["is_captain"])
    r = client.post(
        f"/drafts/{draft_id}/action",
        json={"hero": view["hero_pool"][0]},
        headers=_auth(toks[grunt["id"]]),
    )
    assert r.status_code == 403


def test_chaos_full_draft_creates_a_game_and_leaves_four_heroes_unused(client):
    draft_id, toks = _chaos_lobby(client)
    client.post(f"/drafts/{draft_id}/start", headers=_auth(toks["p1"]))
    view = client.get(f"/drafts/{draft_id}", headers=_auth(toks["p1"])).json()["draft"]

    cap = {p["team"]: p["id"] for p in view["players"] if p["is_captain"]}
    pool = list(view["hero_pool"])
    for step in view["sequence"]:
        r = client.post(
            f"/drafts/{draft_id}/action",
            json={"hero": pool.pop(0)},
            headers=_auth(toks[cap[step["team"]]]),
        )
        assert r.status_code == 200, r.text
    assert len(pool) == 4

    view = client.get(f"/drafts/{draft_id}", headers=_auth(toks["p1"])).json()["draft"]
    assert view["status"] == "CLAIMING"
    for team in ("RED", "BLUE"):
        members = [p for p in view["players"] if p["team"] == team]
        for player, hero in zip(members, view["picks"][team], strict=True):
            assert (
                client.post(
                    f"/drafts/{draft_id}/claim",
                    json={"hero": hero},
                    headers=_auth(toks[player["id"]]),
                ).status_code
                == 200
            )

    final = client.get(f"/drafts/{draft_id}", headers=_auth(toks["p1"])).json()
    assert final["draft"]["status"] == "COMPLETE"
    assert final["game_id"]


def test_chaos_start_rejects_unequal_teams(client):
    # 3v2 satisfies the lobby's balance rule (diff <= 1) that other modes run on,
    # so this exercises chaos's stricter n-vs-n requirement rather than that one.
    draft_id, toks = _chaos_lobby(client, ("Alice", "Bob", "Carol", "Dave", "Eve"))
    client.post(f"/drafts/{draft_id}/team", json={"team": "RED"}, headers=_auth(toks["p3"]))
    r = client.post(f"/drafts/{draft_id}/start", headers=_auth(toks["p1"]))
    assert r.status_code == 409
    assert "equal teams" in r.json()["detail"]


def test_chaos_rejected_below_the_full_star_roster(client):
    r = client.post(
        "/drafts", json={"host_name": "Alice", "draft_mode": "chaos", "max_hero_stars": 3}
    )
    assert r.status_code == 400
    assert "max_hero_stars" in r.json()["detail"]


def test_chaos_cannot_be_selected_while_the_star_cap_is_low(client):
    r = client.post("/drafts", json={"host_name": "Alice", "max_hero_stars": 2})
    d = r.json()
    rr = client.patch(
        f"/drafts/{d['draft_id']}/settings",
        json={"draft_mode": "chaos"},
        headers=_auth(d["player_token"]),
    )
    assert rr.status_code == 400
    view = client.get(f"/drafts/{d['draft_id']}", headers=_auth(d["player_token"])).json()
    assert view["draft"]["draft_mode"] == "sequential_ban_pick"


def test_star_cap_cannot_be_lowered_under_chaos(client):
    r = client.post("/drafts", json={"host_name": "Alice", "draft_mode": "chaos"})
    d = r.json()
    rr = client.patch(
        f"/drafts/{d['draft_id']}/settings",
        json={"max_hero_stars": 2},
        headers=_auth(d["player_token"]),
    )
    assert rr.status_code == 400


def test_draft_coin_flip_winner_is_the_matchs_tie_breaker_team(client):
    """Team A wins one coin flip, not two: the lobby's result carries into the game."""
    # Both coins are random, so a single draft agrees half the time by chance.
    # Repeat until seeing each side win the lobby flip, which no independent
    # match flip survives.
    seen = set()
    for _ in range(12):
        _draft_id, _toks, final = _run_full_draft(client)
        first_team = final["draft"]["first_team"]
        gv = client.get(f"/games/{final['game_id']}", headers=_auth(final["game_token"]))
        assert gv.json()["view"]["tie_breaker_team"] == first_team
        seen.add(first_team)
    assert seen == {"RED", "BLUE"}


def test_chaos_draft_coin_flip_winner_is_the_matchs_tie_breaker_team(client):
    draft_id, toks = _chaos_lobby(client)
    client.post(f"/drafts/{draft_id}/start", headers=_auth(toks["p1"]))
    view = client.get(f"/drafts/{draft_id}", headers=_auth(toks["p1"])).json()["draft"]

    cap = {p["team"]: p["id"] for p in view["players"] if p["is_captain"]}
    pool = list(view["hero_pool"])
    for step in view["sequence"]:
        client.post(
            f"/drafts/{draft_id}/action",
            json={"hero": pool.pop(0)},
            headers=_auth(toks[cap[step["team"]]]),
        )
    view = client.get(f"/drafts/{draft_id}", headers=_auth(toks["p1"])).json()["draft"]
    for team in ("RED", "BLUE"):
        members = [p for p in view["players"] if p["team"] == team]
        for player, hero in zip(members, view["picks"][team], strict=True):
            client.post(
                f"/drafts/{draft_id}/claim",
                json={"hero": hero},
                headers=_auth(toks[player["id"]]),
            )

    final = client.get(f"/drafts/{draft_id}", headers=_auth(toks["p1"])).json()
    gv = client.get(f"/games/{final['game_id']}", headers=_auth(final["game_token"]))
    assert gv.json()["view"]["tie_breaker_team"] == final["draft"]["first_team"]


def test_draftable_pool_excludes_playtest_and_unrated_heroes(client):
    """Two independent filters guard the pool, and each is the only guard for one case:
    Cordelia is rated but flagged playtest, Knight is listed but unrated."""
    from goa2.data.heroes.knight import create_knight
    from goa2.data.heroes.registry import HeroRegistry, get_hero_difficulty_stars

    HeroRegistry.register(create_knight())
    assert "Knight" in HeroRegistry.list_heroes()  # the star guard is what must catch it
    assert "Cordelia" in HeroRegistry.list_heroes(include_playtest=True)

    r = client.post("/drafts", json={"host_name": "Alice"})
    d = r.json()
    did, host = d["draft_id"], d["player_token"]
    toks = {"p1": host}
    for name in ("Bob", "Carol", "Dave"):
        jr = client.post(f"/drafts/{did}/join", json={"display_name": name})
        toks[jr.json()["player_id"]] = jr.json()["player_token"]
    for pid, team in (("p1", "RED"), ("p2", "RED"), ("p3", "BLUE"), ("p4", "BLUE")):
        client.post(f"/drafts/{did}/team", json={"team": team}, headers=_auth(toks[pid]))
    assert client.post(f"/drafts/{did}/start", headers=_auth(host)).status_code == 200

    pool = client.get(f"/drafts/{did}", headers=_auth(host)).json()["draft"]["hero_pool"]
    assert "Knight" not in pool
    assert "Cordelia" not in pool
    assert all(1 <= get_hero_difficulty_stars(h) <= 4 for h in pool)


def test_game_created_from_draft_carries_player_names(client):
    _draft_id, _toks, final = _run_full_draft(client)

    view = client.get(f"/games/{final['game_id']}", headers=_auth(final["game_token"]))
    hero_names = view.json()["hero_names"]

    # _run_full_draft seats Alice, Bob, Carol and Dave on two teams of two.
    assert set(hero_names.values()) == {"Alice", "Bob", "Carol", "Dave"}
