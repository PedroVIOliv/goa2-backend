"""Probe of the optional CORS (`GOA2_CORS_ORIGINS`, `GOA2_CORS_ORIGIN_REGEX`): the same script on both
servers, comparable output.

Each server is brought up with the same variables and this script runs on each one; the two outputs have to
be identical (`diff`). Without the variables (`--desligado`) no CORS header may appear and the
preflight is not served.

Usage (server port, with the variables below in its environment):
  GOA2_CORS_ORIGINS="http://app.test, http://other.test" \
  GOA2_CORS_ORIGIN_REGEX='https://.*\\.dev\\.test(:\\d+)?' \
  python3 tools/servidor/sonda_cors.py <port> [--desligado] > output.txt

Each case is a raw request (an `http.client`, with no proxy conversation) and the output shows the status, the
short body and the headers that CORS touches (`access-control-*`, `vary`); `date`, `server` and the
body size of an ordinary 200 stay out.
"""

import http.client
import sys

PORT = int(sys.argv[1])
SHOWN = ("vary", "content-type", "content-length")

ORIGINS = [
    ("list", "http://app.test"),
    ("list (2)", "http://other.test"),
    ("regex", "https://x.dev.test"),
    ("regex with port", "https://x.dev.test:8443"),
    ("regex that does not match", "http://x.dev.test"),
    ("fora", "http://evil.test"),
    ("with trailing slash", "http://app.test/"),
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
    # The body of an ordinary 200 is a list of heroes: only the size changes with the data version.
    if path == "/heroes" and status == 200:
        data = "<heroes>"
        shown = [(k, v) for k, v in shown if k != "content-length"]
    print(f"-- {label}: {method} {path} {headers or ''}")
    print(f"   {status} {data[:80]!r}")
    for k, v in shown:
        print(f"   {k}: {v}")


if "--desligado" in sys.argv:
    case("without Origin", "GET", "/heroes")
    case("with Origin", "GET", "/heroes", {"Origin": "http://app.test"})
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

case("without Origin", "GET", "/heroes")
for name, origin in ORIGINS:
    case(f"simple, origin {name}", "GET", "/heroes", {"Origin": origin})
case("simple, 404", "GET", "/does-not-exist", {"Origin": "http://app.test"})
case("simple, 404, foreign origin", "GET", "/does-not-exist", {"Origin": "http://evil.test"})
case("simple, 405", "PUT", "/games", {"Origin": "http://app.test"})
case("simple, 422", "POST", "/games", {"Origin": "http://app.test", "Content-Type": "application/json"}, '{"map_name":3}')
case("OPTIONS without asking for a method (not a preflight)", "OPTIONS", "/games", {"Origin": "http://app.test"})
case("OPTIONS without Origin", "OPTIONS", "/games", {"Access-Control-Request-Method": "POST"})
for name, origin in ORIGINS:
    case(
        f"preflight, origin {name}",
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
        f"preflight, method {method}",
        "OPTIONS",
        "/games/abc/ready",
        {"Origin": "http://app.test", "Access-Control-Request-Method": method},
    )
case(
    "preflight without requested headers",
    "OPTIONS",
    "/heroes",
    {"Origin": "http://app.test", "Access-Control-Request-Method": "GET"},
)
case(
    "preflight for a private network",
    "OPTIONS",
    "/heroes",
    {
        "Origin": "http://app.test",
        "Access-Control-Request-Method": "GET",
        "Access-Control-Request-Private-Network": "true",
    },
)
case(
    "preflight with everything wrong",
    "OPTIONS",
    "/heroes",
    {
        "Origin": "http://evil.test",
        "Access-Control-Request-Method": "FOO",
        "Access-Control-Request-Private-Network": "true",
    },
)
case(
    "preflight for a route that does not exist",
    "OPTIONS",
    "/does-not-exist",
    {"Origin": "http://app.test", "Access-Control-Request-Method": "GET"},
)
