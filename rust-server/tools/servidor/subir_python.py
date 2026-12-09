"""Sobe o servidor Python de referência numa porta de teste, para gravar sessões.

Nada é escrito na árvore da referência nem neste repo: save, replay, log, relatórios e
compartilhamentos vão para <dir de saída>. O replay (`<dir>/replays/<id>.jsonl`) traz na
primeira linha a semente da partida, que o servidor Rust precisa para repetir a sessão.

Uso (da raiz deste repo, com o Python da referência):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONHASHSEED=0 PYTHONPATH=$REF/src taskset -c 4-7,12-15 nice -n 19 \
      $REF/.venv/bin/python tools/servidor/subir_python.py 18431 /tmp/pyserver

Os padrões do uvicorn são os mesmos de `goa2/main.py` (nenhuma opção de WebSocket):
permessage-deflate ligado, ping a cada 20 s, mensagem de até 16 MiB.

Ganchos de teste do draft (F10), só com as variáveis; o código da referência não é tocado. Servem
para a sonda `gravar_draft.py` repetir no Python o que o Rust sorteia com `GOA2_TEST_DRAFT_SEED`
e `GOA2_TEST_SEED`:
- `GOA2_TEST_DRAFT_SEED=<n>`: todo `random.Random()` das rotas do draft (sortear os times, a moeda
  do primeiro time, o recorte do modo caos) nasce com a semente `n`;
- `GOA2_TEST_SEED=<n>`: a **primeira** partida criada por um `claim` usa a semente `n` (e o
  `game_id` vem dela, como no Rust); as seguintes, a semente sorteada de sempre;
- `GOA2_TEST_DRAFT_HEROES=a,b,c`: só estes heróis (na ordem do registro do Python) entram no
  sorteio do draft: o elenco pronto do Rust.
"""

import os
import sys

import uvicorn

PORT = int(sys.argv[1])
OUT = os.path.abspath(sys.argv[2])

os.makedirs(OUT, exist_ok=True)
os.chdir(OUT)
os.environ.update(
    {
        "GOA2_SAVE_DIR": os.path.join(OUT, "games"),
        "GOA2_REPLAY_DIR": os.path.join(OUT, "replays"),
        "GOA2_LOG_DIR": os.path.join(OUT, "logs"),
        "GOA2_BUG_REPORT_DIR": os.path.join(OUT, "bug_reports"),
        "GOA2_SHARE_DIR": os.path.join(OUT, "shares"),
        "GOA2_PREWARM_WORKERS": "0",
        "GOA2_CREATE_LIMIT_PER_HOUR": os.environ.get("GOA2_CREATE_LIMIT_PER_HOUR", "1000"),
    }
)

from goa2.server.app import create_app  # noqa: E402  (depois das variáveis de ambiente)


def draft_hooks():
    import random
    import uuid

    from goa2.server import routes_draft

    seed = os.environ.get("GOA2_TEST_DRAFT_SEED")
    if seed:

        class _Random:
            @staticmethod
            def Random():
                return random.Random(int(seed))

        routes_draft.random = _Random
    game_seed = os.environ.get("GOA2_TEST_SEED")
    if game_seed:

        class _Uuid:
            @staticmethod
            def uuid4():
                return uuid.UUID(int=int(game_seed))

        original = routes_draft._maybe_create_game
        used = []

        def pinned(request, md):
            # Só a criação da primeira partida usa a semente fixa; o id do rascunho segue sorteado.
            if not used:
                routes_draft.uuid = _Uuid
            try:
                original(request, md)
            finally:
                routes_draft.uuid = uuid
                if md.state.game_id:
                    used.append(1)

        routes_draft._maybe_create_game = pinned
    heroes = os.environ.get("GOA2_TEST_DRAFT_HEROES")
    if heroes:
        allowed = set(heroes.split(","))
        real = routes_draft.HeroRegistry

        class _Heroes:
            @staticmethod
            def list_heroes():
                return [h for h in real.list_heroes() if h in allowed]

        routes_draft.HeroRegistry = _Heroes

def unload_hook(app):
    """`GOA2_TEST_UNLOAD=1`: `POST /_test/unload` roda a descarga da memória das partidas acabadas
    (`unload_idle_finished_games`, a rotina de verdade) na hora, em vez de esperar a hora ociosa do
    laço de limpeza (`disco.py`, lote D)."""

    @app.post("/_test/unload")
    async def _unload():
        return {"unloaded": await app.state.registry.unload_idle_finished_games(idle_seconds=0)}

    @app.post("/_test/cov")
    async def _cov():
        """Medição de cobertura (`varredura`): grava o dado do `coverage` antes de o processo morrer
        por SIGKILL, que não deixa o `coverage` gravar sozinho. Sem `coverage` rodando, não faz nada."""
        try:
            import coverage
        except ImportError:
            return {"cov": False}
        cov = coverage.Coverage.current()
        if cov is None:
            return {"cov": False}
        cov.stop()
        cov.save()
        cov.start()
        return {"cov": True}


if __name__ == "__main__":
    draft_hooks()
    app = create_app()
    if os.environ.get("GOA2_TEST_UNLOAD"):
        unload_hook(app)
    uvicorn.run(app, host="127.0.0.1", port=PORT, log_level="warning")
