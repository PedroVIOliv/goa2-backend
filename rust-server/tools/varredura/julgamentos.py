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

REST_SEM_PAR = ("rota REST de jogada sem par no Rust (decisão de 08/12, `servidor-rust.md`: o frontend `master` joga só por WebSocket); "
                "o guia `docs/CLIENT_INTEGRATION_GUIDE.md` do Python as documenta")

SIMBOLOS = {
    "goa2/server/auth.py::PlayerContext": ("c", "injeção de dependência do FastAPI (o Rust lê o token no tratador)"),
    "goa2/server/auth.py::get_registry": ("c", "injeção de dependência do FastAPI"),
    "goa2/server/game_logger.py::GameLogger._save_json": (
        "c", "a lista de eventos `<id>.json` não é portada (`servidor-rust.md` 2.4)"),
    "goa2/server/bug_reports.py::_normalize_decision_index": (
        "c", "relatórios gravados por versões antigas do Python: o Rust não os normaliza (`servidor-rust.md` 7, F12 e)"),
    "goa2/server/shares.py::_ensure_legacy_shares_indexed": ("c", "migração de links de versões antigas do Python"),
    "goa2/server/shares.py::migrate_share_to_groups": ("c", "migração de links de versões antigas do Python"),
    "goa2/server/replay.py::verify_replay": (
        "b", "autoverificação do log depois do jogo (refaz o log e avisa se não confere); o Rust não a tem. "
             "Pequeno, fora do caminho do jogo"),
    "goa2/server/replay.py::verify_replay_in_background": ("b", "idem `verify_replay` (roda num processo à parte)"),
    "goa2/server/replay.py::_engine_revision": ("b", "idem `verify_replay` (a revisão do motor que gravou o log)"),
    **{f"goa2/server/routes_games.py::{n}": ("b", REST_SEM_PAR) for n in (
        "_result_to_response", "set_ready", "get_game_view", "commit_card", "uncommit_card", "pass_turn",
        "planning_done", "submit_input", "advance", "rollback_action", "give_gold_cheat")},
    "goa2/server/routes_games.py::create_game": ("a", "`rest::create_game` (`server/src/rest.rs`)"),
    "goa2/server/routes_games.py::get_spectator_token": ("a", "`rest::spectator_token` (`server/src/rest.rs`)"),
    "goa2/server/routes_games.py::create_player_share": ("a", "`rest_replay::create_player_share`"),
    "goa2/server/routes_games.py::_map_path": ("a", "os 6 mapas embutidos (`Board::builtin`)"),
    "goa2/server/time_control.py::timed_rest_mutation": ("b", "relógio nas rotas REST de jogada, sem par (ver a tabela de rotas)"),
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
        "1", "o `deny` por efeito que impede a repetição (linha 224) e o herói sem posição própria (234-254: a Razzle, `piece_supply > 0`, "
             "que age pelas peças). Alcançar: a Razzle numa carta que repete a ação; uma carta que repete com efeito de proibição ativo"),
    "goa2/engine/steps/combat.py::CheckMinionProtectionStep.resolve": (
        "1", "a proteção de lacaio que sacrifica a ficha (`sacrifice_origin_token`, o Totem da Tali). "
             "Alcançar: Tali com o Totem na mesa e um ataque a lacaio aliado dentro do alcance"),
    "goa2/engine/steps/movement.py::ForceDefenseCardMovementStep._build_primary_movement_steps": (
        "1", "monta o movimento da carta de defesa forçada (a carta joga o movimento como ação principal). "
             "Alcançar: um efeito que force uma defesa e a carta jogada ser de movimento"),
    "goa2/domain/hex.py::Hex._round": (
        "1", "arredondamento do hex fracionário (linha de visão e alcance diagonal); o Rust refaz com inteiros. "
             "Alcançar: um filtro de linha reta ou de visão com ponto fracionário"),
    "goa2/domain/time_control.py::finish_game_clock": (
        "1", "para o relógio da partida no fim do jogo. Alcançar: partida com relógio que acaba por `GAME_OVER` "
             "(a sonda `--relogio` parou antes)"),
    "goa2/engine/session.py::GameSession.reapply_rollback_flag": (
        "1", "reaplica o desfazer depois de recarregar a partida do save; caminho do reinício do servidor"),
}

# (regex sobre "módulo::função", classe, motivo ou como alcançar): vale para o que não tem entrada própria acima.
RESTART = "caminho do reinício do servidor com partida em andamento e da limpeza por idade (TTL)"
PADROES_COBERTURA = [
    (r"^goa2/engine/steps/effects\.py::CancelEffectsStep", "3", "só o exemplo da docstring monta o passo"),
    (r"^goa2/engine/steps/cards\.py::RestoreCardInitiativeStep", "3", "legado: só com `rules_version` abaixo de 3"),
    (r"^goa2/server/routes_games\.py::", "1",
     "rota REST de jogada: sem par no Rust (decisão de 08/12: o frontend `master` só joga por WebSocket). "
     "Alcançar: chamar a rota com `curl`, como `tests/server/test_server_rest.py` do Python"),
    (r"^goa2/server/time_control\.py::timed_rest_mutation", "1", "relógio nas rotas REST de jogada (idem `routes_games.py`)"),
    (r"^goa2/server/(registry|app)\.py::", "1",
     RESTART + ". Alcançar: reiniciar o Python no meio de uma partida e reabrir (o `matar_e_continuar.py` só existe para o Rust), "
               "com `GOA2_GAME_TTL_DAYS` pequeno para a limpeza"),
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
