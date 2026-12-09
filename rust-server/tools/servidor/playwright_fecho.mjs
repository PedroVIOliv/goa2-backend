// Roteiro completo do frontend (`master`) contra o servidor Rust (F14, docs/pesquisa/servidor-rust.md).
//
// Faz, pela interface de verdade (cliques e teclas, nada de WebSocket à mão):
//   1. cria uma partida na tela "Create Game" (Arien x Brogan, Quick), abre o link de cada jogador
//      numa aba e joga até o GAME_OVER escolhendo ao acaso entre o que a tela oferece (mão, opções,
//      hexágonos, número, upgrade);
//   2. no meio da partida: desfazer (botão Undo), PING (passar o mouse num hexágono e Tab), recusa e
//      aprovação de um rewind por votação ("Fix game state" > Rewind), desconfirmar a carta, relatório
//      de bug ("Report bug");
//   3. no fim: "Share replay", o link `/shared/<token>`, o replay `/replay/<id>` e a lista de relatórios;
//   4. o draft pela tela até o `claim`: abrir a mesa, entrar, times, capitães, bans e picks, escolher o
//      herói e ver a partida abrir.
// Falha de um passo não derruba os outros (o relatório do fim diz o que passou). Sai com 1 se algum
// passo falhou ou se o console do navegador teve erro.
//
// Uso:
//   PW_NODE_MODULES=<pasta node_modules com playwright-core> CHROMIUM_PATH=<chrome> \
//   node tools/servidor/playwright_fecho.mjs --base http://127.0.0.1:3320 --out <pasta> \
//        [--max 6000] [--seed 7] [--so-draft] [--sem-draft]
//
// O servidor Rust tem de subir com `GOA2_REPLAY_API=1` (o replay `/replay/<id>` e `/reports` são de
// administração) e o frontend com o proxy `/api` apontando para ele (`BACKEND_ORIGIN` no `.dev.vars`).
// O tabuleiro é o 2D (`&3d=0`): é o que se pode clicar sem WebGL.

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
    log('FALHOU ' + name + ': ' + msg);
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
// Uma conexão de jogador: guarda o último STATE_UPDATE e o que mais chegou.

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
    // Um pedido que a tela responde no tabuleiro (os hexágonos acesos) e que não está na lista acima.
    if (await seat.page.locator('svg polygon[stroke="#4caf50"]').count()) return await pickOnBoard(seat, req);
    throw e;
  }
  const texts = (await btns.allTextContents()).map((t) => t.trim());
  const cand = texts.map((t, i) => [t, i]).filter(([t]) => !/^(Undo|Skip)$/.test(t));
  // Escolha com um empurrão para a habilidade (é ela que pede número, hexágono, alvo).
  const skills = cand.filter(([t]) => /^Primary/.test(t));
  const pool = req.type === 'CHOOSE_ACTION' && skills.length && rnd(3) > 0 ? skills : cand.length ? cand : texts.map((t, i) => [t, i]);
  if (!pool.length) return null; // os botões sumiram entre a espera e a leitura (a tela redesenhou); tenta de novo
  const [text, i] = pool[rnd(pool.length)];
  await btns.nth(i).click();
  return `${req.type} "${text.slice(0, 30)}"`;
}

async function pickOnBoard(seat, req) {
  const hexes = seat.page.locator('svg polygon[stroke="#4caf50"]');
  await hexes.first().waitFor({ timeout: 6000 });
  const n = await hexes.count();
  // O polígono translúcido por cima recebe o clique e o repassa ao <g> (onClick está nele).
  await hexes.nth(rnd(n)).click({ force: true });
  return `${req.type} (${n} válidos)`;
}

async function pickUpgrade(seat) {
  const cards = seat.page.locator('button[aria-pressed][class*="upgradeCard"]');
  await cards.first().waitFor({ timeout: 6000 });
  const n = await cards.count();
  await cards.nth(rnd(n)).click();
  await seat.page.getByRole('button', { name: 'Confirm', exact: true }).click();
  return `UPGRADE_PHASE (${n} cartas)`;
}

