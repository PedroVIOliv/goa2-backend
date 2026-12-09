"""Grava situações raras que o sorteio quase nunca monta, arrumadas e jogadas pelo motor de referência.

A varredura (`docs/varredura-python.md`, "Regra não conferida") lista linhas de regra que nenhuma
partida sorteada chegou a executar: o Totem da Tali salvando um lacaio, o empurrão por uma casa de
mina, a ação que aborta com o combate já na pilha, a repetição de ação com um efeito que a impede,
o respawn com resposta torta. Aqui o Python joga a partida normalmente até o começo de um turno,
arruma o estado (peças, fichas, mão, efeitos, pelo mesmo caminho dos passos de verdade) **antes da
foto do ponto de retomada** e deixa um jogador dirigido (`Cenario.answer`) fazer as escolhas que
levam à linha; os demais escolhem ao acaso como em `trace_games.py`.

Como em `gravar_empurrao.py`, o arquivo traz `scenario` na cabeça de cada partida: o teste
(`tests/trace.rs`) pula o replay desde o começo e confere os trechos a partir das fotos (estado
inteiro, pedidos, eventos e visões por jogador, decisão a decisão).

`--medir` conta, com `sys.monitoring`, se as linhas que o cenário quer foram executadas (o mesmo
monitor de `cacar_linhas.py`); sem ele só grava. Uma situação que não acerta sai com aviso.

Uso (da raiz do repo, com o Python da referência; `regravar_fixtures.py` o chama):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONHASHSEED=0 PYTHONPATH=$REF/src $REF/.venv/bin/python tools/conferencia/gravar_situacoes.py \\
      --tema protecao --out tests/fixtures/traces/situacoes-protecao.jsonl
  gzip -9 -n -f tests/fixtures/traces/situacoes-protecao.jsonl
"""

import argparse
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import trace_games as tg  # noqa: E402  (ao lado deste arquivo)

canon = tg.canon


# ---- o jogador dirigido ---------------------------------------------------------------------------


class Forced:
    """O `rng` do agente, com a escolha do cenário na frente: `pick` vale uma vez e se apaga."""

    def __init__(self, rng):
        self.rng, self.pick = rng, None

    def random(self):
        # `PRIMARY_SKIP`/`skip_chance`: uma escolha forçada nunca pula, a menos que seja o SKIP.
        if self.pick is None:
            return self.rng.random()
        return 0.0 if self.pick == "SKIP" else 1.0

    def choice(self, seq):
        pick, self.pick = self.pick, None
        if pick is not None:
            for item in seq:
                key = str(item.id) if hasattr(item, "id") else item
                if key == pick or canon(key) == canon(pick):
                    return item
        return self.rng.choice(seq)


class Crooked:
    """Uma resposta que o cenário quer dar fora das opções oferecidas."""

    def __init__(self, value):
        kind = CrookedStr if isinstance(value, str) else CrookedInt if isinstance(value, int) else CrookedValue
        self.value = kind(value)


class CrookedValue(dict):
    """O valor da resposta torta: o validador do `automata` (que só aceita as opções) a deixa passar."""


class CrookedStr(str):
    """O mesmo, para a resposta que é um texto (o id de uma carta)."""


class CrookedInt(int):
    """O mesmo, para a resposta que é um número (a distância de um empurrão)."""


def _let_crooked_pass():
    import automata.runtime.driver as driver
    check = driver._validate_input_selection

    def validate(request, selection, hero_id):
        if not isinstance(selection, (CrookedValue, CrookedStr, CrookedInt)):
            check(request, selection, hero_id)

    driver._validate_input_selection = validate


class DirectedAgent(tg.TraceAgent):
    """O `TraceAgent` com um cenário: arruma o estado antes da foto e dirige as escolhas."""

    scenario = None

    def __init__(self, *args, **kw):
        super().__init__(*args, **kw)
        self.rng = Forced(self.rng)

    def choose_planning(self, state, hero):
        last = self.points[-1]
        arranged = False
        if (state.round, state.turn) != (last["round"], last["turn"]):
            # O primeiro pedido de planejamento do turno: a foto sai logo depois da arrumação.
            arranged = self.scenario.arrange(state)
        self.rng.pick = self.scenario.plan(state, hero)
        decision = super().choose_planning(state, hero)
        if arranged:
            # O trecho que chega a este ponto não se compara com ele: a arrumação não é decisão.
            self.points[-1]["arranged"] = True
        return decision

    def choose_input(self, state, request, **kw):
        pick = self.scenario.answer(state, request)
        if isinstance(pick, Crooked):
            # A resposta torta (fora das opções): o passo a recusa e repete o pedido. O registro
            # leva `crooked` para o teste a entregar ao Rust sem olhar as opções.
            answer = super().choose_input(state, request, **kw)  # só para gravar o pedido
            rec = self.log[-1]
            rec["answer"], rec["crooked"] = pick.value.__class__.__mro__[1](pick.value), True
            return pick.value
        self.rng.pick = pick
        return super().choose_input(state, request, **kw)


