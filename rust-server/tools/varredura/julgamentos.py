"""Vereditos da varredura: o que o `inventario.py` não decide sozinho.

O script procura cada nome do Python no Rust; o que não acha cai aqui. Um veredito vale por
módulo (`MODULOS`), por símbolo (`SIMBOLOS`, chave `módulo::Classe.método` ou `módulo::função`) ou
por valor de `Enum` (`VALORES_ENUM`). Sem veredito, um símbolo sem par e referenciado vira **b**
(falta portar) e um sem nenhuma referência em `src/` vira **d** (morto). Cada veredito leva o
motivo, para a próxima varredura não repetir a conversa.

Classes: a portado, b falta portar, c fora de propósito, d código morto no Python.
"""

import re

BETA_MODULES = {"cordelia"}
BETA_REASON = "beta (`is_playtest`): a Cordelia só entra quando sair oficialmente"

IA = "IA com dono em `docs/pesquisa/bot-no-rust.md`"
TESTE_PY = "herói de teste do Python (fora do registro de heróis; só `tests/` o cria)"
FERRAMENTA = "ferramenta de desenvolvimento (não faz parte do jogo)"

# módulo (caminho relativo a src/, como o ast o lê) -> (classe, motivo). Vale para todo símbolo do
# módulo que o Rust não tem.
MODULOS = {
    "goa2/data/heroes/cordelia.py": ("c", BETA_REASON),
    "goa2/scripts/cordelia_effects.py": ("c", BETA_REASON),
    "goa2/scripts/playtest.py": ("c", FERRAMENTA + ": partidas de teste no terminal"),
    "goa2/scripts/replay.py": ("c", FERRAMENTA + ": refaz um log no terminal"),
    "goa2/scripts/demo_step_engine.py": ("c", FERRAMENTA + ": demonstração"),
    "goa2/scripts/check_card_items.py": ("c", FERRAMENTA + ": confere os dados das cartas"),
    "goa2/scripts/migrate_shares.py": ("c", FERRAMENTA + ": migra links de versões antigas do Python"),
    "goa2/domain/card_knowledge.py": ("c", IA + ": o sorteio da mão escondida (`determinize`)"),
    "goa2/data/heroes/knight.py": ("c", TESTE_PY),
    "goa2/data/heroes/rogue.py": ("c", TESTE_PY),
    "goa2/scripts/rogue_effects.py": ("c", TESTE_PY),
    "goa2/server/bots.py": ("c", IA + " (o `random` já está em `server/src/bots.rs`)"),
    "goa2/server/bot_factory.py": ("c", IA),
    "goa2/server/bounded_compute.py": ("c", IA + ": processos de busca do bot"),
    "goa2/server/workers.py": ("c", IA + ": pré-aquecimento dos processos de busca"),
}

# O servidor Python (`goa2/server/`) foi redesenhado no Rust (`docs/pesquisa/servidor-rust.md`, seção
# 2.1): os nomes mudam, e a conferência é a sonda (seção 7). Aqui, o dono de cada módulo; o que o Rust
# não tem sai à parte, em `SIMBOLOS`.
DONOS_SERVIDOR = {
    "admin.py": "`server/src/rest_replay.rs`, `config.rs`",
    "app.py": "`server/src/main.rs`, `lib.rs`, `registry.rs` (a limpeza periódica)",
    "bot_models.py": "`server/src/bot_spec.rs`",
    "bug_reports.py": "`server/src/bugs.rs`",
    "draft_registry.py": "`server/src/draft_registry.rs`",
    "draft_ws.py": "`server/src/draft_ws.rs`",
    "errors.py": "`server/src/rest.rs` (o texto de cada erro é o do Python)",
    "game_logger.py": "`server/src/textlog.rs`",
    "map_paths.py": "`src/domain/board.rs` (os 6 mapas ficam embutidos no binário)",
    "models.py": "`server/src/rest.rs`, `rest_draft.rs`, `bot_spec.rs` (structs `serde`)",
    "overrides.py": "`server/src/overrides.rs`",
    "player_names.py": "`server/src/registry.rs`",
    "rate_limit.py": "`server/src/rate_limit.rs`",
    "registry.py": "`server/src/registry.rs`, `store.rs`",
    "replay.py": "`server/src/store.rs`, `replays.rs`, `src/engine/replay.rs`",
    "routes_bug_reports.py": "`server/src/rest_bugs.rs`",
    "routes_draft.py": "`server/src/rest_draft.rs`",
    "routes_heroes.py": "`server/src/rest.rs`",
    "routes_overrides.py": "`server/src/rest.rs`, `history.rs`",
    "routes_replays.py": "`server/src/rest_replay.rs`, `replays.rs`",
    "routes_shares.py": "`server/src/rest_replay.rs`",
    "share_bake.py": "`server/src/shares.rs`",
    "share_mint.py": "`server/src/shares.rs`",
    "shares.py": "`server/src/shares.rs`",
    "time_control.py": "`server/src/live.rs`, `timed.rs`, `src/engine/clock.rs`",
    "ws.py": "`server/src/ws.rs`, `live.rs`, `src/engine/session.rs`",
    "result_logging.py": "`server/src/live.rs`",
}

SIMBOLOS = {
    "goa2/server/auth.py::PlayerContext": ("c", "injeção de dependência do FastAPI (o Rust lê o token no tratador)"),
    "goa2/server/auth.py::get_registry": ("c", "injeção de dependência do FastAPI"),
    "goa2/server/game_logger.py::GameLogger._save_json": (
        "c", "a lista de eventos `<id>.json` não é portada (`servidor-rust.md` 2.4)"),
    "goa2/server/bug_reports.py::_normalize_decision_index": (
        "a", "`server/src/bugs.rs` (`normalize`, `translate_legacy_index`), consertos-b"),
    "goa2/server/shares.py::_ensure_legacy_shares_indexed": ("c", "migração de links de versões antigas do Python"),
    "goa2/server/shares.py::migrate_share_to_groups": ("c", "migração de links de versões antigas do Python"),
    "goa2/server/replay.py::verify_replay": (
        "a", "`server/src/verify.rs` (`verify_log`) e `Registry::verify` (consertos-b: ligada por padrão, `GOA2_VERIFY_REPLAYS=0` desliga)"),
    "goa2/server/replay.py::verify_replay_in_background": ("a", "idem `verify_replay` (`Registry::verify` roda a conferência numa thread à parte)"),
    "goa2/server/replay.py::_engine_revision": ("a", "`server/src/verify.rs` (`engine_changed`): o campo `engine` do cabeçalho do log"),
    **{f"goa2/server/routes_games.py::{n}": ("a", "`server/src/rest_game.rs` (consertos-b: as 10 rotas REST de jogada)") for n in (
        "_result_to_response", "set_ready", "get_game_view", "commit_card", "uncommit_card", "pass_turn",
        "planning_done", "submit_input", "advance", "rollback_action", "give_gold_cheat")},
    "goa2/server/routes_games.py::create_game": ("a", "`rest::create_game` (`server/src/rest.rs`)"),
    "goa2/server/routes_games.py::get_spectator_token": ("a", "`rest::spectator_token` (`server/src/rest.rs`)"),
    "goa2/server/routes_games.py::create_player_share": ("a", "`rest_replay::create_player_share`"),
    "goa2/server/routes_games.py::_map_path": ("a", "os 6 mapas embutidos (`Board::builtin`)"),
    "goa2/server/time_control.py::timed_rest_mutation": ("a", "`server/src/live/rest_side.rs` (consertos-b: o relógio das rotas REST de jogada)"),
    "goa2/domain/input.py::InputResponse.from_legacy": ("d", "nenhum chamador"),
    "goa2/domain/models/unit.py::Hero.return_card_to_deck": ("d", "nenhum chamador (a Takahide cita o nome só em comentário)"),
    "goa2/domain/state.py::GameState.awaiting_input_type": ("d", "nenhum chamador"),
    "goa2/engine/effect_manager.py::EffectManager.deactivate_effects_by_card": ("d", "nenhum chamador (só comentário)"),
    "goa2/engine/effect_manager.py::EffectManager.activate_effect_by_id": ("d", "nenhum chamador (só comentário)"),
    "goa2/engine/effect_manager.py::EffectManager.deactivate_effect_by_id": ("d", "nenhum chamador (só comentário)"),
    "goa2/engine/effect_manager.py::EffectManager.expire_active_turn_effects": (
        "c", "legado: só com `rules_version` abaixo de 7 (`THIS_TURN_OUTLASTS_END_OF_TURN`)"),
    "goa2/engine/filters_units.py::is_attack_immune_to_actor": ("c", IA + " (só `automata/` o chama)"),
    "goa2/engine/session.py::GameSession.reapply_rollback_flag": (
        "c", "reaplica o desfazer depois de recarregar o save em JSON do Python; o Rust refaz do log"),
    "goa2/engine/steps/cards.py::RestoreCardInitiativeStep": ("c", "legado: só com `rules_version` abaixo de 3"),
    "goa2/engine/steps/cards.py::RestoreCardInitiativeStep.resolve": ("c", "legado: só com `rules_version` abaixo de 3"),
    "goa2/engine/steps/cards.py::LoseCoinsStep": ("c", BETA_REASON),
    "goa2/engine/steps/cards.py::LoseCoinsStep.resolve": ("c", BETA_REASON),
    "goa2/engine/steps/cards.py::RevealHandCardStep": ("c", BETA_REASON),
    "goa2/engine/steps/cards.py::RevealHandCardStep.resolve": ("c", BETA_REASON),
    "goa2/engine/steps/combat.py::RespawnMinionStep": ("d", "ninguém monta o passo (o jogo usa `RespawnMinionAtHexStep`)"),
    "goa2/engine/steps/combat.py::RespawnMinionStep.resolve": ("d", "ninguém monta o passo"),
    "goa2/engine/steps/selection.py::AskConfirmationStep": ("d", "só um teste do Python monta o passo"),
    "goa2/engine/steps/selection.py::AskConfirmationStep.resolve": ("d", "só um teste do Python monta o passo"),
    **{f"goa2/engine/steps/effects.py::CancelEffectsStep{suf}": ("d", "só o exemplo da docstring monta o passo")
       for suf in ("", ".resolve", "._get_effect_origin", "._get_scope_origin", "._get_zone_for_hex")},
    "goa2/domain/models/marker.py::MarkerStatEffect": ("a", "o efeito do marcador no valor, em `rules::computed_stat` (executado nas gravações)"),
    "goa2/domain/models/spawn.py::SpawnType": ("a", "`SpawnKind` (`src/domain/board.rs`); a tabela de tipos já o confere"),
    "goa2/domain/state.py::PublicRevealedCard": ("a", "o que `view::build_with` expõe de `card_reveal`; conferido pelo CRC da visão"),
    "goa2/engine/handler.py::StackResult": ("a", "`process_stack` devolve o estado e o pedido em aberto, sem struct"),
    "goa2/engine/persistence.py::save_game": (
        "c", "save em JSON do estado inteiro; o Rust guarda o log de decisões (`servidor-rust.md` 5.2)"),
    "goa2/engine/persistence.py::load_game": ("c", "idem `save_game`"),
    "goa2/engine/persistence.py::load_game_payload": ("c", "idem `save_game`"),
    "goa2/engine/persistence.py::is_finished_payload": ("c", "idem `save_game`"),
    "goa2/engine/persistence.py::delete_game_save": ("c", "idem `save_game`"),
}