async function plan(seat, view, allSeats, ctl) {
  const me = ownHero(view, seat.hero);
  if (!me || me.current_turn_card || !me.hand.length) return null;
  // Brogan: as cartas que pedem número primeiro (Brutal Jab, Mighty Punch, Savage Kick).
  const wanted = me.hand.map((c, i) => [c, i]).filter(([c]) => /Brutal Jab|Mighty Punch|Savage Kick/.test(c.name));
  const k = wanted.length && seen.number === 0 ? wanted[0][1] : rnd(me.hand.length);
  await seat.page.keyboard.press(String(k + 1));
  await seat.page.getByRole('button', { name: /Commit/ }).click();
  // De vez em quando, desconfirma e confirma outra (só se alguém ainda não confirmou).
  const others = allSeats.filter((s) => s !== seat && s.latest && !ownHero(s.latest.view, s.hero)?.current_turn_card);
  if (ctl.steps >= 30 && uncommits < 2 && others.length && rnd(5) === 0) {
    await seat.page.getByRole('button', { name: /Take back card/ }).click({ timeout: 4000 });
    uncommits++;
    return `carta ${me.hand[k].name} confirmada e devolvida`;
  }
  return `carta ${me.hand[k].name}`;
}

async function actSeat(seat, allSeats, ctl) {
  const st = seat.latest;
  if (!st) return null;
  const { view, input_request: req } = st;
  if (view.phase === 'GAME_OVER') return null;
  if (req) {
    seen.types[req.type] = (seen.types[req.type] ?? 0) + 1;
    if (req.type === 'UPGRADE_PHASE') {
      if (!req.players?.[seat.hero]) return null; // já escolheu; espera os outros
      seen.upgrade++;
      return await pickUpgrade(seat);
    }
    if (ctl.wantUndo && req.can_rollback) {
      const undo = seat.page.getByRole('button', { name: 'Undo', exact: true });
      if (await undo.count()) {
        ctl.wantUndo = false;
        undos++;
        log(`   Undo clicado por ${seat.hero} (${req.type})`);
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
// Cenários no meio da partida.

async function pingScenario(seats) {
  const [a, b] = seats;
  const before = b.pings;
  // O hexágono mais perto do centro da tela (o `pointerenter` do <g> do hexágono marca o alvo do PING).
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
  if (!at) throw new Error('nenhum hexágono na tela');
  await a.page.mouse.move(at.x - 30, at.y - 30);
  await a.page.mouse.move(at.x, at.y, { steps: 6 });
  await sleep(150);
  await a.page.keyboard.press('Tab');
  const start = Date.now();
  while (b.pings === before && Date.now() - start < 4000) await sleep(50);
  if (b.pings === before) throw new Error('o PING não chegou ao outro jogador');
  await shot(b.page, 'ping-no-outro-jogador');
  return `PING enviado por ${a.hero} e recebido por ${b.hero} (enviados: ${a.sent.PING ?? 0})`;
}

async function bugReportScenario(seat) {
  try {
    await seat.page.getByRole('button', { name: 'Report bug', exact: true }).click({ timeout: 10000 });
  } catch (e) {
    await shot(seat.page, 'bug-botao-bloqueado');
    throw e;
  }
  await seat.page.getByPlaceholder(/Short summary/).fill('F14: relatório de teste do roteiro Playwright');
  await seat.page.getByPlaceholder(/What did you do/).fill('Gerado pelo roteiro playwright_fecho.mjs no meio da partida.');
  await shot(seat.page, 'relatorio-de-bug');
  await seat.page.getByRole('button', { name: 'Submit report' }).click();
  await seat.page.getByText('the report was saved').waitFor({ timeout: 8000 });
  await seat.page.getByRole('button', { name: 'Back to the game' }).click();
  return 'relatório salvo';
}

async function openRewindProposal(seat, fromEnd) {
  await seat.page.getByRole('button', { name: 'Fix game state', exact: true }).click();
  await seat.page.getByRole('tab', { name: 'Rewind' }).click();
  const rows = seat.page.locator('ul[class*="historyList"] li button:not([disabled])');
  await rows.first().waitFor({ timeout: 8000 });
  const n = await rows.count();
  if (n < fromEnd + 1) throw new Error(`histórico curto demais (${n} decisões)`);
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
  await shot(b.page, 'rewind-votacao-no-outro-jogador');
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
  if (a.su === suBefore) throw new Error('nenhuma visão nova depois do rewind aprovado');
  return `rejeitado (${first}); aprovado (${second}); desfechos: ${resolved.join(', ')}; rodada*100+turno antes ${roundBefore}`;
}

// ---------------------------------------------------------------------------------------------
// 1. A partida criada na tela "Create Game".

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
  if (seats.some((s) => !s.latest)) throw new Error('uma aba não recebeu a primeira STATE_UPDATE');
  await quiet(seats, 600);
  for (const s of seats) await shot(s.page, 'partida-' + s.hero);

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
        ctl.wantUndo = true; // o próximo pedido com can_rollback é desfeito pela tela
      } else if (name === 'ping' && seats[0].latest.view.phase === 'PLANNING') {
        marks[name] = true;
        await step('PING (mouse num hexágono + Tab)', () => pingScenario(seats));
        await quiet(seats, 250);
      } else if (name === 'bug' && seats.every((x) => x.latest.view.phase === 'PLANNING' && !x.latest.input_request)) {
        marks[name] = true;
        await step('relatório de bug no meio da partida', () => bugReportScenario(seats[0]));
        await quiet(seats, 250);
      } else if (name === 'rewind' && seats.every((x) => x.latest.view.phase === 'PLANNING' && !x.latest.input_request)) {
        marks[name] = true;
        await step('rewind por votação (rejeitado e depois aprovado)', () => rewindScenario(seats));
        await quiet(seats, 400);
      }
    }
    let acted = null;
    for (const s of seats) {
      try {
        acted = await actSeat(s, seats, ctl);
      } catch (e) {
        log(`   aviso (${s.hero}, passo ${steps}): ${String(e.message).split('\n')[0].slice(0, 160)}`);
        await shot(s.page, 'aviso-' + steps);
        acted = 'erro';
      }
      if (acted) {
        steps++;
        ctl.steps = steps;
        if (steps % 25 === 0 || steps < 6) log(`   passo ${steps} ${s.hero}: ${acted}`);
        break;
      }
    }
    if (!acted) {
      if (++idle > 12) {
        await shot(seats[0].page, 'parado');
        throw new Error(`a partida parou no passo ${steps} (fase ${seats[0].latest.view.phase})`);
      }
      await sleep(250);
    } else idle = 0;
  }
  await quiet(seats, 500);
  const over = seats.every((s) => s.latest?.view.phase === 'GAME_OVER' || s.latest?.winner);
  for (const s of seats) await shot(s.page, 'game-over-' + s.hero);
  if (!over) throw new Error(`não chegou ao GAME_OVER em ${steps} passos`);
  return { ctx, seats, steps, winner: seats[0].latest.winner };
}