tg.TraceAgent = DirectedAgent


# ---- ajudantes de arrumação ------------------------------------------------------------------------


def hero_ids(state):
    return {str(h.id): h for t in state.teams.values() for h in t.heroes}


def team_of(state, hero_id):
    return next(c for c, t in state.teams.items() if any(str(h.id) == hero_id for h in t.heroes))


def hex_dict(h):
    return {"q": h.q, "r": h.r, "s": h.s}


def free_neighbors(state, center, *, exclude=()):
    """Casas vizinhas de `center` no mapa, livres, sem terreno nem ponto de nascimento."""
    out = []
    for h in state.board.get_neighbors(center):
        tile = state.board.tiles.get(h)
        if (tile and not tile.is_terrain and tile.occupant_id is None and h not in exclude
                and state.board.get_spawn_point(h) is None):
            out.append(h)
    return out


def free_hex(state, h):
    tile = state.board.tiles.get(h)
    return bool(tile and not tile.is_terrain and tile.occupant_id is None
                and state.board.get_spawn_point(h) is None)


def zone_hexes(state):
    return {h for z in state.battle_zone_ids() for h in state.board.zones[z].hexes}


def free_line(state, n, *, in_zone=False):
    """Uma casa livre e as `n` casas livres seguidas numa direção a partir dela. Com `in_zone`, todas
    na zona de batalha (um lacaio fora dela volta pelo respawn)."""
    from goa2.domain.hex import Hex
    zone = zone_hexes(state)

    def ok(h):
        return free_hex(state, h) and (not in_zone or h in zone)

    for h0 in sorted(state.board.tiles, key=lambda h: (h.q, h.r)):
        if not ok(h0):
            continue
        for dq, dr in _DIRS:
            line = [Hex(q=h0.q + dq * k, r=h0.r + dr * k, s=-(h0.q + dq * k) - (h0.r + dr * k))
                    for k in range(1, n + 1)]
            if all(ok(x) for x in line):
                return h0, line
    raise RuntimeError("sem linha livre")


def melee_minion(state, team):
    """Um lacaio corpo a corpo do time, no tabuleiro e com pelo menos duas casas livres ao lado."""
    from goa2.domain.models.enums import MinionType
    for m in state.teams[team].minions:
        loc = state.entity_locations.get(m.id)
        if loc is not None and m.type == MinionType.MELEE and len(free_neighbors(state, loc)) >= 2:
            return m, loc
    raise RuntimeError("nenhum lacaio corpo a corpo com espaço")


def run_step(state, step, context, actor):
    """Roda um passo de verdade fora da pilha, com `actor` como quem age (e o devolve a `None`)."""
    state.current_actor_id = actor
    try:
        return step.resolve(state, context)
    finally:
        state.current_actor_id = None


def opts(request):
    return [tg.selection_value(o) for o in request.options]


def card_with(state, hero_id, pred):
    h = hero_ids(state)[hero_id]
    cards = sorted(h.hand, key=lambda c: str(c.id))
    return next((str(c.id) for c in cards if pred(c)), None)


def to_hand(state, hero_id, card_id):
    """Põe a carta na mão do herói (de onde estiver), como o `move_card` do override faz."""
    h = hero_ids(state)[hero_id]
    if any(c.id == card_id for c in h.hand):
        return
    card = next(c for c in h.deck if c.id == card_id)
    if card in h.discard_pile:
        h.discard_pile.remove(card)
    if card in h.played_cards:
        h.played_cards[h.played_cards.index(card)] = None  # as posições dos turnos não andam
    if h.current_turn_card is card:
        h.current_turn_card = None
    from goa2.domain.models.enums import CardState
    card.state = CardState.HAND
    h.hand.append(card)


class Cenario:
    """Uma situação: onde e quando arrumar (`turn`), e as escolhas que a dirigem."""

    name = ""
    turn = 2  # o turno (da rodada 1) cuja foto já sai arrumada
    table = {}
    lines = {}  # arquivo -> linhas que a situação quer executar

    def __init__(self):
        self.done = False

    def arrange(self, state):
        """Arruma o estado (uma vez); devolve se arrumou."""
        if self.done or (state.round, state.turn) != (1, self.turn):
            return False
        self.done = True
        self.setup(state)
        return True

    def setup(self, state):
        raise NotImplementedError

    def plan(self, state, hero):
        return None

    def answer(self, state, request):
        return None