VALIDACAO = "validação Pydantic de quando o modelo é construído; o Rust lê `data/heroes.json`, já validado"

# (regex sobre "módulo::símbolo", classe, motivo): vale para o que não tem entrada própria acima.
PADROES = [
    (r"^goa2/domain/models/(card|spell|spawn)\.py::\w+\.(validate_|ensure_|default_effect_id)", "c", VALIDACAO),
    (r"^goa2/domain/time_control\.py::\w+\.validate_", "a", "validado no `POST /games` (`server/src/rest.rs`, o 422 do Pydantic)"),
    (r"^goa2/domain/state\.py::GameState\.(unify_|validator|_migrate_|rebuild_occupancy_cache)", "c",
     "reconstrução do estado salvo em JSON (save do Python); o Rust refaz do log"),
    (r"^goa2/domain/models/enums\.py::(StepType|FilterType)$", "a", "`Step` (`src/engine/steps/mod.rs`) e `Filter` (`src/engine/filters/mod.rs`): a tabela de tipos fechados confere valor a valor"),
    (r"^goa2/domain/models/enums\.py::(TeamColor|GamePhase)$", "a", "`Color`/`Team` (`src/data.rs`) e `Phase` (`src/domain/state.rs`)"),
    (r"^goa2/domain/models/base\.py::", "a", "`Entity`/`EntityKind` (`src/domain/state.rs`)"),
    (r"^goa2/domain/factory\.py::", "a", "criação inline em `create_game` e nos passos de peça (`src/domain/state.rs`)"),
    (r"^goa2/domain/board\.py::Board\.get_", "a", "`Board::tile`/`neighbors` (`src/domain/board.rs`)"),
    (r"^goa2/engine/step_types\.py::", "c", "união discriminada para (de)serializar passos no save em JSON; o Rust não serializa a pilha"),
    (r"^goa2/engine/filters_base\.py::(_any_filter_adapter|revalidate_|dump_filter)", "c", "(de)serialização de filtros para o save em JSON"),
    (r"^goa2/engine/effects\.py::(register_|CardEffectRegistry\.register|_nested_steps)", "c", "registro dos efeitos por decorador; o Rust usa `HEROES` e `data/effects.json`"),
    (r"^goa2/engine/validation_types\.py::", "a", "`rules::*` devolve o motivo como texto onde o Python usa `ValidationResult`"),
    (r"^goa2/bootstrap\.py::", "c", "importa os módulos de efeitos; o Rust tem os heróis compilados"),
    (r"^goa2/draft/modes\.py::", "a", "`server/src/draft.rs` (`DraftMode`: os três modos)"),
    (r"^goa2/draft/models\.py::_empty", "a", "`server/src/draft.rs`"),
]

# (enum, membro) -> motivo curto para o relatório
def _enum(enum, membros, motivo):
    return {(enum, m): motivo for m in membros.split()}


VALORES_ENUM = {
    **_enum("InputRequestType", "ACTION_CHOICE MOVEMENT_HEX DEFENSE_CARD TIE_BREAKER SELECT_ALLY "
            "FAST_TRAVEL_DESTINATION SELECT_ENEMY UPGRADE_CHOICE",
            "d: nenhum passo do jogo emite; só a IA (`automata`) e o `scripts/playtest.py` o citam"),
    **_enum("InputRequestType", "NONE", "d: devolvido por `GameState.awaiting_input_type` sem pedido; "
            "nunca vai ao cliente"),
    **_enum("StepType", "GENERIC CREATE_MODIFIER DRAW_CARD",
            "d: valor sem classe de passo no Python"),
    **_enum("StepType", "RESPAWN_MINION", "d: a classe existe, ninguém a monta (o jogo usa `RESPAWN_MINION_AT_HEX`)"),
    **_enum("StepType", "ASK_CONFIRMATION", "d: só um teste do Python (`tests/engine/test_rollback.py`) a monta"),
    **_enum("StepType", "CANCEL_EFFECTS", "d: só o exemplo da docstring a monta"),
    **_enum("StepType", "LOSE_COINS REVEAL_HAND_CARD", "c: só a Cordelia (beta) os monta"),
    **_enum("StepType", "RESTORE_CARD_INITIATIVE",
            "c: caminho legado (`rules_version` abaixo de `HURRY_UP_INITIATIVE_OVERRIDE`); o Rust só joga a 12"),
    **_enum("ResolutionStep", "NONE ACTING WAITING_FOR_INPUT", "d: enum que nenhum código lê"),
    **_enum("CardKnowledgeStatus", "EXACT INFERRED UNAVAILABLE INCONSISTENT",
            "c: conhecimento de cartas da IA (`heuristic_agent`), com dono em `bot-no-rust.md`"),
}


def valor_enum(enum, member):
    return VALORES_ENUM.get((enum, member), "")


def classe_modulo(rel):
    if rel in MODULOS:
        return MODULOS[rel]
    if rel.startswith("goa2/data/heroes/") and rel.split("/")[-1] not in ("__init__.py", "registry.py"):
        return ("a", "dados do herói: exportados para `data/heroes.json` (`tools/conferencia/export_heroes.py`)")
    if rel == "goa2/data/heroes/registry.py":
        return ("a", "`src/data.rs` (`data::heroes()`) e `src/effects/mod.rs` (`hero_is_ready`)")
    m = re.fullmatch(r"goa2/scripts/(\w+)_effects\.py", rel)
    if m:
        return ("a", f"auxiliar do herói: portado em `src/effects/{m.group(1)}.rs` (os ids estão na tabela de efeitos)")
    m = re.fullmatch(r"goa2/server/(\w+\.py)", rel)
    if m and m.group(1) in DONOS_SERVIDOR:
        return ("a", "portado com outro nome em " + DONOS_SERVIDOR[m.group(1)])
    return None


