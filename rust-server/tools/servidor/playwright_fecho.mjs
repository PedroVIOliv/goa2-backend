// Complete script of the frontend (`master`) against the Rust server (F14, docs/pesquisa/servidor-rust.md).
//
// Does, through the real interface (clicks and keys, no hand-made WebSocket):
//   1. creates a game on the "Create Game" screen (Arien x Brogan, Quick), opens each player's link
//      in a tab and plays to the GAME_OVER choosing at random among what the screen offers (hand, options,
//      hexagons, number, upgrade);
//   2. in the middle of the game: undo (Undo button), PING (hovering the mouse over a hexagon and Tab), refusal and
//      approval of a rewind by vote ("Fix game state" > Rewind), unconfirming the card, bug
//      report ("Report bug");
//   3. at the end: "Share replay", the `/shared/<token>` link, the `/replay/<id>` replay and the list of reports;
//   4. the draft through the screen up to the `claim`: opening the table, joining, teams, captains, bans and picks, choosing the
//      hero and seeing the game open.
// A failing step does not bring the others down (the report at the end says what passed). Exits with 1 if any
// step failed or if the browser console had an error.
//
// Uso:
//   PW_NODE_MODULES=<node_modules folder with playwright-core> CHROMIUM_PATH=<chrome> \
//   node tools/servidor/playwright_fecho.mjs --base http://127.0.0.1:3320 --out <folder> \
//        [--max 6000] [--seed 7] [--so-draft] [--sem-draft]
//
// The Rust server has to come up with `GOA2_REPLAY_API=1` (the `/replay/<id>` replay and `/reports` are
// admin) and the frontend with the `/api` proxy pointing to it (`BACKEND_ORIGIN` in `.dev.vars`).
// The board is the 2D one (`&3d=0`): it is what can be clicked without WebGL.

import { createRequire } from 'node:module';
import fs from 'node:fs';
import path from 'node:path';

const argv = process.argv.slice(2);
const opt = (name, def) => {
  const i = argv.indexOf('--' + name);
  return i >= 0 ? argv[i + 1] : def;
};
const flag = (name) => argv.includes('--' + name);
const BASE = opt('base', 'http://127.0.0.1:3320').replace(/\/$/, '');
const OUT = path.resolve(opt('out', 'fecho-playwright'));
const MAX = Number(opt('max', 6000));
let rngState = Number(opt('seed', 7));
const requireFrom = createRequire(process.env.PW_NODE_MODULES ? process.env.PW_NODE_MODULES.replace(/\/?$/, '/') : import.meta.url);
const { chromium } = requireFrom('playwright-core');
fs.mkdirSync(OUT, { recursive: true });

const rnd = (n) => {
  rngState = (rngState * 1103515245 + 12345) & 0x7fffffff;
  return rngState % n;
};
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const t0 = Date.now();
const stamp = () => ((Date.now() - t0) / 1000).toFixed(0).padStart(5) + 's';
const log = (...a) => console.log(stamp(), ...a);

const results = [];
const consoleErrors = [];
let shotN = 0;
async function shot(page, name) {
  const file = path.join(OUT, `${String(++shotN).padStart(2, '0')}-${name}.png`);
  await page.screenshot({ path: file }).catch(() => {});
}

async function step(name, fn) {
  const started = Date.now();
  try {
    const detail = await fn();
    results.push({ name, ok: true, detail: detail ?? '', s: Math.round((Date.now() - started) / 1000) });
    log('OK    ' + name + (detail ? ' - ' + detail : ''));
    return true;
  } catch (e) {
    const msg = String(e.message ?? e).split('\n')[0].slice(0, 300);
    results.push({ name, ok: false, detail: msg, s: Math.round((Date.now() - started) / 1000) });
    log('FAILED ' + name + ': ' + msg);
    return false;
  }
}

function watchConsole(page, who) {
  page.on('console', (m) => {
    if (m.type() === 'error') consoleErrors.push(`[${who}] ${m.text().slice(0, 300)}`);
  });
  page.on('pageerror', (e) => consoleErrors.push(`[${who}] pageerror: ${String(e.message).slice(0, 300)}`));
}

