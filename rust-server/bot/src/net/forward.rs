//! A conta da rede: o rascunho, o núcleo de multiplicação e as duas cabeças.

use super::{
    Encoder, KindShape, MAX_CANDIDATES, MAX_EDGES, MAX_RECORDS, Net, NetError, Position, Table,
    input_err,
};

/// Uma ligação que vale (extremos dentro da posição), com o índice dela na tabela do tipo.
#[derive(Copy, Clone)]
struct EdgeRef {
    source_kind: u8,
    target_kind: u8,
    source: u32,
    target: u32,
    row: u32,
}

/// Os buffers de uma avaliação, reaproveitados entre as chamadas: depois da primeira posição de
/// um tamanho, avaliar outra do mesmo tamanho não aloca. Cada thread tem o seu.
#[derive(Default)]
pub struct Scratch {
    /// Por tipo de peça: o vetor de cada peça (`linhas × largura`) agora e na rodada seguinte.
    emb: Vec<Vec<f32>>,
    next: Vec<Vec<f32>>,
    /// Por tipo de peça, dentro de um tipo de ligação: a parte da origem e a do destino da
    /// primeira camada da mensagem, a soma das saídas dela por destino e quantas somaram.
    src_part: Vec<Vec<f32>>,
    dst_part: Vec<Vec<f32>>,
    acc: Vec<Vec<f32>>,
    rel_counts: Vec<Vec<u32>>,
    /// Por tipo de peça: o que as mensagens somaram por destino na rodada e quantas foram.
    totals: Vec<Vec<f32>>,
    counts: Vec<Vec<u32>>,
    /// Por tipo de ligação: as ligações que valem, o vetor de cada uma e a parte da ligação.
    valid: Vec<Vec<EdgeRef>>,
    edge_emb: Vec<Vec<f32>>,
    edge_part: Vec<Vec<f32>>,
    agg: Vec<f32>,
    hidden: Vec<f32>,
    /// O resumo da posição e o que as cabeças usam.
    pooled: Vec<f32>,
    context: Vec<f32>,
    state_hidden: Vec<f32>,
    state: Vec<f32>,
    head_a: Vec<f32>,
    head_b: Vec<f32>,
    cand_emb: Vec<f32>,
}

impl Scratch {
    pub fn new() -> Self {
        Self::default()
    }

    /// Quantos bytes o rascunho tem reservados agora.
    pub fn bytes(&self) -> usize {
        let nested = |v: &[Vec<f32>]| v.iter().map(|x| x.capacity() * 4).sum::<usize>();
        nested(&self.emb)
            + nested(&self.next)
            + nested(&self.src_part)
            + nested(&self.dst_part)
            + nested(&self.acc)
            + nested(&self.totals)
            + nested(&self.edge_emb)
            + nested(&self.edge_part)
            + self
                .rel_counts
                .iter()
                .chain(&self.counts)
                .map(|x| x.capacity() * 4)
                .sum::<usize>()
            + self
                .valid
                .iter()
                .map(|x| x.capacity() * size_of::<EdgeRef>())
                .sum::<usize>()
            + 4 * (self.agg.capacity()
                + self.hidden.capacity()
                + self.pooled.capacity()
                + self.context.capacity()
                + self.state_hidden.capacity()
                + self.state.capacity()
                + self.head_a.capacity()
                + self.head_b.capacity()
                + self.cand_emb.capacity())
    }

    fn prepare(&mut self, kinds: usize, relationships: usize) {
        for v in [
            &mut self.emb,
            &mut self.next,
            &mut self.src_part,
            &mut self.dst_part,
            &mut self.acc,
            &mut self.totals,
            &mut self.edge_emb,
            &mut self.edge_part,
        ] {
            v.resize_with(kinds.max(relationships), Vec::new);
        }
        self.rel_counts.resize_with(kinds, Vec::new);
        self.counts.resize_with(kinds, Vec::new);
        self.valid.resize_with(relationships, Vec::new);
    }
}

/// Como começa o resultado de uma multiplicação.
enum Init<'a> {
    Zero,
    Bias(&'a [f32]),
    /// Soma ao que já está.
    Keep,
}

#[inline(always)]
fn axpy(out: &mut [f32], a: f32, w: &[f32]) {
    for (o, &w) in out.iter_mut().zip(w) {
        *o += a * w;
    }
}

#[inline(always)]
fn add(out: &mut [f32], w: &[f32]) {
    for (o, &w) in out.iter_mut().zip(w) {
        *o += w;
    }
}