def classificar(rel, full, kind, found, dead, mod_class, size):
    """(classe, motivo) de um símbolo."""
    v = SIMBOLOS.get(f"{rel}::{full}")
    if v:
        return v
    if found:
        return ("a", "")
    if mod_class:
        return mod_class
    for pat, cls, why in PADROES:
        if re.search(pat, f"{rel}::{full}"):
            return (cls, why)
    if dead:
        return ("d", "nenhuma referência em `src/`")
    return ("b", "")


# ---------------------------------------------------------------- cobertura (relatorio_cobertura.py)

# "módulo::função" -> (classe, motivo ou como alcançar). Classe 1: regra alcançável nunca exercitada;
# 2 beta; 3 defesa ou morto; 4 ferramenta ou IA. A chave é o caminho como o `ast` o vê
# (`goa2/engine/steps/cards.py::ResolveCardStep.resolve`).
NAO_COBERTO = {
    **{f"goa2/{k}": ("3", "nenhum chamador (só aparece em comentário)") for k in (
        "domain/models/unit.py::Hero.return_card_to_deck", "domain/state.py::GameState.awaiting_input_type",
        "domain/input.py::InputResponse.from_legacy", "engine/effect_manager.py::EffectManager.deactivate_effects_by_card",
        "engine/effect_manager.py::EffectManager.activate_effect_by_id",
        "engine/effect_manager.py::EffectManager.deactivate_effect_by_id")},
    "goa2/engine/effect_manager.py::EffectManager.expire_active_turn_effects": (
        "3", "legado: só com `rules_version` abaixo de 7 (`THIS_TURN_OUTLASTS_END_OF_TURN`)"),
    "goa2/engine/steps/combat.py::RespawnMinionAtHexStep._resolve_legacy": (
        "3", "legado: ninguém monta o passo sem `lane_bound=True` (Dodger e Gydion usam o modo da faixa)"),
    "goa2/engine/steps/combat.py::RespawnMinionStep.resolve": (
        "3", "a classe nunca é montada (o jogo usa `RespawnMinionAtHexStep`)"),
    "goa2/engine/steps/cards.py::ResolveCardTextStep.resolve": (
        "3", "o ramo é a carta sem efeito registrado; as 618 do jogo têm (o Rust aborta num `not_ported!`, que nenhuma carta alcança)"),
    "goa2/engine/steps/cards.py::LoseCoinsStep.resolve": ("2", BETA_REASON),
    "goa2/engine/steps/cards.py::RevealHandCardStep.resolve": ("2", BETA_REASON),
    "goa2/engine/steps/selection.py::AskConfirmationStep.resolve": (
        "3", "só um teste do Python monta o passo"),
    "goa2/engine/steps/cards.py::RestoreCardInitiativeStep.resolve": (
        "3", "legado: só com `rules_version` abaixo de 3 (`HURRY_UP_INITIATIVE_OVERRIDE`)"),
    "goa2/engine/validation_actions.py::ActionValidationMixin.can_repeat_action": (
        "3", "conferido na versão 5 (`repeticao-razzle-negada`, `-livre` e `-sem-pecas`: a Bain joga a We're Not Done Yet! e um override troca "
             "quem age pela Razzle no palpite; errado o palpite, a pergunta \"Choose consolation\" só aparece se alguma peça pode repetir; "
             "a mutação do braço das peças, nos dois sentidos, derruba os testes); o efeito que impede a repetição (213-224) foi conferido "
             "em `situacoes-acao`. Sobra a linha 241 (guarda)"),
    "goa2/engine/steps/combat.py::CheckMinionProtectionStep.resolve": (
        "3", "guarda: o Totem da Tali salvando o lacaio foi conferido em `situacoes-protecao`; sobram lacaio sumido, herói sem ficha e ficha "
             "que não é ficha ou está fora do tabuleiro (788, 825, 830, 833, 839)"),
    "goa2/engine/steps/movement.py::ForceDefenseCardMovementStep._build_primary_movement_steps": (
        "3", "inalcançável na versão 12: só o caminho legado (`rules_version` abaixo de `SHARED_ACTION_LIFECYCLE`) monta o movimento primário "
             "da defesa forçada; o `defesa-forcada-impedida` de `situacoes-acao` conferiu o resto"),
    "goa2/domain/hex.py::Hex._round": (
        "3", "código morto: nenhum chamador em `goa2/` nem em `automata/` (só a definição); o Rust não tem o arredondamento do hex fracionário"),
    "goa2/domain/time_control.py::finish_game_clock": (
        "1", "para o relógio da partida no fim do jogo. Alcançar: partida com relógio que acaba por `GAME_OVER` "
             "(a sonda `--relogio` parou antes)"),
    "goa2/engine/session.py::GameSession.reapply_rollback_flag": (
        "1", "reaplica o desfazer depois de recarregar a partida do save; caminho do reinício do servidor"),
}

# Veredito por função da rodada final (F15): cada função de classe 1 que aparecia na tabela foi lida linha a linha.
# Três vereditos, todos com o motivo na nota: `ALC` (classe 1) é regra alcançável que nenhuma gravação exercitou;
# `GUARDA` (classe 3) é saída defensiva (retorno vazio, `raise`, `except`, log, variável de ambiente torta, arquivo
# ilegível); `V12` (classe 3) é caminho que a versão 12 das regras não alcança (formato antigo de save, legado,
# interface sem chamador). O que ficou na classe 1 sem entrada aqui cai nos padrões abaixo, que dizem como alcançar.
ALC = "alcançável, sem prova: "
GUARDA = "guarda: "
V12 = "inalcançável na versão 12: "


def _veredito(classe, nota, *chaves):
    for k in chaves:
        NAO_COBERTO.setdefault(f"goa2/{k}", (classe, nota))


_V12_MIGRACAO = V12 + "migração do formato antigo de save (uma `lane` só), que o `model_validator(before)` aplica; o jogo cria o estado já em `lanes`"
_V12_UMA_FAIXA = V12 + "propriedade da faixa única do formato antigo (levanta `RuntimeError` com mais de uma faixa); as regras usam `battle_zones`/`wave_counters` por `lane_id`"
_V12_SERIAL = V12 + "serialização e revalidação Pydantic do filtro (save e validação do modelo); o Rust guarda o filtro como enum, sem ida e volta em JSON"
_V12_VALIDACAO = V12 + VALIDACAO
_V12_SEM_CHAMADOR = V12 + "sem chamador exercitado: os filtros e passos usam `get_topology_service()` direto"

_veredito("3", _V12_MIGRACAO, "domain/board.py::Board._migrate_legacy_lane", "domain/state.py::GameState._migrate_legacy_lane_fields")
_veredito("3", _V12_UMA_FAIXA, "domain/board.py::Board.lane", "domain/state.py::GameState.active_zone_id", "domain/state.py::GameState.wave_counter")
_veredito("3", _V12_SERIAL, "engine/filters_base.py::_any_filter_adapter", "engine/filters_base.py::dump_filter_grid",
          "engine/filters_base.py::revalidate_filter", "engine/filters_composite.py::AndFilter._serialize_filters",
          "engine/filters_hex.py::HexBatchCompletableFilter._serialize_slot_filters",
          "engine/filters_hex.py::TokenRemovalCompletableFilter._serialize_slot_filters",
          "engine/steps/markers.py::PlaceTokenBatchStep._serialize_slot_filters")
_veredito("3", _V12_VALIDACAO, "domain/models/card.py::Card.validate_tier_color_match", "domain/models/spell.py::SpellCard.default_effect_id_to_card_id")
_veredito("3", _V12_SEM_CHAMADOR, "engine/topology.py::are_adjacent", "engine/topology.py::get_traversable_neighbors", "engine/topology.py::is_straight_line")
_veredito("3", V12 + "passo marcado como obsoleto no próprio código; a viagem rápida usa `FastTravelSequenceStep`", "engine/steps/movement.py::FastTravelStep.resolve")
_veredito("3", V12 + "só `TargetType.HEX`, que nenhuma das 14 montagens de `MultiSelectStep` das cartas usa (`not_ported!` do Rust, veredito em `NAO_PORTADO`)",
          "engine/steps/selection.py::MultiSelectStep._get_candidates")