// ---------------------------------------------------------------------------------------------
// A player connection: keeps the last STATE_UPDATE and whatever else arrived.

class Seat {
  constructor(hero, page) {
    this.hero = hero;
    this.page = page;
    this.latest = null;
    this.su = 0;
    this.last = Date.now();
    this.errors = [];
    this.pings = 0;
    this.overrides = [];
    this.sent = {};
    page.on('websocket', (ws) => {
      if (!ws.url().includes('/ws')) return;
      ws.on('framereceived', ({ payload }) => {
        this.last = Date.now();
        let m;
        try {
          m = JSON.parse(payload);
        } catch {
          return;
        }
        if (m.type === 'STATE_UPDATE') {
          this.latest = m;
          this.su++;
        } else if (m.type === 'ERROR') this.errors.push(m.detail ?? m.message ?? '?');
        else if (m.type === 'PING') this.pings++;
        else if (String(m.type).startsWith('OVERRIDE')) this.overrides.push(m);
      });
      ws.on('framesent', ({ payload }) => {
        this.last = Date.now();
        try {
          const m = JSON.parse(payload);
          this.sent[m.type] = (this.sent[m.type] ?? 0) + 1;
        } catch {
          /* ignora */
        }
      });
    });
  }
}

async function quiet(seats, ms = 250, cap = 12000) {
  const start = Date.now();
  while (Date.now() - start < cap) {
    const newest = Math.max(...seats.map((s) => s.last));
    if (Date.now() - newest >= ms) return;
    await sleep(40);
  }
}

function ownHero(view, id) {
  for (const t of Object.values(view.teams)) for (const h of t.heroes) if (h.id === id) return h;
  return null;
}

const BOARD_TYPES = new Set(['SELECT_HEX', 'SELECT_UNIT', 'SELECT_UNIT_OR_TOKEN', 'CHOOSE_RESPAWN_HEX']);
const seen = { number: 0, hex: 0, unit: 0, upgrade: 0, defense: 0, types: {} };
const done = {};
let undos = 0;
let uncommits = 0;

async function pickOption(seat, req) {
  const btns = seat.page.locator('[class*="_option_"]');
  try {
    await btns.first().waitFor({ timeout: 6000 });
  } catch (e) {
    // A request that the screen answers on the board (the lit hexagons) and that is not in the list above.
    if (await seat.page.locator('svg polygon[stroke="#4caf50"]').count()) return await pickOnBoard(seat, req);
    throw e;
  }
  const texts = (await btns.allTextContents()).map((t) => t.trim());
  const cand = texts.map((t, i) => [t, i]).filter(([t]) => !/^(Undo|Skip)$/.test(t));
  // A choice with a push toward the ability (it is the one that asks for a number, hexagon, target).
  const skills = cand.filter(([t]) => /^Primary/.test(t));
  const pool = req.type === 'CHOOSE_ACTION' && skills.length && rnd(3) > 0 ? skills : cand.length ? cand : texts.map((t, i) => [t, i]);
  if (!pool.length) return null; // the buttons vanished between the wait and the read (the screen redrew); tries again
  const [text, i] = pool[rnd(pool.length)];
  await btns.nth(i).click();
  return `${req.type} "${text.slice(0, 30)}"`;
}

async function pickOnBoard(seat, req) {
  const hexes = seat.page.locator('svg polygon[stroke="#4caf50"]');
  await hexes.first().waitFor({ timeout: 6000 });
  const n = await hexes.count();
  // The translucent polygon on top receives the click and passes it to the <g> (onClick is on it).
  await hexes.nth(rnd(n)).click({ force: true });
  return `${req.type} (${n} valid)`;
}

async function pickUpgrade(seat) {
  const cards = seat.page.locator('button[aria-pressed][class*="upgradeCard"]');
  await cards.first().waitFor({ timeout: 6000 });
  const n = await cards.count();
  await cards.nth(rnd(n)).click();
  await seat.page.getByRole('button', { name: 'Confirm', exact: true }).click();
  return `UPGRADE_PHASE (${n} cards)`;
}