# ---- as situações -----------------------------------------------------------------------------------


class TotemSalvaLacaio(Cenario):
    """O Totem da Tali ao lado de um lacaio aliado; o inimigo ao lado ataca o lacaio."""

    name = "totem-salva-lacaio"
    table = {"map": "forgotten_island", "red": ["Tali"], "blue": ["Brogan"], "game_type": "LONG",
             "seed": 2101}
    lines = {"engine/steps/combat.py": [828, 829, 831, 832, 835, 837, 838, 841, 844, 902, 903]}

    def setup(self, state):
        from goa2.domain.models.enums import MinionType
        from goa2.domain.models.token import TokenType
        from goa2.engine.steps.effects import CreateEffectStep
        from goa2.engine.steps.markers import PlaceTokenStep
        from goa2.domain.models.effect import (AffectsFilter, DurationType, EffectScope,
                                               EffectType, Shape)
        tali, brogan = "hero_tali", "hero_brogan"
        team = team_of(state, tali)
        minion, at = melee_minion(state, team)
        spots = free_neighbors(state, at)
        totem_at, brogan_at = spots[0], spots[1]
        state.move_unit(brogan, brogan_at)
        ctx = {"tali_totem_hex": hex_dict(totem_at)}
        run_step(state, PlaceTokenStep(token_type=TokenType.TOTEM, hex_key="tali_totem_hex",
                                       output_key="tali_totem_token"), ctx, tali)
        run_step(state, CreateEffectStep(
            effect_type=EffectType.MINION_PROTECTION,
            scope=EffectScope(shape=Shape.ADJACENT, origin_id="",
                              affects=AffectsFilter.FRIENDLY_UNITS),
            origin_id_key="tali_totem_token", is_token_effect=True,
            duration=DurationType.PASSIVE, protected_minion_types=[MinionType.MELEE],
            sacrifice_origin_token=True, active_if_key="tali_totem_token"), ctx, tali)
        # O efeito nasce dormente; a carta o liga ao terminar de resolver (já terminou).
        state.active_effects[-1].is_active = True
        self.minion = str(minion.id)

    def plan(self, state, hero):
        # O ataque simples (a `mad_dash` anda antes de atacar e sai de perto do lacaio).
        return "onslaught" if str(hero.id) == "hero_brogan" and state.turn == self.turn else None

    def answer(self, state, request):
        if request.player_id != "hero_brogan":
            return None
        options = opts(request)
        t = request.request_type.value
        if t == "CHOOSE_ACTION":
            return next((v for o, v in zip(request.options, options)
                         if o.text.startswith("Primary")), None)
        if t in ("SELECT_UNIT", "SELECT_UNIT_OR_TOKEN") and self.minion in options:
            return self.minion
        return None


class EmpurraoComMinas(Cenario):
    """A Min empurra o inimigo 3 casas por uma linha com mina no meio e mina no fim."""

    name = "empurrao-com-minas"
    table = {"map": "forgotten_island", "red": ["Min"], "blue": ["Brogan"], "game_type": "LONG",
             "seed": 2102}
    lines = {"engine/steps/movement.py": [1306, 1307, 1309, 1356, 1357, 1358, 1359, 1360, 1361,
                                          1362, 1366, 1367, 1368]}

    def setup(self, state):
        from goa2.domain.models.token import TokenType
        from goa2.engine.steps.markers import PlaceTokenStep
        min_, brogan = "hero_min", "hero_brogan"
        to_hand(state, min_, "crane_stance")
        # h0 = Min; line[0] = o inimigo; line[1] e line[3] ganham mina; line[2] livre
        h0, line = free_line(state, 4)
        state.move_unit(min_, h0)
        state.move_unit(brogan, line[0])
        for slot, kind in ((line[1], TokenType.MINE_BLAST), (line[3], TokenType.MINE_DUD)):
            ctx = {"mine_hex": hex_dict(slot)}
            run_step(state, PlaceTokenStep(token_type=kind, hex_key="mine_hex"), ctx, min_)

    def plan(self, state, hero):
        if state.turn != self.turn:
            return None
        if str(hero.id) == "hero_min":
            return "crane_stance"
        # O Brogan age depois da Min (iniciativa 9) e tem de sobreviver ao ataque.
        return min(hero.hand, key=lambda c: c.initiative).id

    def answer(self, state, request):
        options = opts(request)
        if request.player_id == "hero_brogan":
            if request.request_type.value == "SELECT_CARD_OR_PASS":
                best = max((o for o in request.options if o.id != "PASS"),
                           key=lambda o: o.metadata.get("defense_value", 0), default=None)
                return best.id if best else None
            return None
        if request.player_id != "hero_min":
            return None
        t = request.request_type.value
        if t == "CHOOSE_ACTION":
            return next((v for o, v in zip(request.options, options)
                         if o.text.startswith("Primary")), None)
        if t == "SELECT_NUMBER" and 3 in options:
            return 3
        return None