_veredito("3", V12 + "carta sem efeito registrado: as 618 cartas do jogo têm (mesmo caso de `ResolveCardTextStep`)", "engine/steps/cards.py::build_card_action_steps")
_veredito("3", V12 + "ramo de mapa próprio (obstáculo solto no JSON, `battle_zones` de faixa desconhecida): nenhum dos 6 mapas do jogo usa", "engine/map_loader.py::load_map")
NAO_COBERTO.update({
    "goa2/scripts/gydion_effects.py::WishEffect.build_steps": ("1", ALC + "a ultimate Wish (monta `WishSequenceStep`); mesa dirigida do Gydion no último nível"),
    "goa2/scripts/takahide_effects.py::ReadyForWarEffect.on_ultimate_unlocked": (
        "3", V12 + "o fim da rodada devolve as cartas antes de o herói subir de nível, então a Silver nunca está no descarte nem na jogada (679-692)"),
    "goa2/scripts/tali_effects.py::ReignOfWinterEffect.should_offer_passive": (
        "3", V12 + "651 é guarda e 663-676 só rodam com `rules_version` abaixo de `TARGET_DEFEAT_LOG`"),
    "goa2/domain/views.py::_build_card_reveal_view": ("2", BETA_REASON + " (só a `RevealHandCardStep` da Cordelia preenche `card_reveal`)"),
    "goa2/engine/steps/phases.py::FinalizeHeroTurnStep.resolve": ("1", ALC + "zera `passive_uses_this_turn` da carta e do efeito que concedeu a passiva (116, 122); a linha 131 é do beta (`card_reveal`)"),
})

_GUARDAS = {
    "domain/hex.py::Hex.direction_to": "`except ValueError` de casa que não está em linha reta devolve `None`",
    "domain/hex.py::Hex.ring": "anel de raio 0 ou negativo (nenhum alcance de carta pede)",
    "domain/input.py::parse_hex_selection": "seleção que já é `Hex` ou que não converte devolve a entrada ou `None`",
    "domain/models/unit.py::Hero.resolve_current_card": "sem carta do turno retorna; turno de numeração zero levanta",
    "engine/effect_manager.py::EffectManager.award_minion_defeat_bounties": "sem matador, sem herói ou sem carta do bônus: `return`/`continue`",
    "engine/effects.py::CardEffectRegistry._register": "registro duplicado de efeito levanta `ValueError` na carga do módulo",
    "engine/overrides.py::summarize_op": "rótulo sem argumento que case com o texto: devolve o rótulo cru",
    "engine/map_logic.py::get_push_target_zone_id": "faixa sem zona alvo devolve `(None, False)`",
    "engine/filters_geometry.py::LineBehindTargetFilter.apply": "alvo, casa ou linha ausente devolve `False`; a entrada como `Hex` em vez de id é a mesma conta",
    "engine/filters_geometry.py::StraightLinePathFilter.apply": "origem, destino ou linha ausente devolve `False`",
    "engine/filters_geometry.py::BetweenHexesFilter.apply": "extremo ausente ou fora da linha devolve `False`",
    "engine/filters_geometry.py::BetweenHexesFilter._resolve_hex": "id que não resolve devolve `None`",
    "engine/filters_geometry.py::CoMoverValidHexFilter._path_clear": "casa fora da linha devolve `False`",
    "engine/filters_hex.py::HexBatchCompletableFilter._chosen_hexes": "escolha em dict ou ausente devolve lista vazia",
    "engine/filters_hex.py::MovementPathFilter._get_reachable": "sem quem anda no tabuleiro devolve conjunto vazio",
    "engine/handler.py::_clear_after_abort": "pilha sem passo de ação a restaurar: `return`",
    "engine/steps/base.py::isolate_steps": "lista de passos vazia devolve o mapa vazio",
    "engine/steps/combat.py::AttackSequenceStep.resolve": "sem alvo possível o passo termina; só aborta se obrigatório",
    "engine/steps/combat.py::_respawn_minions_at_spawn_points": "lista pendente vazia e casa sem ponto de renascimento: `return`/`continue`",
    "engine/steps/markers.py::PlaceRunesStep.resolve": "escolha inválida ou sem runa disponível termina o passo",
    "engine/steps/markers.py::PlaceTokenBatchStep.resolve": "sem candidata ou lote sem casa legal termina (aborta se obrigatório)",
    "engine/steps/movement.py::MoveTowardTargetStep.resolve": "sem alvo, sem caminho ou `ValueError` do caminho termina o passo",
    "engine/steps/movement.py::ResolveTurnStartHexStep.resolve": "unidade sem posição de início do turno falha o passo",
    "engine/steps/phases.py::restore_action_context": "pilha de contexto vazia: `return`",
    "engine/steps/pieces.py::SetActingPieceStep.resolve": "peça inexistente ou não escolhida termina (aborta se obrigatório)",
    "engine/steps/utility.py::AddContextValueStep.resolve": "chave ausente começa de zero e o passo termina",
    "engine/steps/utility.py::CheckContextConditionStep.resolve": "chave ausente vale zero e o passo termina",
    "engine/validation_displacement.py::DisplacementValidationMixin.can_be_placed": "entidade ou casa fora do tabuleiro: `deny`",
    "engine/validation_displacement.py::DisplacementValidationMixin.can_be_moved": "entidade ausente nega e sem efeito restritivo permite (saídas antecipadas)",
    "engine/validation_displacement.py::DisplacementValidationMixin.can_be_pushed": "entidade ausente nega e sem efeito restritivo permite (saídas antecipadas)",
    "engine/validation_displacement.py::DisplacementValidationMixin.can_be_swapped": "entidade ausente nega e sem efeito restritivo permite (saídas antecipadas)",
    "engine/validation_targeting.py::TargetingValidationMixin.can_be_targeted": "ator ou alvo ausente ou fora do tabuleiro nega; `continue` de efeito que não casa",
    "server/app.py::_game_ttl_days": "variável `GOA2_GAME_TTL_DAYS` torta cai no padrão",
    "server/replay.py::_replay_ttl_days": "variável `GOA2_REPLAY_TTL_DAYS` torta cai no padrão",
    "server/rate_limit.py::create_limit_per_hour": "variável de limite torta cai no padrão",
    "server/overrides.py::override_proposal_timeout_seconds": "variável de prazo torta cai nos 120 s",
    "server/app.py::lifespan": "cancelar a aquecida (`warmup`) no desligamento do servidor",
    "server/replay.py::_engine_revision": "falha ao ler a revisão do git devolve `unknown`",
    "server/replay.py::_read_log_records": "log ilegível ou vazio devolve `None`/lista vazia",
    "server/replay.py::ReplayRecorder._append": "erro de disco ao gravar o log é registrado e a partida segue",
    "server/bug_reports.py::_count_replay_decisions": "log ilegível ou linha torta: `None`/`continue`",
    "server/bug_reports.py::list_reports": "relatório torto no disco é pulado",
    "server/bug_reports.py::load_report": "relatório torto no disco devolve `None`",
    "server/game_logger.py::GameLogger._save_json": "erro de disco ao gravar o JSON do log é registrado",
    "server/draft_ws.py::_send_json": "socket que caiu devolve `False`",
    "server/shares.py::_load_meta_from": "meta ausente ou torta no disco devolve `None`",
    "server/shares.py::_remove_game_index": "índice ausente ou torto no disco",
    "server/shares.py::group_path": "grupo ausente no disco devolve `None`",
    "server/shares.py::bake_share": "limpeza do share pela metade quando o `bake` falha no meio",
    "server/shares.py::share_for_game.indexed": "índice torto ou apontando para share sumido é apagado e refeito",
    "server/share_bake.py::bake_replay_share": "falha do processo de `bake` devolve o dicionário de erro",
    "server/routes_shares.py::get_shared_state": "share com posição faltando no disco responde 500",
    "server/routes_replays.py::list_replays": "log torto no diretório é pulado",
    "server/ws.py::_send_captured_broadcast": "socket que caiu na hora do envio é tirado da sala",
    "server/draft_ws.py::broadcast_draft": "socket que caiu na hora do envio é tirado do draft",
    "server/time_control.py::_deadline_worker": "partida removida ou sem prazo: `return`; erro do prazo é registrado",
    "server/time_control.py::_timeout_selection": "pedido sem opção legal de prazo levanta `ValueError` (o `pass` explícito vale antes)",
}
for _k, _n in _GUARDAS.items():
    _veredito("3", GUARDA + _n, _k)