async function plan(seat, view, allSeats, ctl) {
  const me = ownHero(view, seat.hero);
  if (!me || me.current_turn_card || !me.hand.length) return null;
  // Brogan: the cards that ask for a number first (Brutal Jab, Mighty Punch, Savage Kick).
  const wanted = me.hand.map((c, i) => [c, i]).filter(([c]) => /Brutal Jab|Mighty Punch|Savage Kick/.test(c.name));
  const k = wanted.length && seen.number === 0 ? wanted[0][1] : rnd(me.hand.length);
  await seat.page.keyboard.press(String(k + 1));
  await seat.page.getByRole('button', { name: /Commit/ }).click();
  // Now and then, unconfirms and confirms another (only if someone has not confirmed yet).
  const others = allSeats.filter((s) => s !== seat && s.latest && !ownHero(s.latest.view, s.hero)?.current_turn_card);
  if (ctl.steps >= 30 && uncommits < 2 && others.length && rnd(5) === 0) {
    await seat.page.getByRole('button', { name: /Take back card/ }).click({ timeout: 4000 });
    uncommits++;
    return `card ${me.hand[k].name} confirmed and returned`;
  }
  return `card ${me.hand[k].name}`;
}

async function actSeat(seat, allSeats, ctl) {
  const st = seat.latest;
  if (!st) return null;
  const { view, input_request: req } = st;
  if (view.phase === 'GAME_OVER') return null;
  if (req) {
    seen.types[req.type] = (seen.types[req.type] ?? 0) + 1;
    if (req.type === 'UPGRADE_PHASE') {
      if (!req.players?.[seat.hero]) return null; // already chose; waits for the others
      seen.upgrade++;
      return await pickUpgrade(seat);
    }
    if (ctl.wantUndo && req.can_rollback) {
      const undo = seat.page.getByRole('button', { name: 'Undo', exact: true });
      if (await undo.count()) {
        ctl.wantUndo = false;
        undos++;
        log(`   Undo clicked by ${seat.hero} (${req.type})`);
        await undo.first().click();
        return `Undo (${req.type})`;
      }
    }
    if (req.type === 'SELECT_NUMBER') seen.number++;
    if (req.type === 'SELECT_HEX') seen.hex++;
    if (req.type === 'SELECT_UNIT' || req.type === 'SELECT_UNIT_OR_TOKEN') seen.unit++;
    if (req.type === 'SELECT_CARD_OR_PASS') seen.defense++;
    return BOARD_TYPES.has(req.type) ? await pickOnBoard(seat, req) : await pickOption(seat, req);
  }
  if (view.phase === 'PLANNING') return await plan(seat, view, allSeats, ctl);
  return null;
}

// ---------------------------------------------------------------------------------------------
// Scenarios in the middle of the game.

async function pingScenario(seats) {
  const [a, b] = seats;
  const before = b.pings;
  // The hexagon closest to the center of the screen (the `pointerenter` of the hexagon's <g> sets the PING's target).
  const at = await a.page.evaluate(() => {
    let best = null;
    for (const p of document.querySelectorAll('svg polygon[stroke="#222"]')) {
      const r = p.getBoundingClientRect();
      const x = r.x + r.width / 2;
      const y = r.y + r.height / 2;
      const d = Math.hypot(x - innerWidth / 2, y - innerHeight / 2);
      if (!best || d < best.d) best = { x, y, d };
    }
    return best;
  });
  if (!at) throw new Error('no hexagon on the screen');
  await a.page.mouse.move(at.x - 30, at.y - 30);
  await a.page.mouse.move(at.x, at.y, { steps: 6 });
  await sleep(150);
  await a.page.keyboard.press('Tab');
  const start = Date.now();
  while (b.pings === before && Date.now() - start < 4000) await sleep(50);
  if (b.pings === before) throw new Error('the PING did not reach the other player');
  await shot(b.page, 'ping-on-the-other-player');
  return `PING sent by ${a.hero} and received by ${b.hero} (sent: ${a.sent.PING ?? 0})`;
}