class DefesaForcada(Cenario):
    """A Swift Justice da Whisper, no modo 1 (ataque à distância num herói de descarte vazio, que
    força o movimento da carta da defesa) ou no 2 (ataque ao lado, e o passo forçado se pula).
    Com `sem_movimento` o defensor está sob um efeito que o impede de se mover: a defesa não anda."""

    table = {"map": "forgotten_island", "game_type": "LONG", "red": ["Whisper"]}

    def __init__(self, name, defender, card, seed, modo, sem_movimento, lines):
        super().__init__()
        self.name, self.card, self.modo, self.sem_movimento = name, card, modo, sem_movimento
        self.hero_id = f"hero_{defender.lower()}"
        self.table = {**self.table, "blue": [defender], "seed": seed}
        self.lines = {"engine/steps/movement.py": lines}

    def setup(self, state):
        from goa2.domain.models.effect import (AffectsFilter, DurationType, EffectScope,
                                               EffectType, Shape)
        from goa2.domain.models.enums import ActionType
        from goa2.engine.steps.effects import CreateEffectStep
        d = hero_ids(state)[self.hero_id]
        for c in list(d.discard_pile):
            to_hand(state, self.hero_id, c.id)
        to_hand(state, "hero_whisper", "swift_justice")
        to_hand(state, self.hero_id, self.card)
        h0, line = free_line(state, 2)
        state.move_unit("hero_whisper", h0)
        state.move_unit(self.hero_id, line[0] if self.modo == 2 else line[1])
        if self.sem_movimento:
            run_step(state, CreateEffectStep(
                effect_type=EffectType.TARGET_PREVENTION,
                scope=EffectScope(shape=Shape.RADIUS, range=10, origin_id="hero_whisper",
                                  affects=AffectsFilter.ENEMY_HEROES),
                duration=DurationType.THIS_TURN, restrictions=[ActionType.MOVEMENT],
                is_active=True), {}, "hero_whisper")

    def plan(self, state, hero):
        if state.turn != self.turn:
            return None
        if str(hero.id) == "hero_whisper":
            return "swift_justice"
        # O defensor joga outra carta: a da defesa fica na mão.
        return next((c.id for c in sorted(hero.hand, key=lambda c: c.id) if c.id != self.card), None)

    def answer(self, state, request):
        options = opts(request)
        t = request.request_type.value
        if request.player_id == "hero_whisper":
            if t == "CHOOSE_ACTION":
                return next((v for o, v in zip(request.options, options)
                             if o.text.startswith("Primary")), None)
            if t == "SELECT_NUMBER" and self.modo in options:
                return self.modo
            return None
        if request.player_id == self.hero_id and t == "SELECT_CARD_OR_PASS" and self.card in options:
            return self.card
        return None


class RepeticaoProibida(Cenario):
    """O Dodger (Enfeeblement: os heróis inimigos no raio não repetem ação) joga antes do Arien, que
    troca de lugar com um lacaio inimigo ao lado e teria direito a repetir (Ebb and Flow)."""

    name = "repeticao-proibida"
    table = {"map": "forgotten_island", "red": ["Dodger"], "blue": ["Arien"], "game_type": "LONG",
             "seed": 2105}
    lines = {"engine/validation_actions.py": [213, 214, 215, 216, 224, 225, 226, 227, 228, 229]}

    def setup(self, state):
        dodger, arien = "hero_dodger", "hero_arien"
        to_hand(state, dodger, "enfeeblement")
        to_hand(state, arien, "ebb_and_flow")
        h0, line = free_line(state, 2, in_zone=True)
        # Dodger ao lado do Arien, e um lacaio do Dodger ao lado do Arien do outro lado.
        minion = next(m for m in state.teams[team_of(state, dodger)].minions
                      if state.entity_locations.get(m.id) is not None)
        state.move_unit(dodger, h0)
        state.move_unit(arien, line[0])
        state.move_unit(str(minion.id), line[1])
        self.minion = str(minion.id)

    def plan(self, state, hero):
        if state.turn != self.turn:
            return None
        return "enfeeblement" if str(hero.id) == "hero_dodger" else "ebb_and_flow"

    def answer(self, state, request):
        options = opts(request)
        t = request.request_type.value
        if request.player_id == "hero_arien" and t in ("SELECT_UNIT", "SELECT_UNIT_OR_TOKEN"):
            return self.minion if self.minion in options else None
        if t == "CHOOSE_ACTION":
            return next((v for o, v in zip(request.options, options)
                         if o.text.startswith("Primary")), None)
        return None


