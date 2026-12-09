//! A rede dividida entre as threads de busca do servidor ao vivo (B11b).
//!
//! Os pesos (`Net`) e os esquemas (`Schemas`) são só leitura e carregam **uma vez por processo**.
//! O que cada avaliação gasta de memória (o tradutor com os caches dele, a posição traduzida e o
//! rascunho da rede) é de **quem está avaliando**: uma `NetValue` por thread de busca em atividade,
//! não uma por partida nem por herói. As `NetValue` ficam numa lista que as threads emprestam por
//! avaliação (`PooledNet`): quantas existem é o maior número de threads que avaliaram ao mesmo
//! tempo (no servidor, `GOA2_BOT_SEARCHES × (1 + trabalhadores)` no pior caso), e não cresce com o
//! número de partidas, de bots ou de decisões. Cada uma tem o teto de entrada
//! (`NetValue::with_ceiling`), então o rascunho de cada uma também tem teto.
//!
//! O empréstimo custa um `Mutex` sem disputa por folha (uns 20 ns, contra os ~2 ms da rede).

use super::SearchError;
use super::hybrid::{NetValue, StableValue};
use crate::net::Net;
use crate::tensor::boundary::Boundary;
use crate::tensor::decision::Translator;
use crate::tensor::schema::Schemas;
use goa2::domain::state::{Game, State};
use std::sync::{Arc, Mutex};

/// Quantas `NetValue` paradas a lista guarda. Passou disso, a que volta é solta: o pico de
/// threads simultâneas não deixa memória parada para sempre.
const KEEP: usize = 64;

/// Os pesos e os esquemas de um processo, e as `NetValue` emprestáveis.
pub struct NetPool {
    net: Arc<Net>,
    schemas: Schemas,
    ceiling: Option<(usize, usize)>,
    free: Mutex<Vec<NetValue>>,
    /// Quantas `NetValue` já foram feitas (a conta do pico de threads).
    made: std::sync::atomic::AtomicUsize,
}

impl NetPool {
    /// Confere que os esquemas são os que a rede foi treinada com (uma `NetValue` de prova).
    /// `ceiling`: o teto de entrada de cada avaliação (registros e ligações), ou `None` para o da
    /// própria rede.
    pub fn new(
        net: Arc<Net>,
        schemas: Schemas,
        ceiling: Option<(usize, usize)>,
    ) -> Result<NetPool, SearchError> {
        let pool = NetPool {
            net,
            schemas,
            ceiling,
            free: Mutex::new(Vec::new()),
            made: std::sync::atomic::AtomicUsize::new(0),
        };
        let first = pool.make()?;
        pool.give(first);
        Ok(pool)
    }

    fn make(&self) -> Result<NetValue, SearchError> {
        let translator = Translator::new(&self.schemas)
            .map_err(|e| SearchError::Value(format!("the tensor schemas do not build: {e}")))?;
        let mut value = NetValue::new(Arc::clone(&self.net), translator)?;
        if let Some((records, edges)) = self.ceiling {
            value = value.with_ceiling(records, edges);
        }
        self.made.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(value)
    }

    fn take(&self) -> Result<NetValue, SearchError> {
        let reused = self.free.lock().map_or(None, |mut free| free.pop());
        match reused {
            Some(value) => Ok(value),
            None => self.make(),
        }
    }

    fn give(&self, value: NetValue) {
        if let Ok(mut free) = self.free.lock()
            && free.len() < KEEP
        {
            free.push(value);
        }
    }

    /// A rede (os pesos).
    pub fn net(&self) -> &Arc<Net> {
        &self.net
    }

    /// Quantas `NetValue` o pool já fez: o maior número de avaliações ao mesmo tempo.
    pub fn made(&self) -> usize {
        self.made.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Os bytes de rascunho da rede que as `NetValue` paradas seguram agora.
    pub fn idle_scratch_bytes(&self) -> usize {
        self.free
            .lock()
            .map_or(0, |free| free.iter().map(NetValue::scratch_bytes).sum())
    }
}

/// A folha que empresta uma `NetValue` do pool a cada avaliação.
#[derive(Clone)]
pub struct PooledNet {
    pool: Arc<NetPool>,
}

impl PooledNet {
    pub fn new(pool: Arc<NetPool>) -> PooledNet {
        PooledNet { pool }
    }
}

impl StableValue for PooledNet {
    fn value(
        &mut self,
        game: &Game,
        st: &State,
        boundary: &Boundary,
        viewer: u8,
    ) -> Result<f64, SearchError> {
        // Devolve a `NetValue` mesmo se a conta entrar em pânico: o `Drop` da guarda a põe de volta.
        struct Lease<'a> {
            pool: &'a NetPool,
            value: Option<NetValue>,
        }
        impl Drop for Lease<'_> {
            fn drop(&mut self) {
                if let Some(value) = self.value.take() {
                    self.pool.give(value);
                }
            }
        }
        let mut lease = Lease {
            pool: &self.pool,
            value: Some(self.pool.take()?),
        };
        match lease.value.as_mut() {
            Some(value) => value.value(game, st, boundary, viewer),
            None => Err(SearchError::Internal("a net lease without a net")),
        }
    }
}