#[inline(always)]
fn relu(x: &mut [f32]) {
    for v in x {
        *v = v.max(0.0);
    }
}

/// `out[r] = init + x[r] · W` para cada linha, com `W` guardada `k × n` (transposta). Entrada
/// zero não custa nada (depois de um ReLU, metade das entradas é zero).
fn gemm(out: &mut [f32], x: &[f32], rows: usize, k: usize, wt: &[f32], n: usize, init: Init<'_>) {
    if n == 0 {
        return;
    }
    for (o, xr) in out
        .chunks_exact_mut(n)
        .zip(x.chunks_exact(k.max(1)))
        .take(rows)
    {
        match init {
            Init::Zero => o.fill(0.0),
            Init::Bias(b) => o.copy_from_slice(b),
            Init::Keep => {}
        }
        for (&xi, w) in xr.iter().zip(wt.chunks_exact(n)) {
            if xi != 0.0 {
                axpy(o, xi, w);
            }
        }
    }
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

impl Encoder {
    /// Sem colunas, todas as linhas saem iguais.
    fn is_constant(&self) -> bool {
        self.shape.numeric == 0 && self.cat.is_empty()
    }

    /// `rows` linhas: a linha `r` lê as primeiras colunas de `numeric[r * nstride..]` (e de
    /// `valid`) e de `categorical[r * cstride..]`; o resultado vai para `out` (`rows × largura`).
    #[allow(clippy::too_many_arguments)]
    fn encode(
        &self,
        rows: usize,
        numeric: &[f32],
        valid: &[bool],
        nstride: usize,
        categorical: &[u32],
        cstride: usize,
        hidden: &mut Vec<f32>,
        out: &mut [f32],
    ) {
        let h = self.width;
        hidden.resize(rows * h, 0.0);
        for (r, o) in hidden.chunks_exact_mut(h).enumerate() {
            o.copy_from_slice(&self.base);
            for j in 0..self.shape.numeric {
                let i = r * nstride + j;
                if numeric[i] != 0.0 {
                    axpy(o, numeric[i], &self.w_num[j * h..(j + 1) * h]);
                }
                if valid[i] {
                    add(o, &self.w_valid[j * h..(j + 1) * h]);
                }
            }
            for (f, table) in self.cat.iter().enumerate() {
                let v = categorical[r * cstride + f] as usize;
                add(o, &table[v * h..(v + 1) * h]);
            }
            relu(o);
        }
        gemm(
            out,
            hidden,
            rows,
            h,
            &self.second.wt,
            h,
            Init::Bias(&self.second.bias),
        );
    }
}

fn check_table(t: &Table, shape: &KindShape, name: &str, max: usize) -> Result<(), NetError> {
    let (nw, nc) = (shape.numeric, shape.vocab.len());
    if t.rows > max {
        return input_err(format!("{name}: {} registros, o teto é {max}", t.rows));
    }
    if t.numeric.len() != t.rows * nw || t.valid.len() != t.rows * nw {
        return input_err(format!(
            "{name}: numérico com tamanho diferente de {} × {nw}",
            t.rows
        ));
    }
    if t.categorical.len() != t.rows * nc {
        return input_err(format!(
            "{name}: categórico com tamanho diferente de {} × {nc}",
            t.rows
        ));
    }
    if t.numeric.iter().any(|x| !x.is_finite()) {
        return input_err(format!("{name}: valor numérico não finito"));
    }
    for row in t.categorical.chunks_exact(nc.max(1)) {
        for (&v, &vocab) in row.iter().zip(&shape.vocab) {
            if v as usize >= vocab {
                return input_err(format!(
                    "{name}: índice categórico {v} fora do vocabulário ({vocab})"
                ));
            }
        }
    }
    Ok(())
}

impl Net {
    /// Confere que a posição tem a forma que a rede pede (larguras, vocabulário, tetos) antes de
    /// a conta indexar qualquer coisa.
    pub fn check(&self, pos: &Position, policy: bool) -> Result<(), NetError> {
        if pos.tokens.len() != self.tokens.len() || pos.edges.len() != self.edges.len() {
            return input_err("número de tipos de peça ou de ligação diferente do da rede");
        }
        for (t, enc) in pos.tokens.iter().zip(&self.tokens) {
            check_table(t, &enc.shape, &enc.shape.name, MAX_RECORDS)?;
        }
        for (e, enc) in pos.edges.iter().zip(&self.edges) {
            check_table(&e.table, &enc.shape, &enc.shape.name, MAX_EDGES)?;
            let n = e.table.rows;
            if [
                e.source.len(),
                e.target.len(),
                e.source_kind.len(),
                e.target_kind.len(),
            ]
            .iter()
            .any(|&l| l != n)
            {
                return input_err(format!(
                    "{}: extremos com tamanho diferente de {n}",
                    enc.shape.name
                ));
            }
        }
        let ctx = if policy {
            &self.decision
        } else {
            &self.value_context
        };
        if pos.context.rows != 1 {
            return input_err("o contexto tem de ter uma linha");
        }
        check_table(&pos.context, &ctx.shape, &ctx.shape.name, 1)?;
        if policy {
            let c = &pos.candidates;
            let (cnw, cnc) = (self.candidate_numeric, self.candidate_categorical);
            let n = c.table.rows;
            if n > MAX_CANDIDATES || c.kind.len() != n || c.target.len() != n {
                return input_err("candidatos: tamanhos diferentes ou acima do teto");
            }
            if c.table.numeric.len() != n * cnw
                || c.table.valid.len() != n * cnw
                || c.table.categorical.len() != n * cnc
            {
                return input_err("candidatos: tabela com a largura errada");
            }
            if c.table.numeric.iter().any(|x| !x.is_finite()) {
                return input_err("candidatos: valor numérico não finito");
            }
            for i in 0..n {
                let Some(enc) = self.candidates.get(c.kind[i] as usize) else {
                    return input_err(format!("candidato {i}: tipo {} desconhecido", c.kind[i]));
                };
                for (f, &vocab) in enc.shape.vocab.iter().enumerate() {
                    let v = c.table.categorical[i * cnc + f];
                    if v as usize >= vocab {
                        return input_err(format!(
                            "candidato {i}: índice categórico {v} fora do vocabulário"
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    /// A nota de valor da posição: `tanh` da cabeça de valor, em [-1, 1] (o `forward_stable_value`).
    /// `pos.context` é o contexto do valor.
    pub fn value(&self, pos: &Position, sc: &mut Scratch) -> Result<f32, NetError> {
        self.check(pos, false)?;
        self.graph(pos, sc);
        self.state(pos, sc, &self.value_context);
        let sw = self.state_width;
        sc.head_a.resize(sw, 0.0);
        gemm(
            &mut sc.head_a,
            &sc.state,
            1,
            sw,
            &self.val1.wt,
            sw,
            Init::Bias(&self.val1.bias),
        );
        relu(&mut sc.head_a);
        Ok((dot(&self.val_out, &sc.head_a) + self.val_out_bias).tanh())
    }

    /// Uma nota (logit) por candidato, na ordem deles (o `forward_policy`). `pos.context` é o
    /// contexto da decisão. `logits` é esvaziado e preenchido.
    pub fn policy(
        &self,
        pos: &Position,
        sc: &mut Scratch,
        logits: &mut Vec<f32>,
    ) -> Result<(), NetError> {
        self.check(pos, true)?;
        logits.clear();
        let c = &pos.candidates;
        if c.table.rows == 0 {
            return Ok(());
        }
        self.graph(pos, sc);
        self.state(pos, sc, &self.decision);
        let (tw, sw, cw) = (self.token_width, self.state_width, self.candidate_width);
        let (cnw, cnc) = (self.candidate_numeric, self.candidate_categorical);
        // A parte da cabeça que só depende do estado, uma vez para todos os candidatos.
        sc.head_b.resize(cw, 0.0);
        gemm(
            &mut sc.head_b,
            &sc.state,
            1,
            sw,
            &self.pol_state,
            cw,
            Init::Bias(&self.pol_bias),
        );
        sc.cand_emb.resize(cw, 0.0);
        for i in 0..c.table.rows {
            let enc = &self.candidates[c.kind[i] as usize];
            enc.encode(
                1,
                &c.table.numeric[i * cnw..(i + 1) * cnw],
                &c.table.valid[i * cnw..(i + 1) * cnw],
                cnw,
                &c.table.categorical[i * cnc..(i + 1) * cnc],
                cnc,
                &mut sc.hidden,
                &mut sc.cand_emb,
            );
            sc.head_a.clear();
            sc.head_a.extend_from_slice(&sc.head_b);
            gemm(
                &mut sc.head_a,
                &sc.cand_emb,
                1,
                cw,
                &self.pol_cand,
                cw,
                Init::Keep,
            );
            // O alvo: a peça a que o candidato se refere, se ela existe na posição.
            if let Some((k, idx)) = c.target[i] {
                let (k, idx) = (k as usize, idx as usize);
                if k < self.tokens.len() && idx < pos.tokens[k].rows {
                    let target = &sc.emb[k][idx * tw..(idx + 1) * tw];
                    gemm(
                        &mut sc.head_a,
                        target,
                        1,
                        tw,
                        &self.pol_target,
                        cw,
                        Init::Keep,
                    );
                    add(&mut sc.head_a, &self.pol_valid);
                }
            }
            relu(&mut sc.head_a);
            logits.push(dot(&self.pol_out, &sc.head_a) + self.pol_out_bias);
        }
        Ok(())
    }

    /// Os vetores de cada peça depois das rodadas de mensagens (`_encode_graph`), em `sc.emb`.
    fn graph(&self, pos: &Position, sc: &mut Scratch) {
        let (tw, nk, nr) = (self.token_width, self.tokens.len(), self.edges.len());
        sc.prepare(nk, nr);
        let Scratch {
            emb,
            next,
            src_part,
            dst_part,
            acc,
            rel_counts,
            totals,
            counts,
            valid,
            edge_emb,
            edge_part,
            agg,
            hidden,
            ..
        } = sc;

        for (k, enc) in self.tokens.iter().enumerate() {
            let t = &pos.tokens[k];
            emb[k].resize(t.rows * tw, 0.0);
            let nc = enc.shape.vocab.len();
            enc.encode(
                t.rows,
                &t.numeric,
                &t.valid,
                enc.shape.numeric,
                &t.categorical,
                nc,
                hidden,
                &mut emb[k],
            );
        }

        // As ligações que valem: o que o Python faz com `safe_gather` (extremo fora da posição não conta).
        for (r, e) in pos.edges.iter().enumerate() {
            let list = &mut valid[r];
            list.clear();
            for i in 0..e.source.len() {
                let (s, t) = (e.source_kind[i] as usize, e.target_kind[i] as usize);
                if s < nk
                    && t < nk
                    && (e.source[i] as usize) < pos.tokens[s].rows
                    && (e.target[i] as usize) < pos.tokens[t].rows
                {
                    list.push(EdgeRef {
                        source_kind: e.source_kind[i],
                        target_kind: e.target_kind[i],
                        source: e.source[i],
                        target: e.target[i],
                        row: i as u32,
                    });
                }
            }
            if list.is_empty() {
                continue;
            }
            // O vetor da ligação (o mesmo em todas as rodadas): uma linha se o tipo não tem colunas.
            let enc = &self.edges[r];
            let rows = if enc.is_constant() { 1 } else { e.table.rows };
            edge_emb[r].resize(rows * tw, 0.0);
            let nc = enc.shape.vocab.len();
            enc.encode(
                rows,
                &e.table.numeric,
                &e.table.valid,
                enc.shape.numeric,
                &e.table.categorical,
                nc,
                hidden,
                &mut edge_emb[r],
            );
        }

        for layer in &self.layers {
            for k in 0..nk {
                let n = pos.tokens[k].rows;
                totals[k].clear();
                totals[k].resize(n * tw, 0.0);
                counts[k].clear();
                counts[k].resize(n, 0);
            }
            for (r, msg) in layer.messages.iter().enumerate() {
                let list = &valid[r];
                if list.is_empty() {
                    continue;
                }
                let (mut from, mut to) = (0u64, 0u64);
                for e in list {
                    from |= 1 << e.source_kind;
                    to |= 1 << e.target_kind;
                }
                for k in 0..nk {
                    let n = pos.tokens[k].rows;
                    if (from >> k) & 1 == 1 {
                        src_part[k].resize(n * tw, 0.0);
                        gemm(&mut src_part[k], &emb[k], n, tw, &msg.w_src, tw, Init::Zero);
                    }
                    if (to >> k) & 1 == 1 {
                        dst_part[k].resize(n * tw, 0.0);
                        gemm(&mut dst_part[k], &emb[k], n, tw, &msg.w_dst, tw, Init::Zero);
                        acc[k].clear();
                        acc[k].resize(n * tw, 0.0);
                        rel_counts[k].clear();
                        rel_counts[k].resize(n, 0);
                    }
                }
                let constant = self.edges[r].is_constant();
                let rows = edge_emb[r].len() / tw;
                edge_part[r].resize(rows * tw, 0.0);
                gemm(
                    &mut edge_part[r],
                    &edge_emb[r],
                    rows,
                    tw,
                    &msg.w_edge,
                    tw,
                    Init::Bias(&msg.b1),
                );
                for e in list {
                    let (s, t) = (e.source_kind as usize, e.target_kind as usize);
                    let (src, tgt) = (e.source as usize, e.target as usize);
                    let a = &src_part[s][src * tw..(src + 1) * tw];
                    let b = &dst_part[t][tgt * tw..(tgt + 1) * tw];
                    let at = if constant { 0 } else { e.row as usize * tw };
                    let c = &edge_part[r][at..at + tw];
                    for (((o, &a), &b), &c) in acc[t][tgt * tw..(tgt + 1) * tw]
                        .iter_mut()
                        .zip(a)
                        .zip(b)
                        .zip(c)
                    {
                        *o += (a + b + c).max(0.0);
                    }
                    rel_counts[t][tgt] += 1;
                }
                // A segunda camada da mensagem, uma vez por destino: soma das saídas de cada
                // ligação = `W2 · soma(primeira camada) + contagem × viés`.
                for k in 0..nk {
                    if (to >> k) & 1 == 0 {
                        continue;
                    }
                    let n = pos.tokens[k].rows;
                    gemm(
                        &mut totals[k],
                        &acc[k],
                        n,
                        tw,
                        &msg.second.wt,
                        tw,
                        Init::Keep,
                    );
                    for (node, &c) in rel_counts[k].iter().enumerate() {
                        if c > 0 {
                            let row = &mut totals[k][node * tw..(node + 1) * tw];
                            for (o, &b) in row.iter_mut().zip(&msg.second.bias) {
                                *o += c as f32 * b;
                            }
                            counts[k][node] += c;
                        }
                    }
                }
            }
            for (k, upd) in layer.updates.iter().enumerate() {
                let n = pos.tokens[k].rows;
                if n == 0 {
                    continue;
                }
                next[k].resize(n * tw, 0.0);
                gemm(
                    &mut next[k],
                    &emb[k],
                    n,
                    tw,
                    &upd.w_val,
                    tw,
                    Init::Bias(&upd.bias),
                );
                agg.clear();
                agg.resize(n * tw, 0.0);
                for (node, &c) in counts[k].iter().enumerate() {
                    if c > 0 {
                        let div = c as f32;
                        for (o, &t) in agg[node * tw..(node + 1) * tw]
                            .iter_mut()
                            .zip(&totals[k][node * tw..(node + 1) * tw])
                        {
                            *o = t / div;
                        }
                    }
                }
                gemm(&mut next[k], agg, n, tw, &upd.w_agg, tw, Init::Keep);
                for (o, &e) in next[k].iter_mut().zip(&emb[k]) {
                    *o = e + o.max(0.0);
                }
            }
            std::mem::swap(emb, next);
        }
    }

    /// O vetor de estado (`_encode_state`): a média de cada tipo de peça mais o contexto, duas
    /// camadas com ReLU. Fica em `sc.state`.
    fn state(&self, pos: &Position, sc: &mut Scratch, context: &Encoder) {
        let (tw, sw, nk) = (self.token_width, self.state_width, self.tokens.len());
        sc.pooled.clear();
        for k in 0..nk {
            let n = pos.tokens[k].rows;
            let start = sc.pooled.len();
            sc.pooled.resize(start + tw, 0.0);
            if n > 0 {
                for row in sc.emb[k].chunks_exact(tw) {
                    add(&mut sc.pooled[start..], row);
                }
                let div = n as f32;
                sc.pooled[start..].iter_mut().for_each(|x| *x /= div);
            }
        }
        sc.context.resize(tw, 0.0);
        let c = &pos.context;
        context.encode(
            1,
            &c.numeric,
            &c.valid,
            context.shape.numeric,
            &c.categorical,
            context.shape.vocab.len(),
            &mut sc.hidden,
            &mut sc.context,
        );
        sc.pooled.extend_from_slice(&sc.context);
        sc.state_hidden.resize(sw, 0.0);
        gemm(
            &mut sc.state_hidden,
            &sc.pooled,
            1,
            (nk + 1) * tw,
            &self.state1.wt,
            sw,
            Init::Bias(&self.state1.bias),
        );
        relu(&mut sc.state_hidden);
        sc.state.resize(sw, 0.0);
        gemm(
            &mut sc.state,
            &sc.state_hidden,
            1,
            sw,
            &self.state2.wt,
            sw,
            Init::Bias(&self.state2.bias),
        );
        relu(&mut sc.state);
    }
}