class ProtecaoPorDescarte(Cenario):
    """O Brogan (efeito de proteção de lacaios por descarte, como o das cartas dele) fica ao lado de um
    lacaio do time; a Min ataca o lacaio. No turno 2 o Brogan recusa descartar (SKIP); no turno 3,
    `crooked` responde com uma carta que o pedido não ofereceu, e o passo trata como recusa."""

    name = "protecao-por-descarte"
    table = {"map": "forgotten_island", "red": ["Min"], "blue": ["Brogan"], "game_type": "LONG",
             "seed": 2111}
    lines = {"engine/steps/combat.py": [902, 903, 910, 911]}

    def setup(self, state):
        from goa2.domain.models.effect import (AffectsFilter, DurationType, EffectScope,
                                               EffectType, Shape)
        from goa2.domain.models.enums import CardColor, MinionType
        from goa2.engine.steps.effects import CreateEffectStep
        to_hand(state, "hero_min", "crane_stance")
        h0, line = free_line(state, 2, in_zone=True)
        state.move_unit("hero_min", h0)
        # Dois lacaios do time ao lado da Min (um por turno de ataque); o Brogan atrás do primeiro.
        zone = zone_hexes(state)
        spots = [line[0]] + [x for x in free_neighbors(state, h0, exclude=(line[0], line[1]))
                             if x in zone]
        minions = [m for m in state.teams[team_of(state, "hero_brogan")].minions
                   if state.entity_locations.get(m.id) is not None and m.type == MinionType.MELEE]
        self.minions = []
        for m, at in zip(minions, spots[:2]):
            state.move_unit(str(m.id), at)
            self.minions.append(str(m.id))
        state.move_unit("hero_brogan", line[1])
        run_step(state, CreateEffectStep(
            effect_type=EffectType.MINION_PROTECTION, duration=DurationType.THIS_ROUND,
            scope=EffectScope(shape=Shape.RADIUS, range=2, origin_id="hero_brogan",
                              affects=AffectsFilter.FRIENDLY_UNITS),
            allowed_discard_colors=[CardColor.GOLD, CardColor.SILVER], is_active=True),
            {}, "hero_brogan")

    def plan(self, state, hero):
        if str(hero.id) == "hero_min" and state.turn in (self.turn, self.turn + 1):
            return ("fast_as_lightning", "crane_stance")[state.turn - self.turn]
        if str(hero.id) == "hero_brogan" and state.turn in (self.turn, self.turn + 1):
            # Fica com as cartas de ouro e prata na mão: joga a de menor iniciativa que não seja delas.
            from goa2.domain.models.enums import CardColor
            rest = [c for c in hero.hand if c.color not in (CardColor.GOLD, CardColor.SILVER)]
            return min(rest or hero.hand, key=lambda c: c.initiative).id
        return None

    def answer(self, state, request):
        options = opts(request)
        t = request.request_type.value
        if request.player_id == "hero_brogan" and t == "SELECT_CARD":
            if state.turn == self.turn + 1:
                # Uma carta dele que o pedido não ofereceu (a de defesa de ouro/prata não conta).
                return Crooked("mad_dash")
            return "SKIP"
        if request.player_id == "hero_min":
            if t == "CHOOSE_ACTION":
                return next((v for o, v in zip(request.options, options)
                             if o.text.startswith("Primary")), None)
            if t in ("SELECT_UNIT", "SELECT_UNIT_OR_TOKEN"):
                return next((m for m in self.minions if m in options), None)
        return None