// O visualizador de replay só tem o tabuleiro 3D (WebGL): espera o `canvas` e anda pelas posições.
async function browseReplay(p, title, shotName) {
  await p.getByText(title).first().waitFor({ timeout: 30000 });
  await p.locator('canvas').first().waitFor({ timeout: 30000 });
  await sleep(1500);
  await shot(p, shotName + '-inicio');
  // O WebGL por software de uma máquina carregada leva segundos por quadro: o clique espera até 60 s.
  await p.getByTitle('Next decision', { exact: true }).click({ timeout: 60000 });
  await sleep(300);
  await p.getByTitle('Last', { exact: true }).click({ timeout: 60000 });
  await sleep(2000);
  await shot(p, shotName + '-fim');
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
  await step('"Share replay" no fim da partida', async () => {
    await a.page.getByRole('button', { name: /Share replay/ }).click();
    const start = Date.now();
    while (!shareUrl && Date.now() - start < 30000) await sleep(100);
    if (!shareUrl) throw new Error('o POST /share não respondeu');
    await shot(a.page, 'share-replay');
    return shareUrl;
  });
  const fresh = await browser.newContext({ viewport: { width: 1400, height: 900 } });
  if (shareUrl) {
    await step('link público /shared/<token> (contexto limpo, sem token de jogador)', async () => {
      const p = await fresh.newPage();
      watchConsole(p, 'shared');
      await p.goto(BASE + shareUrl);
      return await browseReplay(p, 'Shared replay', 'shared-replay');
    });
  }
  await step('replay /replay/<id> (API de administração)', async () => {
    const p = await fresh.newPage();
    watchConsole(p, 'replay');
    await p.goto(`${BASE}/replay/${gameId}`);
    return await browseReplay(p, gameId, 'replay-admin');
  });
  await step('lista de relatórios /reports com o relatório do jogo', async () => {
    const p = await fresh.newPage();
    watchConsole(p, 'reports');
    await p.goto(`${BASE}/reports`);
    await p.getByText('F14: relatório de teste do roteiro Playwright').first().waitFor({ timeout: 15000 });
    await shot(p, 'reports');
    return 'relatório listado';
  });
  await fresh.close();
  void b;
}