_ALC_LINHAS = {
    "domain/board.py::Board.get_zone_for_hex": "a zona de uma casa que está numa zona (`return z.id`); mesa dirigida que consulte a zona de um hex de batalha",
    "domain/input.py::InputOption.from_value": "opção montada de hex em dict ou de valor que não é texto (as opções dos passos já chegam prontas)",
    "domain/input.py::InputRequest.get": "`request.get(chave, padrão)`, acesso tipo dicionário ao pedido",
    "domain/input.py::InputRequest.to_dict": "`valid_hexes` e `options` do pedido na forma legada",
    "domain/input.py::selection_value": "resposta que já é `Hex` volta como `{q, r, s}`",
    "domain/models/card.py::Card.current_tier": "tier sem carta melhorada (`return self.tier`)",
    "domain/models/card.py::Card.current_effect_text": "texto sem carta melhorada (`return self.effect_text`)",
    "domain/models/card.py::Card.get_base_stat_value": "valor base de `RADIUS` e das ações de movimento e ataque da carta",
    "domain/models/marker.py::Marker.get_stat_effects": "marcador com efeito de valor fixo (`fixed_value`)",
    "domain/models/unit.py::Hero.discard_card": "descartar a carta do turno (`current_turn_card = None`)",
    "domain/models/unit.py::Hero.retrieve_cards": "recolher a carta do turno que ainda está jogada",
    "domain/models/unit.py::Hero.swap_cards": "troca com carta que está no slot da carta do turno ou da extra",
    "domain/models/unit.py::Hero.swap_cards.get_loc": "localizar a carta no descarte e fora de qualquer pilha",
    "domain/state.py::GameState._set_tile_occupant": "ocupante gravado na casa",
    "domain/state.py::GameState.get_card_by_id": "achar a ultimate pelo id",
    "domain/state.py::GameState.get_performing_card": "achar a carta em jogo pelo `card_id` do contexto",
    "domain/state.py::GameState.unify_card_references": "revalidação do estado depois de override: `extra_turn_card` e `pending_second_cards`",
    "draft/service.py::_ensure_captains": "capitão duplicado no mesmo time depois da saída de um jogador",
    "engine/effect_manager.py::EffectManager.create_effect": "efeito com origem de tabuleiro (`origin_id`) e com barreira (`barrier_origin_id`)",
    "engine/effects.py::_defense_stats_unit_id": "quem defende em carta de defesa jogada por outro (`return defender.id`)",
    "engine/filters_cards.py::CardsInContainerFilter.apply": "contêiner `DECK` do filtro de cartas",
    "engine/filters_composite.py::CountMatchFilter.apply": "restaura a casa de origem do contexto depois da contagem aninhada",
    "engine/filters_geometry.py::NotInStraightLineFilter.apply": "origem vinda de `origin_key` do contexto em vez do ator",
    "engine/filters_geometry.py::SameDirectionFromOriginFilter.apply": "origem vinda de `origin_key` do contexto em vez do ator",
    "engine/filters_geometry.py::MaxEmptySpacesInLineFilter.apply": "origem por `origin_key`, linha que passa por casa de obstáculo (`is_obstacle`)",
    "engine/filters_geometry.py::SpaceBehindEmptyFilter.apply": "origem por `origin_key` ou pelo ator",
    "engine/filters_geometry.py::RelativeDistanceFilter.apply": "origem vinda de `origin_key` do contexto em vez do ator",
    "engine/filters_geometry.py::ClearLineOfSightFilter.apply": "origem vinda de `origin_key` do contexto em vez do ator",
    "engine/filters_geometry.py::FarthestEmptyAdjacentFilter.apply": "origem por `origin_key` ou pelo ator",
    "engine/filters_hex.py::ObstacleFilter.apply": "candidata que não é casa (`return self.is_obstacle`)",
    "engine/filters_hex.py::TerrainFilter.apply": "candidata que não é casa (`return self.is_terrain`)",
    "engine/filters_hex.py::AdjacentToTerrainFilter.apply": "casa vizinha de terreno e candidata em outra forma",
    "engine/filters_hex.py::AdjacentToObstaclesFilter.apply": "candidata como `Hex` e vizinha que é obstáculo",
    "engine/filters_hex.py::RangeFilter._resolve": "alcance sem mínimo nem máximo explícitos",
    "engine/filters_hex.py::AdjacentSpawnPointFilter.apply": "candidata como id de entidade e vizinha com ponto de renascimento",
    "engine/filters_hex.py::SpawnPointTeamFilter.apply": "ponto de renascimento do outro time (`return not is_same_team`)",
    "engine/filters_hex.py::HasEmptyNeighborFilter.apply": "candidata como `Hex` em vez de id",
    "engine/filters_units.py::AdjacentToTokenFilter.apply": "candidata como `Hex` em vez de id",
    "engine/handler.py::_clear_to_pending_combat": "conferido na versão 5 (`aborto-combate`: a Min defende com a Poof e um override a tira do alcance com o pedido da Bomba de Fumaça aberto; o motor descarta o trabalho de reação e o combate resolve); sobra a linha 163 (o `SetActorStep` de `_pre_defense_actor` logo depois do combate, que só aparece com defensor de outro time agindo)",
    "engine/hero_pieces.py::create_hero_pieces": "peça que já existe é reaproveitada (partida recarregada de save)",
    "engine/overrides.py::_apply_add_effect": "payload de efeito inválido no override `add_effect` (`invalid_args`); o Rust devolve o mesmo código (`server/tests/overrides.rs`)",
    "engine/overrides.py::_apply_end_turn": "override `end_turn`: zera o contexto e empilha `FindNextActorStep`",
    "engine/overrides.py::_apply_move_card": "mover carta para o slot jogado vazio (`played_cards.append(None)`)",
    "engine/overrides.py::_detach_card": "tirar a carta do slot da carta extra do turno",
    "engine/overrides.py::apply_override_decision": "argumentos do override rejeitados pela validação do Pydantic (`invalid_args`)",
    "engine/phases.py::commit_card": "`COMMIT_CARD` fora da fase, herói ausente, terceira carta ou depois de passar (avisos e `ValueError`)",
    "engine/phases.py::uncommit_card": "desfazer a carta fora da fase, de herói ausente ou a segunda carta pendente (152-157)",
    "engine/rules.py::_controller_id": "controlador de ficha pelo dono (`owner_id`)",
    "engine/rules.py::can_perform_card_primary": "carta só de habilidade (`ActionType.SKILL`)",
    "engine/rules.py::find_reachable_hexes": "alcance sem vizinhos livres e obstáculo no caminho",
    "engine/rules.py::find_reachable_with_mines": "alcance com mina inimiga no caminho (`is_enemy_mine`)",
    "engine/session.py::GameSession._determine_winner": "vencedor pelos contadores de vida (a função inteira nunca roda: o fim por contador vem de outro caminho)",
    "engine/session.py::GameSession.rollback": "desfazer sem snapshot levanta `ValueError` (REST 400, WS `ERROR`)",
    "engine/setup.py::_normalize_game_type": "`game_type` fora de QUICK/LONG levanta `ValueError`; o Rust confere no `POST /games`",
    "engine/setup.py::GameSetup.create_game": "semente derivada do id quando não vem `seed` (146, 155) e mapa sem faixa (160)",
    "engine/stats.py::_matches_affects_filter": "conferido na versão 5 (`efeitos-filtros`: os nove `affects`, fonte aliada e inimiga, com o pedido que ficou em aberto de cada jogada conferido); sobram 102 (fonte ou alvo sumido) e 141 (filtro desconhecido): guardas",
    "engine/stats.py::get_computed_stat": "conferido na versão 6 (`efeitos-piso`: o piso `apply_stat_value_only_if_result_at_least`, aceito e recusado, em movimento e iniciativa); sobram 262 (o bônus de ação básica, só da carta `is_basic`: a família Broom da Cordelia, beta) e as guardas 169, 229, 279 e 286",
    "engine/steps/cards.py::DiscardCardStep.resolve": "descartar a carta do turno (`discard_source = current_turn`)",
    "engine/steps/cards.py::DiscardCardStep.resolve._find": "achar a carta no slot do turno",
    "engine/steps/cards.py::ForceDiscardOrDefeatStep.resolve": "matador vindo do contexto (`killer_key`)",
    "engine/steps/cards.py::PerformCardActionStep.resolve": "carta de outro slot sem efeito, ação restrita e a mesma oferta repetida (2160-2164)",
    "engine/steps/cards.py::PerformPrimaryActionStep.resolve": "carta com ação principal de habilidade (`ActionType.SKILL`)",
    "engine/steps/cards.py::ResolveCardStep.resolve": "carta de defesa jogada no lugar da ação (909-911)",
    "engine/steps/cards.py::ResolveCardStep.resolve.compute_option": "opção de defesa (`StatType.DEFENSE`)",
    "engine/steps/cards.py::ResolvePreActionDiscardStep.resolve": "o Disruptor sem carta para descartar derrota o herói; `abort_on_defeat`",
    "engine/steps/cards.py::RetrieveUnresolvedCardStep.resolve": "escolha inválida da carta a recuperar pede de novo",
    "engine/steps/cards.py::SetCardInitiativeStep._overwrite_until_end_of_turn": "iniciativa reescrita até o fim do turno (efeito com duração)",
    "engine/steps/cards.py::SwapCardStep.resolve.find_card": "achar a carta do turno pelo id",
    "engine/steps/cards.py::SwapItemCardStep.resolve": "item que troca com carta do descarte (`discard_pile[index] = item_card`)",
    "engine/steps/cards.py::SwapWithDeckCardStep._resolve_hero": "herói vindo de `hero_key` ou do ator",
    "engine/steps/cards.py::SwapWithDeckCardStep.resolve": "carta que sai vinda do contexto; cartas fora do baralho ou do jogo",
    "engine/steps/cards.py::_clear_steps": "limpar sem quem age no tabuleiro (o Rust grava a lista vazia, corrigido na F15; `tests/overrides.rs`)",
    "engine/steps/combat.py::RespawnMinionAtHexStep._resolve_lane_bound": "conferido na versão 5 (`necromancia-refeita`: a casa e o lacaio da Necromancy do Dodger, o passo refeito por override com a casa guardada e o esquecimento dela quando sobra um candidato só). Sobram 1365-1366 (lacaio que não está no limbo: o Python gasta o respawn, o Rust recusa a resposta antes do motor, `Invalid selection`, diferença de propósito da seção 7 do desenho do servidor) e as guardas 1323, 1334-1335 e 1345-1346",
    "engine/steps/combat.py::RestoreSpentLifeCounterStep.resolve": "herói vindo de `hero_key` ou do ator",
    "engine/steps/combat.py::ReturnMinionToZoneStep.resolve": "sem destino legal e hex inválido pede de novo",
    "engine/steps/combat.py::_token_on_hex": "ficha na casa de renascimento",
    "engine/steps/effects.py::CreateEffectStep.resolve.resolve_steps": "passos aninhados dentro de passos do efeito (168-169)",
    "engine/steps/effects.py::MarkPassiveUsedStep.resolve": "passiva concedida por efeito de outra carta (`provider_effect`)",
    "engine/steps/effects.py::OfferPassiveStep.resolve": "passiva concedida por efeito de outra carta (`provider_effect`)",
    "engine/steps/markers.py::PlaceTokenStep.resolve": "casa com ficha já posta reaproveita a ficha (`output_key`)",
    "engine/steps/markers.py::PlaceTokensInLineStep.resolve": "origem de `origin_key` ou do ator",
    "engine/steps/markers.py::PlaceTurretStep.resolve": "conferido na leitura da versão 6: as duas montagens (Trinkets, Salvage e Redeploy) levam `owner_id`, vêm de um `SelectStep` obrigatório de casa livre; sobra 796 (o passo pulado por `active_if_key` quando a opção escolhida não é a de pôr a Turret: alcançável, falta a mesa do Trinkets que escolhe a opção 2 ou 3); 800, 807-808, 812 e 814 são guarda",
    "engine/steps/markers.py::RemoveTurretStep.resolve": "saída `output_key` com a Turret retirada",
    "engine/steps/movement.py::MinePathChoiceStep._get_moving_unit_id": "quem anda vindo de `unit_key`",
    "engine/steps/movement.py::MinePathChoiceStep.resolve": "sem mina no caminho e escolha torta pede de novo",
    "engine/steps/movement.py::MoveUnitStep.resolve": "movimento bloqueado pela validação (`move_validation`), com aborto se obrigatório",
    "engine/steps/movement.py::PlaceUnitStep.resolve": "quem é colocado vindo do ator",
    "engine/steps/movement.py::ResolveDisplacementStep.resolve": "casa escolhida no deslocamento e sem espaço na zona (1680-1764)",
    "engine/steps/movement.py::TriggerMineStep.resolve": "minas e vítima vindas do contexto",
    "engine/steps/phases.py::EndPhaseCleanupStep._retrieve_cards": "carta do turno ainda jogada no fim da rodada expira seus efeitos (215)",
    "engine/steps/pieces.py::ChooseActingPieceStep.resolve": "escolha inválida da peça (Razzle) pede de novo",
    "engine/steps/pieces.py::RazzleMirroredPushStep._preview_push": "conferido na versão 6 (`situacoes-razzle`: a mina no meio do caminho e a mina no fim, que o empurrão solta); sobra 415 (`are_connected` falso: só um efeito de topologia dividindo a linha do empurrão) e guardas 402, 406 (alvo sem casa, direção que não é de vizinho) e 413 (o fim do mapa: o contorno dos 6 mapas é terreno, nunca casa livre)",
    "engine/steps/pieces.py::RemoveHeroPieceStep.resolve": "Razzle com uma só peça e remoção inválida (512, 541-542)",
    "engine/steps/pieces.py::SpawnHeroPieceStep._origin_hex": "origem vinda de `origin_key`",
    "engine/steps/pieces.py::SpawnHeroPieceStep.resolve": "casa inválida de nascimento da peça pede de novo",
    "engine/steps/reactions.py::ReactionWindowStep.resolve": "janela de reação sem carta elegível e resposta inválida",
    "engine/steps/selection.py::ChooseCardColorStep.resolve": "cor inválida pede de novo",
    "engine/steps/selection.py::ChooseRuneStep.resolve": "contagem de runas escolhidas em `matches_output_key`",
    "engine/steps/selection.py::GuessCardColorStep._valid_colors": "cores sem filtro por mão (`list(VALID_COLORS)`)",
    "engine/steps/selection.py::MultiSelectStep.resolve": "seleção preenchida de antemão, resposta inválida e aborto obrigatório",
    "engine/steps/selection.py::ResolveTieBreakerStep.resolve": "empate com um só time representado e vencedor desconhecido",
    "engine/steps/selection.py::SelectStep.resolve": "conferido na versão 5 (`torta-machado-*` e `torta-movimento`: a bateria de respostas tortas a `SELECT_NUMBER`, `SELECT_UNIT`, `SELECT_CARD` e `SELECT_HEX`; o Python aceita `true`, `1.5` e `\"1\"` como o número 1 e o Rust recusa, diferença de propósito). Sobram 155 e 158 (passo condicional pulado) e 349 (carta escolhida sozinha, `auto_select_if_one` com alvo de carta)",
    "engine/steps/spells.py::CastSpellStep._caster_id": "conjurador vindo de `caster_key` ou do ator",
    "engine/steps/spells.py::CastSpellStep.resolve": "pedido de escolha da magia (99)",
    "engine/steps/spells.py::RemovePreparedSpellsStep._caster_id": "conjurador vindo de `caster_key` ou do ator",
    "engine/steps/spells.py::RemovePreparedSpellsStep.resolve": "pedido de escolha das magias a remover (304) e fim com eventos (324)",
    "engine/steps/spells.py::WishSequenceStep.resolve": "a sequência do Wish (dono do grimório e magias permitidas)",
    "engine/steps/utility.py::ApplyAfterAttackCardTextStep.resolve": "alvo gravado como o defensor (1071-1076)",
    "engine/steps/utility.py::CheckAdjacencyStep.resolve": "unidade A vinda de `unit_a_key`",
    "engine/steps/utility.py::CheckUnitTypeStep.resolve": "tipo esperado `MINION` e tipo desconhecido (padrão falso)",
    "engine/steps/utility.py::CombineBooleanContextStep.resolve": "operação `OR` e operação desconhecida (padrão `AND`)",
    "engine/steps/utility.py::ComputeDistanceStep.resolve": "distância até hex literal ou até outra unidade (322-333)",
    "engine/validation_effects.py::EffectValidationMixin._get_origin_hex": "origem do escopo do efeito (`scope.origin_hex`)",
    "engine/validation_effects.py::EffectValidationMixin._get_zone_for_hex": "zona da casa de um efeito de escopo de zona",
    "engine/validation_effects.py::EffectValidationMixin._matches_affects_filter": "conferido na versão 5 (`efeitos-filtros`: um `target_prevention` global por variante de `affects`, com a ação de ataque oferecida ou não conferida a cada jogada); sobram 145 (fonte ou alvo sumido) e 182 (filtro desconhecido): guardas",
    "engine/validation_movement.py::MovementValidationMixin.can_move": "ação negada e efeito que impede o movimento (84)",
    "engine/validation_terrain.py::TerrainValidationMixin.is_passable_token": "ficha de `token_pool` passável (`token.is_passable`)",
    "scripts/dodger_effects.py::_is_empty_for": "casa vazia para o Dodger (`not tile.is_occupied and not tile.is_terrain`)",
    "scripts/ignatia_effects.py::_FireAttackEffect._first_target_keys": "chave do primeiro alvo da variante (`ign_{slot}_v1`)",
    "scripts/ignatia_effects.py::_RangeExtremeAttackEffect._first_target_keys": "chave do primeiro alvo da variante (`ign_{slot}_v1`)",
    "scripts/min_effects.py::_smoke_bomb_swap_defense_steps": "Smoke Bomb trocada por defesa marca `defense_invalid`",
    "scripts/snorri_effects.py::RuneSigilsEffect.build_steps": "passo extra de Rune Sigils (829)",
    "scripts/tigerclaw_effects.py::EvadeEffect.build_defense_steps": "defesa marcada `defense_invalid`",
    "scripts/tigerclaw_effects.py::SidestepEffect.build_defense_steps": "defesa marcada `defense_invalid`",
    "scripts/wasp_effects.py::ReflectProjectilesEffect.build_defense_steps": "defesa marcada `defense_invalid`",
    "server/draft_registry.py::DraftRegistry.remove": "remover o draft do registro",
    "server/draft_ws.py::draft_ws": "WebSocket em draft inexistente fecha com 4004",
    "server/rate_limit.py::CreationLimiter._expire": "acerto antigo sai da janela de uma hora",
    "server/rate_limit.py::CreationLimiter._maybe_sweep": "varredura do limitador depois de crescer",
    "server/rate_limit.py::CreationLimiter.retry_after": "IP sem acerto na janela é esquecido",
    "server/routes_bug_reports.py::delete_bug_report": "relatório inexistente (`deleted=False`)",
    "server/routes_bug_reports.py::update_bug_report": "relatório inexistente (`report=None`)",
    "server/routes_games.py::pass_turn": "`PASS` com relógio vencido (388) e o caminho feliz do `pass` por REST (400-408)",
    "server/routes_games.py::rollback_action": "desfazer sem snapshot responde 400",
    "server/routes_overrides.py::_decision_label": "rótulos de decisão `pass`, carta escondida e falha de leitura",
    "server/routes_overrides.py::get_override_history": "jogo inexistente (404) e histórico vazio",
    "server/routes_replays.py::_get_cursor": "cursor reaproveitado quando o log só cresceu (111-116) e expulsão do cache (123)",
    "server/routes_replays.py::_game_lock": "expulsão do cache de travas (90)",
    "server/routes_replays.py::get_replay_meta": "log sem cabeçalho `setup` responde 422",
    "server/routes_replays.py::get_replay_state": "log inválido responde 422/erro (223-226)",
    "server/share_mint.py::_mint_replay_share": "falha do `bake` (422) e do pool de processos (500)",
    "server/shares.py::revoke_share": "share inexistente devolve `False` (404)",
    "server/shares.py::share_for_game": "índice do share existente que falha ao gravar (566-571)",
    "server/time_control.py::_apply_planning_timeout": "prazo de planejamento esgotado: o herói passa a vez (386-389)",
    "server/time_control.py::apply_due_timeouts": "prazo vencido de outra partida (508), reconciliação e teto de segurança (555)",
    "server/time_control.py::resume_timers": "pedido com crédito de resposta já dado (815)",
    "server/visibility.py::events_for_viewer": "evento que passa inteiro ao espectador (242-243)",
    "server/visibility.py::input_request_for_viewer": "pedido sem o que esconder volta como está (52)",
    "server/ws.py::_capture_broadcast": "o jogador da vez vai primeiro (297) e `client_action_id` na mensagem (313)",
    "server/ws.py::_handle_commit_card": "herói ausente responde `Hero not found` (454)",
    "server/ws.py::_handle_override_message": "pausar sem relógio, pausar partida parada e aplicar a proposta (857-875)",
    "server/ws.py::game_ws": "jogo inexistente fecha com 4004 (921-923), `POINTER` com `target_hero_id` e `zone` (1040-1041), relógio vencido na jogada (1116, 1154) e erros de mensagem fora de ordem (991, 1016, 1020, 1201-1202, 1260-1266)",
    "server/ws.py::broadcast": "difusão avulsa (`broadcast`), sem chamador nas rotas das sondas",
}
for _k, _n in _ALC_LINHAS.items():
    _veredito("1", ALC + _n, _k)