class NecromanciaTorta(Cenario):
    """O Dodger joga a Necromancy ao lado de uma casa de nascimento de lacaio do time e há um lacaio
    fora do tabuleiro. O pedido da casa recebe primeiro uma resposta torta (uma casa que não
    passa nos filtros): o passo recusa e pergunta de novo."""

    name = "necromancia-torta"
    table = {"map": "forgotten_island", "red": ["Dodger"], "blue": ["Brogan"], "game_type": "LONG",
             "seed": 2112}
    lines = {"engine/steps/combat.py": [1339, 1340, 1341, 1342]}

    def setup(self, state):
        to_hand(state, "hero_dodger", "necromancy")
        team = team_of(state, "hero_dodger")
        zone = zone_hexes(state)
        # Um lacaio do time sobre a própria casa de nascimento sai do tabuleiro (vai para o limbo da
        # faixa); a casa fica vazia e o Dodger vai para o lado dela.
        spawns = {sp.location for sp in state.board.spawn_points
                  if sp.is_minion_spawn and sp.team == team and sp.location in zone}
        minion = next(m for m in state.teams[team].minions
                      if state.entity_locations.get(m.id) in spawns
                      and free_neighbors(state, state.entity_locations[m.id]))
        spot = state.entity_locations[minion.id]
        state.remove_unit(str(minion.id))
        state.move_unit("hero_dodger", free_neighbors(state, spot)[0])
        self.asked = False

    def plan(self, state, hero):
        if state.turn == self.turn and str(hero.id) == "hero_dodger":
            return "necromancy"
        return None

    def answer(self, state, request):
        if request.player_id != "hero_dodger":
            return None
        options = opts(request)
        t = request.request_type.value
        if t == "CHOOSE_ACTION":
            return next((v for o, v in zip(request.options, options)
                         if o.text.startswith("Primary")), None)
        if t == "SELECT_HEX" and not self.asked:
            self.asked = True
            bad = next(h for h in state.board.tiles
                       if hex_dict(h) not in options and free_hex(state, h))
            return Crooked(hex_dict(bad))
        return None


class Ultimato(Cenario):
    """O herói já no nível 8 (a passiva da ultimate ligada), colado no Brogan e num lacaio dele; joga
    as cartas dadas, uma por turno a partir do turno arrumado, e aceita as passivas que se oferecem."""

    def __init__(self, name, hero, seed, plays, lines, *, blue=False):
        super().__init__()
        self.name, self.hero, self.plays, self.blue = name, hero, plays, blue
        self.hero_id = f"hero_{hero.lower()}"
        # `blue`: o herói é do time azul e o Brogan ataca (o herói defende com carta da mão).
        self.table = {"map": "forgotten_island", "game_type": "LONG",
                      "red": ["Brogan"] if blue else [hero],
                      "blue": [hero] if blue else ["Brogan"], "seed": seed}
        self.lines = lines

    def setup(self, state):
        me = hero_ids(state)[self.hero_id]
        me.level = 8
        for card in self.plays:
            to_hand(state, self.hero_id, card)
        h0, line = free_line(state, 2, in_zone=True)
        state.move_unit(self.hero_id, h0)
        # O Brogan ao lado, com a casa de trás livre (Blink Strike); o lacaio dele no outro lado.
        state.move_unit("hero_brogan", line[0])
        zone = zone_hexes(state)
        beside = next(x for x in free_neighbors(state, h0, exclude=(line[0], line[1])) if x in zone)
        minion = next(m for m in state.teams[team_of(state, "hero_brogan")].minions
                      if state.entity_locations.get(m.id) is not None)
        state.move_unit(str(minion.id), beside)
        self.minion = str(minion.id)

    def plan(self, state, hero):
        i = state.turn - self.turn
        if str(hero.id) == self.hero_id and 0 <= i < len(self.plays):
            return self.plays[i]
        if str(hero.id) == "hero_brogan":
            if self.blue:  # ataca primeiro (iniciativa alta) com uma carta de ataque
                return card_with(state, "hero_brogan",
                                 lambda c: c.primary_action and c.primary_action.value == "ATTACK")
            return min(hero.hand, key=lambda c: c.initiative).id
        return None

    def answer(self, state, request):
        options = opts(request)
        t = request.request_type.value
        if self.blue and request.player_id == "hero_brogan":
            if t == "CHOOSE_ACTION":
                return next((v for o, v in zip(request.options, options)
                             if o.text.startswith("Primary")), None)
            if t in ("SELECT_UNIT", "SELECT_UNIT_OR_TOKEN") and self.hero_id in options:
                return self.hero_id
            return None
        if request.player_id != self.hero_id:
            return None
        if self.blue and t == "SELECT_CARD_OR_PASS":
            return next((o for o in options if o != "PASS"), None)
        if t == "CHOOSE_ACTION":
            return next((v for o, v in zip(request.options, options)
                         if o.text.startswith("Primary")), None)
        if t == "CONFIRM_PASSIVE" or "YES" in options:
            return "YES"
        return None


