//! O limite de criação de partidas por IP (`server/rate_limit.py`): uma janela deslizante em
//! memória, e o IP do cliente como o uvicorn o enxerga atrás de um proxy.
//!
//! Igual ao Python: `GOA2_CREATE_LIMIT_PER_HOUR` criações por hora por IP (padrão 5), a conta só
//! anda quando a partida foi **criada** (um pedido recusado por mapa ou herói não gasta), e a
//! conferência vem antes das outras validações. No Python a conferência e o gasto não têm `await`
//! no meio, então pedidos juntos não passam todos pelo teto; aqui o mesmo vem da trava assíncrona
//! que `Limiter::begin` entrega junto com o `Budget`.
//!
//! **Teto de memória.** Cada IP guarda no máximo `limit` instantes, e a varredura do Python
//! (`_maybe_sweep`: a cada 1.024 IPs, ou uma vez por janela) joga fora os IPs vencidos; só entram no
//! mapa os IPs que criaram uma partida.

use axum::http::HeaderMap;
use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, MutexGuard};

/// `DEFAULT_CREATE_LIMIT_PER_HOUR`.
pub const DEFAULT_PER_HOUR: usize = 5;
/// `WINDOW_SECONDS`.
pub const WINDOW: Duration = Duration::from_secs(3600);
/// `CreationLimiter.SWEEP_MIN`.
const SWEEP_MIN: usize = 1024;

struct Inner {
    hits: HashMap<String, VecDeque<Instant>>,
    sweep_at_size: usize,
    last_sweep: Instant,
}

pub struct Limiter {
    limit: usize,
    window: Duration,
    inner: Mutex<Inner>,
}

/// A vez de um IP: segura a trava do limitador até `spend` (ou até ser largada sem gastar).
pub struct Budget<'a> {
    guard: MutexGuard<'a, Inner>,
    limiter: &'a Limiter,
    ip: String,
    now: Instant,
}

impl Limiter {
    pub fn new(limit: usize) -> Limiter {
        Limiter::with_window(limit, WINDOW)
    }

    pub fn with_window(limit: usize, window: Duration) -> Limiter {
        Limiter {
            limit: limit.max(1),
            window,
            inner: Mutex::new(Inner {
                hits: HashMap::new(),
                sweep_at_size: SWEEP_MIN,
                last_sweep: Instant::now(),
            }),
        }
    }

    /// `check_creation_budget`: `Err(segundos)` se o IP já gastou as criações da janela.
    pub async fn begin(&self, ip: &str) -> Result<Budget<'_>, u64> {
        self.begin_at(ip, Instant::now()).await
    }

    /// `begin` com o instante dado (os testes avançam o relógio sem esperar).
    pub async fn begin_at(&self, ip: &str, now: Instant) -> Result<Budget<'_>, u64> {
        let mut guard = self.inner.lock().await;
        if let Some(wait) = self.retry_after(&mut guard, ip, now) {
            return Err(wait);
        }
        Ok(Budget {
            guard,
            limiter: self,
            ip: ip.to_string(),
            now,
        })
    }

    /// `retry_after`: segundos até o IP poder criar de novo, ou `None` se pode agora.
    fn retry_after(&self, inner: &mut Inner, ip: &str, now: Instant) -> Option<u64> {
        let hits = inner.hits.get_mut(ip)?;
        while hits.front().is_some_and(|t| *t + self.window <= now) {
            hits.pop_front();
        }
        let Some(first) = hits.front() else {
            inner.hits.remove(ip);
            return None;
        };
        if hits.len() < self.limit {
            return None;
        }
        let left = (*first + self.window).saturating_duration_since(now);
        // `max(1, ceil(...))`.
        Some(left.as_secs() + u64::from(left.subsec_nanos() > 0)).map(|s| s.max(1))
    }

    /// Quantos IPs a janela está contando.
    pub async fn tracked_ips(&self) -> usize {
        self.inner.lock().await.hits.len()
    }
}

impl Budget<'_> {
    /// `spend_creation_budget`: a partida foi criada.
    pub fn spend(mut self) {
        let Budget { limiter, now, .. } = self;
        let ip = std::mem::take(&mut self.ip);
        let inner = &mut *self.guard;
        if !inner.hits.contains_key(&ip) {
            limiter.maybe_sweep(inner, now);
        }
        let hits = inner.hits.entry(ip).or_default();
        if hits.len() >= limiter.limit {
            hits.pop_front();
        }
        hits.push_back(now);
    }
}

impl Limiter {
    /// `_maybe_sweep`: tira os IPs sem criação dentro da janela.
    fn maybe_sweep(&self, inner: &mut Inner, now: Instant) {
        if inner.hits.len() < inner.sweep_at_size
            && now.saturating_duration_since(inner.last_sweep) < self.window
        {
            return;
        }
        let window = self.window;
        inner
            .hits
            .retain(|_, hits| hits.back().is_some_and(|t| *t + window > now));
        inner.sweep_at_size = SWEEP_MIN.max(2 * inner.hits.len());
        inner.last_sweep = now;
    }
}

/// `Too many games created from your network; try again in N minutes`.
pub fn too_many_text(wait: u64) -> String {
    let minutes = wait.div_ceil(60);
    let unit = if minutes == 1 { "minute" } else { "minutes" };
    format!("Too many games created from your network; try again in {minutes} {unit}")
}