async function bugReportScenario(seat) {
  try {
    await seat.page.getByRole('button', { name: 'Report bug', exact: true }).click({ timeout: 10000 });
  } catch (e) {
    await shot(seat.page, 'bug-botao-bloqueado');
    throw e;
  }
  await seat.page.getByPlaceholder(/Short summary/).fill('F14: test report from the Playwright script');
  await seat.page.getByPlaceholder(/What did you do/).fill('Generated by the playwright_fecho.mjs script in the middle of the game.');
  await shot(seat.page, 'bug-report');
  await seat.page.getByRole('button', { name: 'Submit report' }).click();
  await seat.page.getByText('the report was saved').waitFor({ timeout: 8000 });
  await seat.page.getByRole('button', { name: 'Back to the game' }).click();
  return 'report saved';
}

async function openRewindProposal(seat, fromEnd) {
  await seat.page.getByRole('button', { name: 'Fix game state', exact: true }).click();
  await seat.page.getByRole('tab', { name: 'Rewind' }).click();
  const rows = seat.page.locator('ul[class*="historyList"] li button:not([disabled])');
  await rows.first().waitFor({ timeout: 8000 });
  const n = await rows.count();
  if (n < fromEnd + 1) throw new Error(`history too short (${n} decisions)`);
  const row = rows.nth(n - 1 - fromEnd);
  const label = (await row.textContent()).trim().slice(0, 50);
  await row.click();
  await shot(seat.page, 'rewind-proposta');
  await seat.page.getByRole('button', { name: 'Propose to the table' }).click();
  return label;
}

async function rewindScenario(seats) {
  const [a, b] = seats;
  const first = await openRewindProposal(a, 3);
  await b.page.getByRole('button', { name: 'Reject', exact: true }).waitFor({ timeout: 8000 });
  await shot(b.page, 'rewind-vote-on-the-other-player');
  await b.page.getByRole('button', { name: 'Reject', exact: true }).click();
  await quiet(seats, 400);
  const second = await openRewindProposal(a, 2);
  const roundBefore = a.latest.view.round * 100 + a.latest.view.turn;
  await b.page.getByRole('button', { name: 'Approve', exact: true }).waitFor({ timeout: 8000 });
  const suBefore = a.su;
  await b.page.getByRole('button', { name: 'Approve', exact: true }).click();
  const start = Date.now();
  while (!a.overrides.some((m) => m.type === 'OVERRIDE_RESOLVED' && m.applied !== false && Date.now() - start >= 0) && Date.now() - start < 8000) await sleep(50);
  await quiet(seats, 400);
  await shot(a.page, 'rewind-aplicado');
  const resolved = a.overrides.filter((m) => m.type === 'OVERRIDE_RESOLVED').map((m) => m.outcome ?? m.status ?? m.result ?? JSON.stringify(m).slice(0, 80));
  if (a.su === suBefore) throw new Error('no new view after the approved rewind');
  return `rejected (${first}); approved (${second}); outcomes: ${resolved.join(', ')}; round*100+turn before ${roundBefore}`;
}

// ---------------------------------------------------------------------------------------------
// 1. The game created on the "Create Game" screen.

async function createGame(browser) {
  const ctx = await browser.newContext({ viewport: { width: 1400, height: 900 } });
  const page = await ctx.newPage();
  watchConsole(page, 'create');
  await page.goto(BASE + '/create');
  await page.getByRole('button', { name: /Add Arien to red/i }).click();
  await page.getByRole('button', { name: /Blue team/i }).first().click();
  await page.getByRole('button', { name: /Add Brogan to blue/i }).click();
  await page.getByRole('button', { name: /Quick/ }).click();
  await shot(page, 'create-game');
  await page.getByRole('button', { name: /Start \d+-hero game/ }).click();
  await page.waitForSelector('text=Your table is ready');
  await shot(page, 'create-game-links');
  const links = await page.locator('a:has-text("Open")').evaluateAll((els) =>
    els.map((e) => ({ href: e.href, text: e.parentElement.textContent })),
  );
  return { ctx, page, links };
}