class RazzleEspelhado(Cenario):
    """A Magic Trick da Razzle (`RazzleMirroredPushStep`) com o inimigo ao lado e uma mina na casa de
    trás dele: a prévia do empurrão de 1 casa acaba em cima da mina (e a solta), a de 2 cruza a mina.
    As respostas tortas: uma unidade que o pedido não ofereceu (a própria peça), um número fora das
    opções e um texto que não é número. A borda do mapa (413) não se alcança: o contorno de todos os
    mapas é terreno, nunca casa livre."""

    lines = {"engine/steps/pieces.py": [267, 284, 285, 425, 426, 431]}

    def __init__(self, name, seed, distance):
        super().__init__()
        self.name, self.distance = name, distance  # a distância que vale: 1 acaba na mina, 2 a cruza
        self.table = {"map": "forgotten_island", "red": ["Razzle"], "blue": ["Brogan"],
                      "game_type": "LONG", "seed": seed}

    def setup(self, state):
        from goa2.domain.hex import Hex
        from goa2.domain.models.token import TokenType
        from goa2.engine.steps.markers import PlaceTokenStep
        razzle, brogan = "hero_razzle", "hero_brogan"
        to_hand(state, razzle, "magic_trick")
        # A peça que está no tabuleiro (a Razzle começa com uma só; o id do herói não é uma peça).
        piece = next(str(e) for e in state.entity_locations if str(e).startswith("hero_razzle_piece_"))
        self.piece = piece

        def at(h0, d, k):
            return Hex(q=h0.q + d[0] * k, r=h0.r + d[1] * k, s=-(h0.q + d[0] * k) - (h0.r + d[1] * k))

        # h0 = a peça; b = o inimigo; c = a mina; d livre depois; duas casas livres atrás de h0.
        for h0 in sorted(state.board.tiles, key=lambda h: (h.q, h.r)):
            for d in _DIRS:
                if all(free_hex(state, at(h0, d, k)) for k in range(-2, 4)):
                    break
            else:
                continue
            break
        else:
            raise RuntimeError("sem linha livre de seis casas")
        line = [at(h0, d, 1), at(h0, d, 2)]
        state.move_unit(piece, h0)
        state.move_unit(brogan, line[0])
        ctx = {"mine_hex": hex_dict(line[1])}
        run_step(state, PlaceTokenStep(token_type=TokenType.MINE_BLAST, hex_key="mine_hex"), ctx, razzle)
        self.asked = 0

    def plan(self, state, hero):
        if state.turn != self.turn:
            return None
        if str(hero.id) == "hero_razzle":
            return "magic_trick"
        return min(hero.hand, key=lambda c: c.initiative).id

    def answer(self, state, request):
        if state.turn != self.turn or request.player_id != "hero_razzle":
            return None
        options = opts(request)
        t = request.request_type.value
        if t == "CHOOSE_ACTION":
            return next((v for o, v in zip(request.options, options)
                         if o.text.startswith("Primary")), None)
        if t == "SELECT_UNIT" and self.asked == 0:
            self.asked = 1
            return Crooked(self.piece)  # a própria peça: o pedido não a oferece
        if t == "SELECT_NUMBER" and self.asked in (1, 2):
            self.asked += 1
            return Crooked(9 if self.asked == 2 else "abc")  # fora das opções; e não é número
        if t == "SELECT_NUMBER" and self.distance in options:
            return self.distance
        return None


def ultimato(*args, **kw):
    return lambda: Ultimato(*args, **kw)


class RespawnTorto(Cenario):
    """O herói do time azul está fora do tabuleiro (derrotado), com uma ficha em cada casa de
    nascimento, e o respawn recebe uma resposta torta: uma casa que não foi oferecida. O passo recusa
    e repete o pedido; a segunda resposta vale. (Limpar a ficha da casa escolhida só existe antes da
    `rules_version` 11: depois, a ficha é obstáculo e a casa nem é oferecida.)"""

    name = "respawn-torto"
    table = {"map": "forgotten_island", "red": ["Brogan"], "blue": ["Arien"], "game_type": "LONG",
             "seed": 2110}
    lines = {"engine/steps/combat.py": [1040, 1041, 1042, 1043, 1044, 1045, 1046, 1047, 1048,
                                         1057, 1058, 1059, 1060]}

    def setup(self, state):
        from goa2.engine.steps.markers import PlaceTokenStep
        arien = "hero_arien"
        team = team_of(state, arien)
        state.remove_unit(arien)
        spawns = [sp.location for sp in state.board.spawn_points
                  if sp.is_hero_spawn and sp.team == team]
        # Uma ficha em cada casa de nascimento: nenhuma serve (a ficha é um obstáculo, `rules_version`
        # 11 em diante) e o passo oferece as casas vazias mais perto (`find_nearest_empty_hexes`). O
        # estoque tem poucas fichas de cada tipo: usa um tipo depois do outro.
        kinds = [k for k, toks in state.token_pool.items() for t in toks
                 if state.entity_locations.get(t.id) is None]
        for h, kind in zip(spawns, kinds):
            ctx = {"token_hex": hex_dict(h)}
            run_step(state, PlaceTokenStep(token_type=kind, hex_key="token_hex"), ctx, "hero_brogan")
        self.spawns = spawns
        self.asked = False

    def plan(self, state, hero):
        return None

    def answer(self, state, request):
        if request.player_id != "hero_arien":
            return None
        options = opts(request)
        t = request.request_type.value
        if t == "CHOOSE_RESPAWN":
            return "RESPAWN"
        if t == "CHOOSE_RESPAWN_HEX":
            if not self.asked:
                self.asked = True
                # Uma casa do tabuleiro que não foi oferecida.
                bad = next(h for h in state.board.tiles
                           if hex_dict(h) not in options and free_hex(state, h))
                return Crooked(hex_dict(bad))
            # A segunda resposta vale: qualquer casa oferecida (todas levam ficha).
            return options[0]
        return None