_veredito("3", V12 + "114 e 117 nenhum dos 3 chamadores (`MoveUnitStep`, o passo da ficha e o respawn do lacaio) leva à saída: cada um separa antes o `start == end` e o alcance vem de uma casa já escolhida num `SelectStep` (com alcance 0 não há casa); "
          "124-125, 155 e 160-174 só rodam sem `state` (o `topology` é nulo): os 3 chamadores passam `state`, e todo `GameState` tem `validator`. Lido, não provado por partida",
          "engine/rules.py::validate_movement_path")
_veredito("3", V12 + "197-200 só com uma ficha como quem age (o jogo só põe herói, peça ou lacaio em `current_actor_id` e `source_id`; o `add_effect` do override com ficha de fonte o Rust recusa, diferença de propósito de `efeitos-completos`); "
          "202-203 só com um id que não é entidade mas é herói, e todo herói é entidade",
          "engine/rules.py::_entity_team")
_veredito("3", V12 + "as seis montagens do jogo (Takahide, Garrus, Rowenna, Brogan) contam só o descarte (`CardContainerType.DISCARD`); a mão, o baralho e as jogadas (1479-1489) e as guardas (1464-1465, 1474-1475, 1491) nenhuma carta monta",
          "engine/steps/cards.py::CountCardsStep.resolve")
