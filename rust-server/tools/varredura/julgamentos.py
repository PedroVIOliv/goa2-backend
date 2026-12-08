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
    "routes_games.py": "`server/src/rest.rs`",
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
        "c", "relatórios gravados por versões antigas do Python: o Rust não os normaliza (`servidor-rust.md` 7, F12 e)"),
    "goa2/server/shares.py::_ensure_legacy_shares_indexed": ("c", "migração de links de versões antigas do Python"),
    "goa2/server/shares.py::migrate_share_to_groups": ("c", "migração de links de versões antigas do Python"),
    "goa2/server/replay.py::verify_replay": (
        "b", "autoverificação do log depois do jogo (refaz o log e avisa se não confere); o Rust não a tem. "
             "Pequeno, fora do caminho do jogo"),
    "goa2/server/replay.py::verify_replay_in_background": ("b", "idem `verify_replay` (roda num processo à parte)"),
    "goa2/server/replay.py::_engine_revision": ("b", "idem `verify_replay` (a revisão do motor que gravou o log)"),
    "goa2/server/routes_games.py::get_game_view": ("b", "rota REST sem par (ver a tabela de rotas)"),
    "goa2/server/routes_games.py::rollback_action": ("b", "rota REST sem par (ver a tabela de rotas)"),
    "goa2/server/routes_games.py::give_gold_cheat": ("b", "rota REST sem par (ver a tabela de rotas)"),
    "goa2/server/routes_games.py::_result_to_response": ("b", "resposta das rotas REST de jogada, sem par"),
    "goa2/server/time_control.py::timed_rest_mutation": ("b", "relógio nas rotas REST de jogada, sem par"),
    "goa2/domain/models/marker.py::MarkerStatEffect": ("a", "o efeito do marcador no valor, em `rules::computed_stat` (executado nas gravações)"),
    "goa2/domain/models/spawn.py::SpawnType": ("a", "`SpawnKind` (`src/domain/board.rs`); a tabela de tipos já o confere"),
    "goa2/domain/state.py::PublicRevealedCard": ("a", "o que `view::build_with` expõe de `card_reveal`; conferido pelo CRC da visão"),
    "goa2/engine/handler.py::StackResult": ("a", "`process_stack` devolve o estado e o pedido em aberto, sem struct"),
    "goa2/engine/overrides.py::OverrideRejectedError": ("a", "`OverrideError` (`src/engine/overrides.rs`), com o mesmo `code`"),
    "goa2/engine/overrides.py::_register": ("a", "a tabela de operações (`OPS`, `src/engine/overrides.rs`)"),
    "goa2/engine/overrides.py::_apply_set_tie_breaker": ("a", "`set_tie_breaker_team` (`src/engine/overrides.rs`)"),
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
NAO_COBERTO = {}

# (regex sobre "módulo::função", classe, motivo): vale para o que não tem entrada própria acima.
PADROES_COBERTURA = []

IA_MODULOS = {"goa2/domain/card_knowledge.py"}


def classe_cobertura_modulo(rel):
    v = MODULOS.get(rel)
    if v:
        return ("2" if v[1] == BETA_REASON else "4", v[1])
    if rel in IA_MODULOS:
        return ("4", IA)
    return None
