"""Exports the overrides catalog (`GET /overrides/schema`), to data/overrides_schema.json.

The body is what FastAPI serves **byte for byte** (the real route, called by a `TestClient`):
`{"ops": [{name, family, label, description, args_schema}]}`, sorted by `(family, name)`, with
`args_schema` in Pydantic's JSON Schema. The Rust server embeds it and serves it the same.

Usage (from the root of this repo, with the reference's Python):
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
    print(f"{out}: {len(body['ops'])} operations, {len(response.content)} bytes")


if __name__ == "__main__":
    main()