// ---------------------------------------------------------------------------------------------
// 2. O draft pela tela, até o `claim`.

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
  await step('draft: abrir a mesa ("Create draft lobby")', async () => {
    await host.page.goto(BASE + '/draft/create');
    await host.page.getByPlaceholder('Your name').fill('Anfitriao');
    await host.page.getByRole('button', { name: 'Create draft lobby' }).click();
    await host.page.waitForURL(/\/draft\/(?!create)[^/?]+/, { timeout: 15000 });
    draftId = new URL(host.page.url()).pathname.split('/')[2];
    await host.page.getByText('Game settings').first().waitFor({ timeout: 10000 });
    await shot(host.page, 'draft-lobby');
    return draftId;
  });
  if (!draftId) return;
  await step('draft: o segundo jogador entra pelo link', async () => {
    await guest.page.goto(`${BASE}/draft/${draftId}`);
    await guest.page.getByPlaceholder('Your name').fill('Convidado');
    await guest.page.getByRole('button', { name: 'Join lobby' }).click();
    await guest.page.getByText('Game settings').first().waitFor({ timeout: 10000 });
    return 'entrou';
  });
  await step('draft: times, capitães e "Start draft"', async () => {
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
    return 'draft iniciado';
  });
  await step('draft: bans e picks pela tela', async () => {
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
          if (acts === 1) await shot(p, 'draft-primeira-escolha');
          break;
        }
      }
      await sleep(did ? 400 : 300);
    }
    await shot(host.page, 'draft-claim-anfitriao');
    await shot(guest.page, 'draft-claim-convidado');
    return `${acts} bans/picks`;
  });
  await step('draft: "claim" dos dois e a partida abre', async () => {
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
    await shot(host.page, 'draft-partida-aberta-anfitriao');
    await shot(guest.page, 'draft-partida-aberta-convidado');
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
    if (await step('criar a partida na tela "Create Game" (Arien x Brogan, Quick)', async () => {
      created = await createGame(browser);
      return created.links.map((l) => l.href.replace(/token=[^&]+/, 'token=...')).join(' | ');
    })) {
      const gameId = new URL(created.links[0].href).pathname.split('/').pop();
      let game;
      if (await step('jogar até o GAME_OVER pela interface', async () => {
        game = await playGame(browser, created.links);
        return `${game.steps} escolhas pela tela; vencedor ${game.winner}; pedidos vistos ${JSON.stringify(seen.types)}`;
      })) {
        await step('o jogo pediu NÚMERO, HEX e UPGRADE e a tela respondeu', async () => {
          const miss = ['number', 'hex', 'upgrade'].filter((k) => seen[k] === 0);
          if (miss.length) throw new Error('não apareceu: ' + miss.join(', '));
          return `número ${seen.number}, hexágono ${seen.hex}, unidade ${seen.unit}, upgrade ${seen.upgrade}, defesa ${seen.defense}`;
        });
        await step('desfazer pelo botão Undo', async () => {
          if (undos === 0) throw new Error('nenhum Undo foi clicado');
          return `${undos} Undo clicado(s)`;
        });
        await step('desconfirmar a carta ("Take back card")', async () => {
          if (uncommits === 0) throw new Error('nenhuma carta foi devolvida');
          return `${uncommits} carta(s) devolvida(s)`;
        });
        await afterGame(browser, game, gameId);
        const erros = game.seats.flatMap((s) => s.errors);
        await step('mensagens ERROR recebidas pelas abas', async () => {
          if (erros.length) throw new Error(`${erros.length} ERROR: ${[...new Set(erros)].slice(0, 3).join(' | ')}`);
          return 'nenhuma';
        });
      }
    }
  }
  if (!flag('sem-draft')) await draftFlow(browser);
} finally {
  await browser.close();
}

results.push({
  name: 'console do navegador sem erro',
  ok: consoleErrors.length === 0,
  detail: consoleErrors.length ? `${consoleErrors.length} erro(s): ${[...new Set(consoleErrors)].slice(0, 4).join(' || ')}` : 'nenhum erro',
  s: 0,
});
fs.writeFileSync(path.join(OUT, 'resultado.json'), JSON.stringify({ results, consoleErrors, seen, undos, uncommits }, null, 1));
console.log('\n=== resumo ===');
for (const r of results) console.log(`${r.ok ? 'OK    ' : 'FALHOU'} ${r.name}${r.detail ? ' - ' + r.detail : ''}`);
process.exit(results.every((r) => r.ok) ? 0 : 1);