async function playGame(browser, links) {
  const ctx = await browser.newContext({ viewport: { width: 1400, height: 900 } });
  const seats = [];
  for (const l of links) {
    const page = await ctx.newPage();
    const hero = 'hero_' + l.text.replace(/Copy link|Open/g, '').trim().toLowerCase();
    const seat = new Seat(hero, page);
    watchConsole(page, hero);
    await page.goto(l.href + '&3d=0');
    seats.push(seat);
  }
  const start = Date.now();
  while (seats.some((s) => !s.latest) && Date.now() - start < 15000) await sleep(100);
  if (seats.some((s) => !s.latest)) throw new Error('a tab did not receive the first STATE_UPDATE');
  await quiet(seats, 600);
  for (const s of seats) await shot(s.page, 'game-' + s.hero);

  let steps = 0;
  let idle = 0;
  const ctl = { wantUndo: false, steps: 0 };
  const plan = [
    ['undo', 25],
    ['undo2', 300],
    ['ping', 12],
    ['bug', 45],
    ['rewind', 70],
  ];
  const marks = {};
  while (steps < MAX) {
    await quiet(seats, 250);
    if (seats.every((s) => s.latest?.view.phase === 'GAME_OVER' || s.latest?.winner)) break;
    for (const [name, at] of plan) {
      if (marks[name] || steps < at) continue;
      if (name.startsWith('undo')) {
        marks[name] = true;
        ctl.wantUndo = true; // the next request with can_rollback is undone through the screen
      } else if (name === 'ping' && seats[0].latest.view.phase === 'PLANNING') {
        marks[name] = true;
        await step('PING (mouse on a hexagon + Tab)', () => pingScenario(seats));
        await quiet(seats, 250);
      } else if (name === 'bug' && seats.every((x) => x.latest.view.phase === 'PLANNING' && !x.latest.input_request)) {
        marks[name] = true;
        await step('bug report in the middle of the game', () => bugReportScenario(seats[0]));
        await quiet(seats, 250);
      } else if (name === 'rewind' && seats.every((x) => x.latest.view.phase === 'PLANNING' && !x.latest.input_request)) {
        marks[name] = true;
        await step('rewind by vote (rejected and then approved)', () => rewindScenario(seats));
        await quiet(seats, 400);
      }
    }
    let acted = null;
    for (const s of seats) {
      try {
        acted = await actSeat(s, seats, ctl);
      } catch (e) {
        log(`   warning (${s.hero}, step ${steps}): ${String(e.message).split('\n')[0].slice(0, 160)}`);
        await shot(s.page, 'warning-' + steps);
        acted = 'error';
      }
      if (acted) {
        steps++;
        ctl.steps = steps;
        if (steps % 25 === 0 || steps < 6) log(`   step ${steps} ${s.hero}: ${acted}`);
        break;
      }
    }
    if (!acted) {
      if (++idle > 12) {
        await shot(seats[0].page, 'stalled');
        throw new Error(`the game stopped at step ${steps} (phase ${seats[0].latest.view.phase})`);
      }
      await sleep(250);
    } else idle = 0;
  }
  await quiet(seats, 500);
  const over = seats.every((s) => s.latest?.view.phase === 'GAME_OVER' || s.latest?.winner);
  for (const s of seats) await shot(s.page, 'game-over-' + s.hero);
  if (!over) throw new Error(`did not reach GAME_OVER in ${steps} steps`);
  return { ctx, seats, steps, winner: seats[0].latest.winner };
}

// The replay viewer only has the 3D board (WebGL): waits for the `canvas` and walks through the positions.
async function browseReplay(p, title, shotName) {
  await p.getByText(title).first().waitFor({ timeout: 30000 });
  await p.locator('canvas').first().waitFor({ timeout: 30000 });
  await sleep(1500);
  await shot(p, shotName + '-start');
  // Software WebGL on a loaded machine takes seconds per frame: the click waits up to 60 s.
  await p.getByTitle('Next decision', { exact: true }).click({ timeout: 60000 });
  await sleep(300);
  await p.getByTitle('Last', { exact: true }).click({ timeout: 60000 });
  await sleep(2000);
  await shot(p, shotName + '-end');
  const winner = await p.getByText(/WINNER: \w+/).first().textContent({ timeout: 10000 }).catch(() => null);
  return `${p.url().replace(BASE, '')}${winner ? ' (' + winner.trim() + ')' : ''}`;
}