# As seis direções do `Hex` do Python (`HexDirection`: NE, E, SE, SW, W, NW) em (dq, dr).
_DIRS = [(1, -1), (1, 0), (0, 1), (-1, 1), (-1, 0), (0, -1)]

def defesa_forcada(name, defender, card, seed, modo, sem_movimento, lines):
    return lambda: DefesaForcada(name, defender, card, seed, modo, sem_movimento, lines)


# Defesa forçada que o Python só executa por um caminho raro: 1853-1854 (o defensor não pode se
# mover). A linha 1822 (`should_skip`) o laço da pilha já pula antes de chamar o passo: não se alcança.
TEMAS = {
    "protecao": [TotemSalvaLacaio, ProtecaoPorDescarte],
    "movimento": [EmpurraoComMinas],
    "ultimatos": [
        ultimato("ultimato-tigerclaw", "Tigerclaw", 2106, ["blink_strike", "blend_into_shadows"],
                 {"scripts/tigerclaw_effects.py": list(range(1043, 1112))}),
        ultimato("ultimato-snorri", "Snorri", 2109, ["inscribe_the_runes", "rune_sigils"],
                 {"scripts/snorri_effects.py": list(range(67, 87))}, blue=True),
        ultimato("ultimato-min", "Min", 2108, ["fast_as_lightning"],
                 {"scripts/min_effects.py": list(range(855, 925))}),
    ],
    "respawn": [RespawnTorto, NecromanciaTorta],
    "razzle": [lambda: RazzleEspelhado("razzle-espelhado-1", 2111, 1),
               lambda: RazzleEspelhado("razzle-espelhado-2", 2112, 2)],
    "acao": [
        RepeticaoProibida,
        defesa_forcada("defesa-forcada-impedida", "Brogan", "mad_dash", 2104, 1, True,
                       [1853, 1854]),
    ],
}


# ---- a gravação -------------------------------------------------------------------------------------


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--tema", required=True, choices=sorted(TEMAS))
    ap.add_argument("--out", required=True)
    ap.add_argument("--medir", action="store_true", help="diz quais linhas pedidas foram executadas")
    ap.add_argument("--so", help="só esta situação")
    a = ap.parse_args()
    import goa2

    _let_crooked_pass()
    ref = goa2.__file__.rsplit("/src/", 1)[0]
    scenarios = [make() for make in TEMAS[a.tema] if True]
    scenarios = [sc for sc in scenarios if not a.so or sc.name == a.so]
    monitor = None
    if a.medir:
        import cacar_linhas as cl
        targets = {}
        for c in scenarios:
            for path, lines in c.lines.items():
                targets.setdefault(path, []).extend(lines)
        cl._init(targets)
        live, monitor = cl._W["live"], cl._W["mon"]
    else:
        live = tg.install_hooks()
    with open(a.out, "w") as f:
        for sc in scenarios:
            DirectedAgent.scenario = sc
            if monitor:
                cl._W["hits"].clear()
                monitor.restart_events()
            t = sc.table
            views = tg.Views(0, full=False)
            record, result = tg.play(live, ref, t["map"], t["red"], t["blue"], t["game_type"],
                                     t["seed"], "random", 2, None, views)
            record["game"]["scenario"] = sc.name
            f.write(json.dumps(record, separators=(",", ":")) + "\n")
            msg = (f"{sc.name}: {result.reason} r{result.rounds} "
                   f"{len(record['decisions'])} decisões")
            if monitor:
                got = {f"{p.removeprefix(cl._W['goa2src'])}:{n}" for p, n in cl._W["hits"]}
                want = {f"{p}:{n}" for p, ls in sc.lines.items() for n in ls}
                msg += f"; linhas {len(got & want)} de {len(want)}"
                if len(want) > 12:  # um intervalo: mostra o que foi executado
                    msg += f", executadas {sorted(int(x.rsplit(':', 1)[1]) for x in got & want)}"
                elif want - got:
                    msg += f", faltam {sorted(want - got)}"
            print(msg, flush=True)


if __name__ == "__main__":
    main()