_veredito("3", GUARDA + "conferido na versão 6 (`situacoes-razzle`: a Magic Trick com o inimigo ao lado e uma mina atrás dele, empurrão de 1 casa e de 2, a resposta torta a `SELECT_UNIT` e a `SELECT_NUMBER` em número e em texto; "
          "a mutação do Rust que aceita o alvo que o pedido não ofereceu, a que não solta a mina do fim e a que a trata como parede derrubam o teste). Sobram 249 (`should_skip`: o passo não leva `active_if_key`), 254 (a peça que age fora do tabuleiro: "
          "o herói derrotado não joga), 273 e 277 (o alvo está escolhido e a distância 0 é sempre legal)",
          "engine/steps/pieces.py::RazzleMirroredPushStep.resolve")
_veredito("3", V12 + "legado (`rules_version` abaixo de `SHARED_ACTION_LIFECYCLE`): o movimento primário da defesa forçada e a guarda do herói e da carta (1822-1883)",
          "engine/steps/movement.py::ForceDefenseCardMovementStep.resolve")
_veredito("3", V12 + "1034 e 1084-1088 são do legado (antes da versão 11 a ficha não bloqueava a casa e era limpa no respawn); 1051-1052 (nenhuma casa vazia) e 1072-1073 (casa que não monta um `Hex`) são guarda; o resto foi conferido em `situacoes-respawn`",
          "engine/steps/combat.py::RespawnHeroStep.resolve")
_veredito("3", GUARDA + "250-252 (o `else` sem `validator`, que nunca acontece) e 255 (casa de obstáculo que é o destino); o resto foi conferido pela fixture `efeitos-completos`",
          "engine/topology.py::TopologyService.get_traversable_neighbors")
_veredito("3", GUARDA + "só guarda ou legado (item 5 de \"Regra não conferida\"); o resto foi conferido em `situacoes-ultimatos`",
          "scripts/min_effects.py::FlurryOfBlowsEffect.get_passive_steps", "scripts/snorri_effects.py::_find_card_owner",
          "scripts/tigerclaw_effects.py::CloakAndDaggersEffect.get_passive_steps")
_veredito("3", V12 + "legado: ninguém monta o passo sem `lane_bound=True`, e o ramo antigo só roda com ele desligado",
          "engine/steps/combat.py::RespawnMinionAtHexStep.resolve")
_veredito("4", "ferramenta: só `scripts/replay.py` (e a telemetria do relógio para análise) usa; nenhuma rota chama",
          "server/replay.py::replay_game", "server/replay.py::load_clock_telemetry")
_veredito("4", "diagnóstico interno do Python (reabre o log no fim da partida e só escreve no log de erro); sem efeito na resposta de nenhuma rota",
          "server/replay.py::verify_replay", "server/replay.py::verify_replay_in_background",
          "server/replay.py::verify_replay_in_background._run")

# (regex sobre "módulo::função", classe, motivo ou como alcançar): vale para o que não tem entrada própria acima.
RESTART = ("reinício com partida acabada ou vencida e reaproveitamento do save, que a sonda de reinício (`reiniciar.py`, já medida) "
           "não alcança sem esperar o prazo; a limpeza por idade em si foi conferida na versão 5 (`gravar_limpeza.py` e `server/tests/limpeza.rs`)")