async function afterGame(browser, game, gameId) {
  const [a, b] = game.seats;
  let shareUrl = null;
  a.page.on('response', async (r) => {
    if (r.url().includes('/share') && r.request().method() === 'POST') {
      try {
        shareUrl = (await r.json()).url;
      } catch {
        /* ignora */
      }
    }
  });
  await step('"Share replay" at the end of the game', async () => {
    await a.page.getByRole('button', { name: /Share replay/ }).click();
    const start = Date.now();
    while (!shareUrl && Date.now() - start < 30000) await sleep(100);
    if (!shareUrl) throw new Error('the POST /share did not answer');
    await shot(a.page, 'share-replay');
    return shareUrl;
  });
  const fresh = await browser.newContext({ viewport: { width: 1400, height: 900 } });
  if (shareUrl) {
    await step('public link /shared/<token> (clean context, no player token)', async () => {
      const p = await fresh.newPage();
      watchConsole(p, 'shared');
      await p.goto(BASE + shareUrl);
      return await browseReplay(p, 'Shared replay', 'shared-replay');
    });
  }
  await step('replay /replay/<id> (admin API)', async () => {
    const p = await fresh.newPage();
    watchConsole(p, 'replay');
    await p.goto(`${BASE}/replay/${gameId}`);
    return await browseReplay(p, gameId, 'replay-admin');
  });
  await step('report list /reports with the game report', async () => {
    const p = await fresh.newPage();
    watchConsole(p, 'reports');
    await p.goto(`${BASE}/reports`);
    await p.getByText('F14: test report from the Playwright script').first().waitFor({ timeout: 15000 });
    await shot(p, 'reports');
    return 'report listed';
  });
  await fresh.close();
  void b;
}

// ---------------------------------------------------------------------------------------------
// 2. The draft through the screen, up to the `claim`.