/// O IP do cliente como o `request.client.host` do Python atrás do `ProxyHeadersMiddleware` do
/// uvicorn: o `X-Forwarded-For` só vale se quem fala com o servidor está em `trusted`
/// (`FORWARDED_ALLOW_IPS`, o mesmo nome e padrão do uvicorn; `*` confia em todos). Com `*` vale o
/// primeiro da lista; senão, o primeiro da direita para a esquerda que não é confiável. Sem
/// endereço de conexão (um teste que não liga o servidor a um socket), `unknown`, como o Python.
///
/// ponytail: só IPs exatos e `*`; o uvicorn também aceita redes (CIDR). Acrescentar quando um
/// proxy de verdade pedir.
pub fn client_ip(peer: Option<SocketAddr>, headers: &HeaderMap, trusted: &[String]) -> String {
    let Some(peer) = peer else {
        return "unknown".into();
    };
    let host = peer.ip().to_canonical().to_string();
    let all = trusted.iter().any(|t| t == "*");
    if !all && !trusted.contains(&host) {
        return host;
    }
    let Some(forwarded) = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .filter(|v| !v.trim().is_empty())
    else {
        return host;
    };
    let hosts: Vec<&str> = forwarded.split(',').map(str::trim).collect();
    if all {
        return hosts[0].to_string();
    }
    hosts
        .iter()
        .rev()
        .find(|h| !trusted.iter().any(|t| t == **h))
        .unwrap_or(&hosts[0])
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_window_slides_and_only_a_spent_creation_counts() {
        let limiter = Limiter::with_window(2, Duration::from_secs(100));
        let t0 = Instant::now();
        // Gastar duas.
        for i in 0..2 {
            let budget = limiter
                .begin_at("1.1.1.1", t0 + Duration::from_secs(i))
                .await;
            budget.map_err(|_| ()).expect("cabe").spend();
        }
        // Uma que não gasta (a validação recusou) não conta.
        let wait = limiter
            .begin_at("1.1.1.1", t0 + Duration::from_secs(10))
            .await
            .err()
            .expect("esgotado");
        assert_eq!(
            wait, 90,
            "100 s da primeira criação menos os 10 que passaram"
        );
        // Outro IP não é afetado.
        drop(
            limiter
                .begin_at("2.2.2.2", t0)
                .await
                .map_err(|_| ())
                .expect("outro ip"),
        );
        assert_eq!(
            limiter.tracked_ips().await,
            1,
            "quem não gastou não entra no mapa"
        );
        // A primeira sai da janela e uma vaga abre.
        let budget = limiter
            .begin_at("1.1.1.1", t0 + Duration::from_secs(101))
            .await;
        assert!(budget.is_ok());
    }

    #[tokio::test]
    async fn the_sweep_drops_expired_ips() {
        let limiter = Limiter::with_window(1, Duration::from_secs(10));
        let t0 = Instant::now();
        for n in 0..SWEEP_MIN {
            let ip = format!("10.0.{}.{}", n / 256, n % 256);
            limiter
                .begin_at(&ip, t0)
                .await
                .map_err(|_| ())
                .unwrap()
                .spend();
        }
        assert_eq!(limiter.tracked_ips().await, SWEEP_MIN);
        // Uma janela depois, o próximo IP novo varre os vencidos.
        let later = t0 + Duration::from_secs(11);
        limiter
            .begin_at("9.9.9.9", later)
            .await
            .map_err(|_| ())
            .unwrap()
            .spend();
        assert_eq!(limiter.tracked_ips().await, 1);
    }

    #[test]
    fn the_message_matches_the_python_one() {
        assert_eq!(
            too_many_text(1),
            "Too many games created from your network; try again in 1 minute"
        );
        assert_eq!(
            too_many_text(61),
            "Too many games created from your network; try again in 2 minutes"
        );
        assert_eq!(
            too_many_text(3600),
            "Too many games created from your network; try again in 60 minutes"
        );
    }

    #[test]
    fn forwarded_for_only_counts_behind_a_trusted_proxy() {
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", "203.0.113.9, 10.0.0.5".parse().unwrap());
        let peer = |ip: &str| Some(SocketAddr::new(ip.parse().unwrap(), 1234));
        let trusted = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // Quem fala com o servidor não é de confiança: o cabeçalho é ignorado.
        assert_eq!(
            client_ip(peer("198.51.100.1"), &headers, &trusted(&["127.0.0.1"])),
            "198.51.100.1"
        );
        // De confiança: o primeiro da direita que não é confiável.
        assert_eq!(
            client_ip(
                peer("127.0.0.1"),
                &headers,
                &trusted(&["127.0.0.1", "10.0.0.5"])
            ),
            "203.0.113.9"
        );
        assert_eq!(
            client_ip(peer("127.0.0.1"), &headers, &trusted(&["127.0.0.1"])),
            "10.0.0.5"
        );
        // `*`: o primeiro da lista.
        assert_eq!(
            client_ip(peer("192.0.2.7"), &headers, &trusted(&["*"])),
            "203.0.113.9"
        );
        // Sem cabeçalho ou sem endereço.
        assert_eq!(
            client_ip(peer("127.0.0.1"), &HeaderMap::new(), &trusted(&["*"])),
            "127.0.0.1"
        );
        assert_eq!(client_ip(None, &headers, &trusted(&["*"])), "unknown");
        // IPv4 dentro de IPv6 vira IPv4.
        assert_eq!(
            client_ip(peer("::ffff:192.0.2.7"), &HeaderMap::new(), &[]),
            "192.0.2.7"
        );
    }
}