PADROES_COBERTURA = [
    (r"^goa2/engine/steps/effects\.py::CancelEffectsStep", "3", "só o exemplo da docstring monta o passo"),
    (r"^goa2/engine/steps/cards\.py::RestoreCardInitiativeStep", "3", "legado: só com `rules_version` abaixo de 3"),
    (r"^goa2/server/routes_games\.py::", "1",
     "rota REST de jogada (`gravar_rest.py` chama todas; o que sobra é ramo de erro raro). Alcançar: chamar a rota no estado do ramo"),
    (r"^goa2/server/time_control\.py::timed_rest_mutation", "1", "relógio nas rotas REST de jogada (idem `routes_games.py`)"),
    (r"^goa2/server/(registry|app)\.py::", "1",
     RESTART + ". Alcançar: `reiniciar.py` com `GOA2_GAME_TTL_DAYS` e o tempo ocioso pequenos, a partida acabada parada e o reinício depois do prazo"),
    (r"^goa2/engine/persistence\.py::", "1",
     "save do estado em JSON, do Python (o Rust guarda o log, `servidor-rust.md` 5.2). " + RESTART),
    (r"^goa2/server/replay\.py::(ReplayRecorder\.restore_from_save|cleanup_old_replays|_replay_ttl_days)", "1", RESTART),
    (r"^goa2/server/game_logger\.py::(delete_game_logs|GameLogger\.close)", "1", RESTART),
    (r"^goa2/server/(shares|bug_reports)\.py::(_ensure_legacy_shares_indexed|migrate_share_to_groups|"
     r"_normalize_decision_index|position_path)", "3", "migração de dado gravado por versão antiga do Python"),
    (r"^goa2/server/replay\.py::_apply_decision", "1",
     "as decisões do log que a sonda não grava (`timer_timeout`, `ov_patch`, `ov_unstick`, `ov_rewind`) quando o log é refeito pelo replay. "
     "Alcançar: abrir `/replays/{id}/state` de uma partida com essas decisões"),
    (r"^goa2/server/ws\.py::_normalize_ping_target", "1",
     "alvo de `POINTER` mal formado (hex fora do tabuleiro, unidade escondida). Alcançar: sonda de sala com `POINTER` torto"),
    (r"^goa2/server/ws\.py::", "1",
     "mensagem do cliente fora de ordem ou malformada, ou expiração de override. Alcançar: sonda de sala (`sala-dif-*`) com o caso"),
    (r"^goa2/server/time_control\.py::", "1",
     "retomada e prazo do relógio (`resume_timers`, prazo de planejamento). Alcançar: pausar e retomar a partida com relógio pelo override"),
    (r"^goa2/server/", "1",
     "ramo de servidor que as sondas não alcançam (erro de disco, TTL, token de outro jogo). Alcançar: sonda de erro dirigida"),
    (r"^goa2/draft/", "1", "ramo do draft que a sonda não alcança"),
    (r"^goa2/scripts/", "1",
     "ramo da carta que nenhuma partida de 1.200 + as fixtures exercitou. Alcançar: `tools/conferencia/gravar_cobertura.py <Herói>` "
     "com mais candidatas, ou uma mesa dirigida"),
    (r"^goa2/engine/(steps|filters)", "1",
     "ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta"),
    (r"^goa2/(engine|domain)/", "1", "ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida"),
]

# O padrão genérico de classe 1 também é veredito "alcançável, sem prova", com o como alcançar.
PADROES_COBERTURA = [(pat, cls, why if cls != "1" or why.startswith(ALC) else ALC + why) for pat, cls, why in PADROES_COBERTURA]

IA_MODULOS = {"goa2/domain/card_knowledge.py"}


def classe_cobertura_modulo(rel):
    v = MODULOS.get(rel)
    if v:
        return ("2" if v[1] == BETA_REASON else "4", v[1])
    if rel in IA_MODULOS:
        return ("4", IA)
    return None


# ---------------------------------------------------------------- not_ported! (inventario.py, `naoportado`)

# (começo da mensagem do `not_ported!`, quem valida antes ou como se chega lá). A mensagem é a do
# código, sem as aspas. Os sete `efeito {id}: <gancho>` de `effects/mod.rs` são o ramo "efeito sem
# braço", provado por `tests/effect_arms.rs` (nenhum herói pronto chega lá); o oitavo (a aura de
# valor) entra aqui. Vale a regra do projeto: o que se alcança por entrada de fora (WebSocket,
# REST, override, log de replay) vira `Result` ou resposta do Python, não pânico; o resto é
# invariante do programa, e o servidor isola a partida mesmo assim (`catch_unwind`).
NAO_PORTADO = [
    ("efeito {id}: ", "efeito sem braço: `tests/effect_arms.rs` chama cada gancho de cada carta dos 32 heróis prontos e "
                      "falha se algum cair aqui; herói beta não entra (`hero_is_ready`, que o `POST /games`, o draft e o replay conferem)"),
    ("aura de valor com filtro de contagem sem tradução", "dado do herói: o mesmo teste confere que toda aura dos 32 heróis "
                                                         "prontos tem bônus fixo ou filtro traduzido"),
    ("carta da Trinkets sem a Trinkets na partida", "invariante: só a mão da Trinkets tem essas cartas, e a Turret nasce com "
                                                   "ela (`State::turret`); nenhum efeito passa carta de um herói a outro"),
    ("CreateEffectStep sem ator", "invariante: só carta de herói monta o passo, com o herói como ator; o `force_actor` do "
                                  "override só aceita herói (a fuzz de overrides não chegou aqui em 8.000 partidas)"),
    ("bônus de ataque com", "invariante: as chaves de bônus só recebem inteiro ou booleano dos passos; o contexto nunca vem de fora"),
    ("ResolveDisplacementStep de não lacaio", "invariante: a lista de deslocados do fim da rodada só tem lacaios"),
    ("RespawnMinionAtHexStep de quem não é herói", "invariante: passo de carta de herói (Dodger, Gydion), com o herói como ator"),
    ("chave de contexto {k} com valor", "invariante: as chaves de entidade só recebem `Val::Entity`; a resposta de quem joga "
                                        "passa antes pela validação do `SelectStep` (`REJECT_ANSWERS_OUTSIDE_THE_OFFER`)"),
    ("viagem rápida de quem não é herói", "invariante: o filtro só é montado por cartas de herói (Fast Travel, Clear) com o herói como ator"),
    ("limpar sem quem age no tabuleiro", "ALCANÇADO por override (`force_actor`, `remove_entity` no meio do Clear): corrigido na versão 4, "
                                          "grava a lista vazia como o Python (sem origem, o `RangeFilter` não acha ficha) e a fuzz de "
                                          "overrides (`tests/random_games.rs`) e `tests/overrides.rs` cobrem"),
    ("ResolveCardTextStep sem efeito registrado", "dado embutido: as cartas dos heróis prontos têm efeito (conferido por "
                                                    "`tests/effect_arms.rs`); só a ultimate da Brynn não tem, e ela nunca é jogada"),
    ("PlaceTokenStep para fora do tabuleiro", "invariante: a casa vem de candidatos do tabuleiro (`SelectStep` revalida a resposta contra eles)"),
    ("ficha de quem não é herói", "invariante: dono da ficha é o herói que age"),
    ("MoveTokenStep para fora do tabuleiro", "invariante: a casa vem de candidatos do tabuleiro (`SelectStep` revalida a resposta contra eles)"),
    ("PlaceMarkerStep sem quem age", "invariante: só carta de herói monta o passo, com o herói como ator"),
    ("PlaceTurretStep sem a Trinkets na partida", "invariante: só a carta da Trinkets monta o passo, e a Turret nasce com ela"),
    ("chave {k} com {v:?} no lugar de casa", "invariante: as chaves de casa só recebem `Val::Hex` dos passos de seleção"),
    ("deslocamento sem quem age", "invariante: o deslocamento vem de carta de herói, com o herói como ator"),
    ("MoveUnitStep para fora do tabuleiro", "invariante: a casa vem de candidatos do tabuleiro (`SelectStep` revalida a resposta contra eles)"),
    ("MinePathChoiceStep sem ator", "invariante: o caminho de mina é escolha de um herói que anda"),
    ("distância de empurrão", "invariante: as chaves de distância só recebem inteiro dos passos"),
    ("SelectStep sem herói agindo", "invariante: todo `SelectStep` é de carta de herói; o `force_actor` só aceita herói"),
    ("MultiSelectStep de {:?}", "o Python trata também `HEX` (as casas do tabuleiro), mas as 14 montagens de `MultiSelectStep` das cartas "
                                "usam só unidade ou unidade-ou-ficha; passo de carta, nada de fora o monta"),
    ("MultiSelectStep de quem não é herói", "invariante: passo de carta de herói, com o herói como ator"),
    ("MayRepeatOnceStep de quem não é herói", "invariante: passo de carta de herói, com o herói como ator"),
]


def veredito_nao_portado(msg):
    """O veredito do `not_ported!` de mensagem `msg` (com as aspas e os escapes do código)."""
    text = msg.strip('"').replace('\\"', '"')
    for start, why in NAO_PORTADO:
        if text.startswith(start):
            return why
    return ""
