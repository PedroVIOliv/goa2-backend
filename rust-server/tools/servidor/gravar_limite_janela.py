"""The creation limiter's window and sweep on a fake clock (batch E of the sweep): Python decides, Rust checks.

`CreationLimiter` takes its clock as an argument, so the whole hour of the window can be walked in no time. The script
draws a long list of creations (a seeded generator: IPs from a pool, times that jump by seconds, minutes and more than the
window) and, for each one, does what `check_creation_budget` and `spend_creation_budget` do: `retry_after(ip)` and, if it
says `None`, `record(ip)`. It writes down the answer and how many IPs the limiter is counting afterwards.
`server/tests/limite.rs` redoes the same list in Rust's `Limiter` (`begin_at` and `spend`) and checks both numbers at every
step: the expiry of the old hits (`_expire`), the IP forgotten when all its hits are old (`retry_after`) and the sweep
(`_maybe_sweep`, by size and by time).

The list ends with a staged stretch that only the sweep's threshold that doubles tells from one that does not: 1,100 IPs,
then 1,000 more (the size sweep runs with nothing to throw out and the threshold rises to 4,096), then new IPs after the
first 1,100 have expired while the last sweep is recent (Python keeps counting them; a limiter that kept the threshold at
2,100 would have swept them).

Usage (from the repo root; nothing is written but the output):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONHASHSEED=0 PYTHONPATH=$REF/src taskset -c 4-7,12-15 nice -n 19 \\
      $REF/.venv/bin/python tools/servidor/gravar_limite_janela.py tests/fixtures/limite-janela.json
"""

import json
import random
import sys

from goa2.server.rate_limit import CreationLimiter

LIMIT = 3
WINDOW = 3600.0
STEPS = 6000
OUT = sys.argv[1]

rng = random.Random(20261209)
now = [1000.0]
limiter = CreationLimiter(LIMIT, WINDOW, clock=lambda: now[0])
events = []


def creation(ip, dt):
    now[0] += dt
    wait = limiter.retry_after(ip)
    if wait is None:
        limiter.record(ip)
    events.append([int(now[0] - 1000), ip, wait, limiter.tracked_ips()])


pool = 40  # grows: the sweep only runs once 1,024 IPs are counted, or when a whole window has passed
for step in range(STEPS):
    # Phases of 150 creations: bursts (the window fills and refuses), minutes, and jumps past the window.
    jumps = [[0, 1, 2, 5, 30], [30, 90, 600, 1500, 3599], [3600, 3601, 4000, 9000, 0]][(step // 150) % 3]
    flood = 1800 <= step < 4300  # 2,500 new IPs inside one window: the sweep by size runs, with nothing yet to throw out
    if step % 400 == 399:
        pool = min(pool * 2, 3200)
    ip = f"flood{step}" if flood else f"ip{rng.randrange(20)}" if rng.random() < 0.3 else f"ip{rng.randrange(pool)}"
    creation(ip, rng.choice([0, 0, 1] if flood else jumps))

# The staged stretch: everything before is old by now (a jump of two windows), then 1,100 IPs in ~550 s, 1,000 more
# 3,000 s after the first, and new ones at 4,400 s, when the first 1,100 have expired and the last sweep is 1,400 s old.
creation("staged-start", 2 * 3600)
for i in range(1100):
    creation(f"a{i}", i % 2)
creation("b0", 3000)
for i in range(1, 1000):
    creation(f"b{i}", i % 2)
for i in range(5):
    creation(f"c{i}", 1400 if i == 0 else 1)
for i in range(3):
    creation(f"c{i}", 1)

refused = sum(1 for e in events if e[2] is not None)
drops = sum(1 for a, b in zip(events, events[1:]) if b[3] < a[3])
json.dump({"limit": LIMIT, "window_seconds": int(WINDOW), "events": events}, open(OUT, "w"), separators=(",", ":"))
print(f"{len(events)} creations, {refused} refused, the count dropped {drops} times, peak {max(e[3] for e in events)} IPs")
