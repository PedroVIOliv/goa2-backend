"""Sonda do CORS opcional (`GOA2_CORS_ORIGINS`, `GOA2_CORS_ORIGIN_REGEX`): o mesmo roteiro nos dois
servidores, saída comparável.

Sobe-se cada servidor com as mesmas variáveis e roda-se este roteiro em cada um; as duas saídas têm de
ser idênticas (`diff`). Sem as variáveis (`--desligado`) nenhum cabeçalho CORS pode aparecer e o
preflight não é atendido.

Uso (porta do servidor, com as variáveis abaixo no ambiente dele):
  GOA2_CORS_ORIGINS="http://app.test, http://outra.test" \
  GOA2_CORS_ORIGIN_REGEX='https://.*\\.dev\\.test(:\\d+)?' \
  python3 tools/servidor/sonda_cors.py <porta> [--desligado] > saida.txt

Cada caso é um pedido cru (um `http.client`, sem nenhuma conversa de proxy) e a saída mostra o status, o
corpo curto e os cabeçalhos que o CORS mexe (`access-control-*`, `vary`); `date`, `server` e o
tamanho do corpo de um 200 comum ficam de fora.
"""

import http.client
import sys

PORT = int(sys.argv[1])
SHOWN = ("vary", "content-type", "content-length")

ORIGINS = [
    ("lista", "http://app.test"),
    ("lista (2)", "http://outra.test"),
    ("regex", "https://x.dev.test"),
    ("regex com porta", "https://x.dev.test:8443"),
    ("regex sem casar", "http://x.dev.test"),
    ("fora", "http://evil.test"),
    ("com barra no fim", "http://app.test/"),
    ("null", "null"),
]


def call(method, path, headers=None, body=None):
    conn = http.client.HTTPConnection("127.0.0.1", PORT, timeout=10)
    conn.request(method, path, body=body, headers=headers or {})
    res = conn.getresponse()
    data = res.read().decode("utf-8", "replace")
    shown = sorted(
        (k.lower(), v)
        for k, v in res.getheaders()
        if k.lower().startswith("access-control-") or k.lower() in SHOWN
    )
    conn.close()
    return res.status, shown, data


def case(label, method, path, headers=None, body=None):
    status, shown, data = call(method, path, headers, body)
    # O corpo de um 200 comum é uma lista de heróis: só o tamanho muda com a versão dos dados.
    if path == "/heroes" and status == 200:
        data = "<heróis>"
        shown = [(k, v) for k, v in shown if k != "content-length"]
    print(f"-- {label}: {method} {path} {headers or ''}")
    print(f"   {status} {data[:80]!r}")
    for k, v in shown:
        print(f"   {k}: {v}")


if "--desligado" in sys.argv:
    case("sem Origin", "GET", "/heroes")
    case("com Origin", "GET", "/heroes", {"Origin": "http://app.test"})
    case(
        "preflight",
        "OPTIONS",
        "/games",
        {
            "Origin": "http://app.test",
            "Access-Control-Request-Method": "POST",
            "Access-Control-Request-Headers": "content-type",
        },
    )
    sys.exit()

case("sem Origin", "GET", "/heroes")
for name, origin in ORIGINS:
    case(f"simples, origem {name}", "GET", "/heroes", {"Origin": origin})
case("simples, 404", "GET", "/nao-existe", {"Origin": "http://app.test"})
case("simples, 404, origem fora", "GET", "/nao-existe", {"Origin": "http://evil.test"})
case("simples, 405", "PUT", "/games", {"Origin": "http://app.test"})
case("simples, 422", "POST", "/games", {"Origin": "http://app.test", "Content-Type": "application/json"}, '{"map_name":3}')
case("OPTIONS sem pedir método (não é preflight)", "OPTIONS", "/games", {"Origin": "http://app.test"})
case("OPTIONS sem Origin", "OPTIONS", "/games", {"Access-Control-Request-Method": "POST"})
for name, origin in ORIGINS:
    case(
        f"preflight, origem {name}",
        "OPTIONS",
        "/games",
        {
            "Origin": origin,
            "Access-Control-Request-Method": "POST",
            "Access-Control-Request-Headers": "content-type, Authorization,X-Outro",
        },
    )
for method in ("GET", "PUT", "PATCH", "DELETE", "HEAD", "TRACE", "CONNECT", "post", "FOO"):
    case(
        f"preflight, método {method}",
        "OPTIONS",
        "/games/abc/ready",
        {"Origin": "http://app.test", "Access-Control-Request-Method": method},
    )
case(
    "preflight sem cabeçalhos pedidos",
    "OPTIONS",
    "/heroes",
    {"Origin": "http://app.test", "Access-Control-Request-Method": "GET"},
)
case(
    "preflight de rede privada",
    "OPTIONS",
    "/heroes",
    {
        "Origin": "http://app.test",
        "Access-Control-Request-Method": "GET",
        "Access-Control-Request-Private-Network": "true",
    },
)
case(
    "preflight de tudo errado",
    "OPTIONS",
    "/heroes",
    {
        "Origin": "http://evil.test",
        "Access-Control-Request-Method": "FOO",
        "Access-Control-Request-Private-Network": "true",
    },
)
case(
    "preflight de rota que não existe",
    "OPTIONS",
    "/nao-existe",
    {"Origin": "http://app.test", "Access-Control-Request-Method": "GET"},
)