async function draftFlow(browser) {
  const mk = async (who) => {
    const ctx = await browser.newContext({ viewport: { width: 1400, height: 900 } });
    const page = await ctx.newPage();
    watchConsole(page, who);
    return { ctx, page };
  };
  const host = await mk('draft-host');
  const guest = await mk('draft-guest');
  let draftId;
  await step('draft: open the table ("Create draft lobby")', async () => {
    await host.page.goto(BASE + '/draft/create');
    await host.page.getByPlaceholder('Your name').fill('Host');
    await host.page.getByRole('button', { name: 'Create draft lobby' }).click();
    await host.page.waitForURL(/\/draft\/(?!create)[^/?]+/, { timeout: 15000 });
    draftId = new URL(host.page.url()).pathname.split('/')[2];
    await host.page.getByText('Game settings').first().waitFor({ timeout: 10000 });
    await shot(host.page, 'draft-lobby');
    return draftId;
  });
  if (!draftId) return;
  await step('draft: the second player joins through the link', async () => {
    await guest.page.goto(`${BASE}/draft/${draftId}`);
    await guest.page.getByPlaceholder('Your name').fill('Guest');
    await guest.page.getByRole('button', { name: 'Join lobby' }).click();
    await guest.page.getByText('Game settings').first().waitFor({ timeout: 10000 });
    return 'joined';
  });
  await step('draft: teams, captains and "Start draft"', async () => {
    await host.page.getByRole('button', { name: 'Join Red' }).click();
    await guest.page.getByRole('button', { name: 'Join Blue' }).click();
    for (let i = 0; i < 4; i++) {
      const btn = host.page.getByRole('button', { name: 'Choose captain' });
      if (!(await btn.count())) break;
      await btn.first().click();
      await sleep(400);
    }
    const start = host.page.getByRole('button', { name: 'Start draft' });
    await start.waitFor({ timeout: 8000 });
    for (let i = 0; i < 40 && (await start.isDisabled()); i++) await sleep(150);
    await shot(host.page, 'draft-times-e-capitaes');
    await start.click();
    return 'draft started';
  });
  await step('draft: bans and picks through the screen', async () => {
    const pages = [host.page, guest.page];
    let acts = 0;
    for (let i = 0; i < 60; i++) {
      let claiming = true;
      for (const p of pages) if (!(await p.getByText(/Claim the hero you want to play|claimed/).count())) claiming = false;
      if (claiming) break;
      let did = false;
      for (const p of pages) {
        if (await p.getByText(/^Your turn/).count()) {
          const cards = p.locator('button[aria-pressed]:not([disabled])');
          await cards.first().waitFor({ timeout: 5000 });
          const n = await cards.count();
          await cards.nth(rnd(Math.min(n, 12))).click();
          await p.getByRole('button', { name: /Confirm (ban|pick)/ }).click();
          acts++;
          did = true;
          if (acts === 1) await shot(p, 'draft-first-pick');
          break;
        }
      }
      await sleep(did ? 400 : 300);
    }
    await shot(host.page, 'draft-claim-anfitriao');
    await shot(guest.page, 'draft-claim-convidado');
    return `${acts} bans/picks`;
  });
  await step('draft: "claim" of both and the game opens', async () => {
    for (const p of [host.page, guest.page]) {
      const cards = p.locator('button[aria-pressed]:not([disabled])');
      await cards.first().waitFor({ timeout: 10000 });
      await cards.first().click();
      await p.getByRole('button', { name: 'Confirm hero' }).click();
      await sleep(500);
    }
    await host.page.waitForURL(/\/game\//, { timeout: 20000 });
    await guest.page.waitForURL(/\/game\//, { timeout: 20000 });
    await sleep(2500);
    await shot(host.page, 'draft-open-game-host');
    await shot(guest.page, 'draft-open-game-guest');
    return host.page.url().replace(/token=[^&]+/, 'token=...');
  });
  await host.ctx.close();
  await guest.ctx.close();
}

// ---------------------------------------------------------------------------------------------

const browser = await chromium.launch({
  executablePath: process.env.CHROMIUM_PATH || undefined,
  args: ['--no-sandbox'],
});
try {
  if (!flag('so-draft')) {
    let created;
    if (await step('create the game on the "Create Game" screen (Arien x Brogan, Quick)', async () => {
      created = await createGame(browser);
      return created.links.map((l) => l.href.replace(/token=[^&]+/, 'token=...')).join(' | ');
    })) {
      const gameId = new URL(created.links[0].href).pathname.split('/').pop();
      let game;
      if (await step('play to GAME_OVER through the interface', async () => {
        game = await playGame(browser, created.links);
        return `${game.steps} choices through the screen; winner ${game.winner}; requests seen ${JSON.stringify(seen.types)}`;
      })) {
        await step('the game asked for NUMBER, HEX and UPGRADE and the screen answered', async () => {
          const miss = ['number', 'hex', 'upgrade'].filter((k) => seen[k] === 0);
          if (miss.length) throw new Error('did not appear: ' + miss.join(', '));
          return `number ${seen.number}, hexagon ${seen.hex}, unit ${seen.unit}, upgrade ${seen.upgrade}, defense ${seen.defense}`;
        });
        await step('undo through the Undo button', async () => {
          if (undos === 0) throw new Error('no Undo was clicked');
          return `${undos} Undo clicked`;
        });
        await step('unconfirm the card ("Take back card")', async () => {
          if (uncommits === 0) throw new Error('no card was returned');
          return `${uncommits} card(s) returned`;
        });
        await afterGame(browser, game, gameId);
        const erros = game.seats.flatMap((s) => s.errors);
        await step('ERROR messages received by the tabs', async () => {
          if (erros.length) throw new Error(`${erros.length} ERROR: ${[...new Set(erros)].slice(0, 3).join(' | ')}`);
          return 'none';
        });
      }
    }
  }
  if (!flag('sem-draft')) await draftFlow(browser);
} finally {
  await browser.close();
}

results.push({
  name: 'browser console without errors',
  ok: consoleErrors.length === 0,
  detail: consoleErrors.length ? `${consoleErrors.length} error(s): ${[...new Set(consoleErrors)].slice(0, 4).join(' || ')}` : 'no errors',
  s: 0,
});
fs.writeFileSync(path.join(OUT, 'resultado.json'), JSON.stringify({ results, consoleErrors, seen, undos, uncommits }, null, 1));
console.log('\n=== summary ===');
for (const r of results) console.log(`${r.ok ? 'OK    ' : 'FAILED'} ${r.name}${r.detail ? ' - ' + r.detail : ''}`);
process.exit(results.every((r) => r.ok) ? 0 : 1);
