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

if __name__ == "__main__":
    uvicorn.run(create_app(), host="127.0.0.1", port=PORT, log_level="warning")
