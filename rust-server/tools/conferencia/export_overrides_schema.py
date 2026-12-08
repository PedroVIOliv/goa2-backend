"""Exporta o catálogo de overrides (`GET /overrides/schema`), para data/overrides_schema.json.

O corpo é o que o FastAPI serve **byte a byte** (a rota de verdade, chamada por um `TestClient`):
`{"ops": [{name, family, label, description, args_schema}]}`, ordenado por `(family, name)`, com
`args_schema` no JSON Schema do Pydantic. O servidor Rust o embute e o serve igual.

Uso (da raiz deste repo, com o Python da referência):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONPATH=$REF/src $REF/.venv/bin/python tools/conferencia/export_overrides_schema.py \\
      data/overrides_schema.json
"""

import json
import sys

from fastapi import FastAPI
from fastapi.testclient import TestClient
from goa2.server.routes_overrides import router


def main():
    out = sys.argv[1]
    app = FastAPI()
    app.include_router(router)
    response = TestClient(app).get("/overrides/schema")
    assert response.status_code == 200, response.text
    body = json.loads(response.content)
    assert len(body["ops"]) == 19, len(body["ops"])
    with open(out, "wb") as f:
        f.write(response.content)
    print(f"{out}: {len(body['ops'])} operações, {len(response.content)} bytes")


if __name__ == "__main__":
    main()
