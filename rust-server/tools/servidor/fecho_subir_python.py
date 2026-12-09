"""Sobe o servidor Python de referência para a conferência de partida inteira (F14).

Como `subir_python.py` (tudo em <dir de saída>, padrões do uvicorn), mais um gancho de teste: com
`GOA2_TEST_SEED=<n>` toda partida criada usa a semente `n`, como o `GOA2_TEST_SEED` do servidor Rust
(que usa a mesma semente em todas as partidas). A primeira partida tem o `game_id` dos 12 primeiros
dígitos da semente, como no Rust; as seguintes têm um id sorteado (duas partidas com a mesma semente
não podem repartir o id). O código da referência não é tocado: o gancho troca o `uuid` do módulo
`routes_games` por um que devolve um texto cujo `int(.., 16)` é a semente e cujo corte `[:12]` é o id.

Uso (da raiz do repo, com o Python da referência; só nas cpus livres):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  GOA2_TEST_SEED=12345 PYTHONHASHSEED=0 PYTHONPATH=$REF/src taskset -c 4-7,12-15 nice -n 19 \
      $REF/.venv/bin/python tools/servidor/fecho_subir_python.py 8320 /tmp/py
"""

import os
import secrets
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
        "GOA2_CREATE_LIMIT_PER_HOUR": os.environ.get("GOA2_CREATE_LIMIT_PER_HOUR", "100000"),
    }
)

from goa2.server import routes_games  # noqa: E402  (depois das variáveis de ambiente)
from goa2.server.app import create_app  # noqa: E402


def pin_seed():
    seed = os.environ.get("GOA2_TEST_SEED")
    if not seed:
        return
    seed_hex = f"{int(seed):032x}"
    used = []

    class _Hex(str):
        """A semente em hexadecimal; o corte `[:12]` (o `game_id`) é outro nas partidas seguintes."""

        game_id = seed_hex[:12]

        def __getitem__(self, key):
            return self.game_id if key == slice(None, 12) else str.__getitem__(self, key)

    class _Uuid:
        hex = None

    class _Module:
        @staticmethod
        def uuid4():
            out = _Uuid()
            hexed = _Hex(seed_hex)
            if used:
                hexed.game_id = secrets.token_hex(6)
            used.append(1)
            out.hex = hexed
            return out

    routes_games.uuid = _Module


if __name__ == "__main__":
    pin_seed()
    uvicorn.run(create_app(), host="127.0.0.1", port=PORT, log_level="warning")
