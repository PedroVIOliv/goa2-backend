//! The network's computation: the scratch, the multiplication kernel and the two heads.

use super::{
    Encoder, KindShape, MAX_CANDIDATES, MAX_EDGES, MAX_RECORDS, Net, NetError, Position, Table,
    input_err,
};

/// A valid edge (endpoints inside the position), with its index in the type's table.
#[derive(Copy, Clone)]
struct EdgeRef {
    source_kind: u8,
    target_kind: u8,
    source: u32,
    target: u32,
    row: u32,
}

/// The buffers of one evaluation, reused between calls: after the first position of
/// a size, evaluating another of the same size does not allocate. Each thread has its own.
#[derive(Default)]
pub struct Scratch {
    /// By piece type: each piece's vector (`rows × width`) now and in the next round.
    emb: Vec<Vec<f32>>,
    next: Vec<Vec<f32>>,
    /// By piece type, inside an edge type: the origin part and the destination part of the
    /// message's first layer, the sum of its outputs per destination and how many summed.
    src_part: Vec<Vec<f32>>,
    dst_part: Vec<Vec<f32>>,
    acc: Vec<Vec<f32>>,
    rel_counts: Vec<Vec<u32>>,
    /// Which pieces appear as origin and as destination in the edge type being processed: only those
    /// have the first layer computed.
    src_used: Vec<Vec<bool>>,
    dst_used: Vec<Vec<bool>>,
    /// By piece type: what the messages summed per destination in the round and how many there were.
    totals: Vec<Vec<f32>>,
    counts: Vec<Vec<u32>>,
    /// By edge type: the valid edges, each one's vector and the edge's part.
    valid: Vec<Vec<EdgeRef>>,
    edge_emb: Vec<Vec<f32>>,
    edge_part: Vec<Vec<f32>>,
    agg: Vec<f32>,
    hidden: Vec<f32>,
    /// The position's summary and what the heads use.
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

    /// How many bytes the scratch has reserved now.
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
                .src_used
                .iter()
                .chain(&self.dst_used)
                .map(Vec::capacity)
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
        self.src_used.resize_with(kinds, Vec::new);
        self.dst_used.resize_with(kinds, Vec::new);
        self.valid.resize_with(relationships, Vec::new);
    }
}

/// How the result of a multiplication starts.
enum Init<'a> {
    Zero,
    Bias(&'a [f32]),
    /// Adds to what is already there.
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

/// Output columns per kernel block: 4 registers of 4 floats on SSE2 (and NEON), 2 of 8
/// on AVX.
const NB: usize = 16;

/// The first `NB` values of an output block, at column `j0`.
#[inline(always)]
fn start(init: &Init<'_>, o: &[f32], j0: usize) -> [f32; NB] {
    let mut a = [0.0; NB];
    match init {
        Init::Zero => {}
        Init::Bias(b) => a.copy_from_slice(&b[j0..j0 + NB]),
        Init::Keep => a.copy_from_slice(&o[j0..j0 + NB]),
    }
    a
}

/// The columns left over when `n` is not a multiple of `NB`, of one row.
#[inline(always)]
fn tail(o: &mut [f32], x: &[f32], wt: &[f32], n: usize, from: usize, init: &Init<'_>) {
    match init {
        Init::Zero => o[from..].fill(0.0),
        Init::Bias(b) => o[from..].copy_from_slice(&b[from..]),
        Init::Keep => {}
    }
    for (&xi, w) in x.iter().zip(wt.chunks_exact(n)) {
        if xi != 0.0 {
            axpy(&mut o[from..], xi, &w[from..]);
        }
    }
}

/// Two output rows at a time: for each block of `NB` columns the accumulators stay in
/// registers during the whole `k` loop (without reading and writing the output at each weight), and each
/// matrix row is read once for both. Each output sums in the same order as `axpy`.
#[inline(always)]
fn kernel2(o: [&mut [f32]; 2], x: [&[f32]; 2], wt: &[f32], n: usize, init: &Init<'_>) {
    let [o0, o1] = o;
    let full = n - n % NB;
    for j0 in (0..full).step_by(NB) {
        let mut a0 = start(init, o0, j0);
        let mut a1 = start(init, o1, j0);
        for ((&p, &q), w) in x[0].iter().zip(x[1]).zip(wt.chunks_exact(n)) {
            let w = &w[j0..j0 + NB];
            for ((a, b), &w) in a0.iter_mut().zip(a1.iter_mut()).zip(w) {
                *a += p * w;
                *b += q * w;
            }
        }
        o0[j0..j0 + NB].copy_from_slice(&a0);
        o1[j0..j0 + NB].copy_from_slice(&a1);
    }
    if full < n {
        tail(o0, x[0], wt, n, full, init);
        tail(o1, x[1], wt, n, full, init);
    }
}

/// One output row, like `kernel2`.
#[inline(always)]
fn kernel1(o: &mut [f32], x: &[f32], wt: &[f32], n: usize, init: &Init<'_>) {
    let full = n - n % NB;
    for j0 in (0..full).step_by(NB) {
        let mut a = start(init, o, j0);
        for (&p, w) in x.iter().zip(wt.chunks_exact(n)) {
            for (a, &w) in a.iter_mut().zip(&w[j0..j0 + NB]) {
                *a += p * w;
            }
        }
        o[j0..j0 + NB].copy_from_slice(&a);
    }
    if full < n {
        tail(o, x, wt, n, full, init);
    }
}

/// `out[r] = init + x[r] · W` for each row, with `W` stored `k × n` (transposed).
#[inline(always)]
fn gemm(out: &mut [f32], x: &[f32], rows: usize, k: usize, wt: &[f32], n: usize, init: Init<'_>) {
    if n == 0 {
        return;
    }
    let mut os = out.chunks_exact_mut(n).take(rows);
    let mut xs = x.chunks_exact(k.max(1));
    while let Some(o0) = os.next() {
        match os.next() {
            Some(o1) => match (xs.next(), xs.next()) {
                (Some(x0), Some(x1)) => kernel2([o0, o1], [x0, x1], wt, n, &init),
                _ => return,
            },
            None => {
                if let Some(x0) = xs.next() {
                    kernel1(o0, x0, wt, n, &init);
                }
            }
        }
    }
}

/// Like `gemm` starting at zero, only on the rows where `used` is true (the others stay
/// as they were).
#[inline(always)]
fn gemm_used(out: &mut [f32], x: &[f32], k: usize, wt: &[f32], n: usize, used: &[bool]) {
    if n == 0 {
        return;
    }
    let row = |r: usize| &x[r * k..(r + 1) * k];
    let mut pending: Option<usize> = None;
    for (r, _) in used.iter().enumerate().filter(|(_, u)| **u) {
        match pending.take() {
            None => pending = Some(r),
            Some(p) => {
                let (head, rest) = out.split_at_mut(r * n);
                let o0 = &mut head[p * n..(p + 1) * n];
                kernel2([o0, &mut rest[..n]], [row(p), row(r)], wt, n, &Init::Zero);
            }
        }
    }
    if let Some(p) = pending {
        kernel1(&mut out[p * n..(p + 1) * n], row(p), wt, n, &Init::Zero);
    }
}

#[inline(always)]
fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

impl Encoder {
    /// With no columns, all the rows come out equal.
    fn is_constant(&self) -> bool {
        self.shape.numeric == 0 && self.cat.is_empty()
    }

    /// `rows` rows: row `r` reads the first columns of `numeric[r * nstride..]` (and of
    /// `valid`) and of `categorical[r * cstride..]`; the result goes to `out` (`rows × width`).
    #[allow(clippy::too_many_arguments)]
    #[inline(always)]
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
        return input_err(format!("{name}: {} records, the cap is {max}", t.rows));
    }
    if t.numeric.len() != t.rows * nw || t.valid.len() != t.rows * nw {
        return input_err(format!(
            "{name}: numeric with a size different from {} × {nw}",
            t.rows
        ));
    }
    if t.categorical.len() != t.rows * nc {
        return input_err(format!(
            "{name}: categorical with a size different from {} × {nc}",
            t.rows
        ));
    }
    if t.numeric.iter().any(|x| !x.is_finite()) {
        return input_err(format!("{name}: non-finite numeric value"));
    }
    for row in t.categorical.chunks_exact(nc.max(1)) {
        for (&v, &vocab) in row.iter().zip(&shape.vocab) {
            if v as usize >= vocab {
                return input_err(format!(
                    "{name}: categorical index {v} outside the vocabulary ({vocab})"
                ));
            }
        }
    }
    Ok(())
}

impl Net {
    /// Checks that the position has the shape the network asks for (widths, vocabulary, caps) before
    /// the computation indexes anything.
    pub fn check(&self, pos: &Position, policy: bool) -> Result<(), NetError> {
        if pos.tokens.len() != self.tokens.len() || pos.edges.len() != self.edges.len() {
            return input_err("number of piece or edge types different from the network's");
        }
        let mut records = 0;
        for (t, enc) in pos.tokens.iter().zip(&self.tokens) {
            check_table(t, &enc.shape, &enc.shape.name, MAX_RECORDS)?;
            records += t.rows;
        }
        if records > MAX_RECORDS {
            return input_err(format!("{records} records, the cap is {MAX_RECORDS}"));
        }
        let mut edges = 0;
        for (e, enc) in pos.edges.iter().zip(&self.edges) {
            check_table(&e.table, &enc.shape, &enc.shape.name, MAX_EDGES)?;
            edges += e.table.rows;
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
                    "{}: endpoints with a size different from {n}",
                    enc.shape.name
                ));
            }
        }
        if edges > MAX_EDGES {
            return input_err(format!("{edges} edges, the cap is {MAX_EDGES}"));
        }
        let ctx = if policy {
            &self.decision
        } else {
            &self.value_context
        };
        if pos.context.rows != 1 {
            return input_err("the context must have one row");
        }
        check_table(&pos.context, &ctx.shape, &ctx.shape.name, 1)?;
        if policy {
            let c = &pos.candidates;
            let (cnw, cnc) = (self.candidate_numeric, self.candidate_categorical);
            let n = c.table.rows;
            if n > MAX_CANDIDATES || c.kind.len() != n || c.target.len() != n {
                return input_err("candidates: different sizes or above the cap");
            }
            if c.table.numeric.len() != n * cnw
                || c.table.valid.len() != n * cnw
                || c.table.categorical.len() != n * cnc
            {
                return input_err("candidates: table with the wrong width");
            }
            if c.table.numeric.iter().any(|x| !x.is_finite()) {
                return input_err("candidates: non-finite numeric value");
            }
            for i in 0..n {
                let Some(enc) = self.candidates.get(c.kind[i] as usize) else {
                    return input_err(format!("candidate {i}: unknown type {}", c.kind[i]));
                };
                for (f, &vocab) in enc.shape.vocab.iter().enumerate() {
                    let v = c.table.categorical[i * cnc + f];
                    if v as usize >= vocab {
                        return input_err(format!(
                            "candidate {i}: categorical index {v} outside the vocabulary"
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    /// The position's value score: `tanh` of the value head, in [-1, 1] (the `forward_stable_value`).
    /// `pos.context` is the value's context.
    pub fn value(&self, pos: &Position, sc: &mut Scratch) -> Result<f32, NetError> {
        self.check(pos, false)?;
        #[cfg(target_arch = "x86_64")]
        if !self.portable && std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: the CPU has AVX2 (checked in the line above).
            return Ok(unsafe { self.value_avx2(pos, sc) });
        }
        Ok(self.value_body(pos, sc))
    }

    /// `value_body` compiled with AVX2: the same computation, in 8-float registers.
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    fn value_avx2(&self, pos: &Position, sc: &mut Scratch) -> f32 {
        self.value_body(pos, sc)
    }

    #[inline(always)]
    fn value_body(&self, pos: &Position, sc: &mut Scratch) -> f32 {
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
        (dot(&self.val_out, &sc.head_a) + self.val_out_bias).tanh()
    }

    /// One score (logit) per candidate, in their order (the `forward_policy`). `pos.context` is the
    /// decision's context. `logits` is emptied and filled.
    pub fn policy(
        &self,
        pos: &Position,
        sc: &mut Scratch,
        logits: &mut Vec<f32>,
    ) -> Result<(), NetError> {
        self.check(pos, true)?;
        logits.clear();
        if pos.candidates.table.rows == 0 {
            return Ok(());
        }
        #[cfg(target_arch = "x86_64")]
        if !self.portable && std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: the CPU has AVX2 (checked in the line above).
            unsafe { self.policy_avx2(pos, sc, logits) };
            return Ok(());
        }
        self.policy_body(pos, sc, logits);
        Ok(())
    }

    /// `policy_body` compiled with AVX2: the same computation, in 8-float registers.
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    fn policy_avx2(&self, pos: &Position, sc: &mut Scratch, logits: &mut Vec<f32>) {
        self.policy_body(pos, sc, logits);
    }

    #[inline(always)]
    fn policy_body(&self, pos: &Position, sc: &mut Scratch, logits: &mut Vec<f32>) {
        let c = &pos.candidates;
        self.graph(pos, sc);
        self.state(pos, sc, &self.decision);
        let (tw, sw, cw) = (self.token_width, self.state_width, self.candidate_width);
        let (cnw, cnc) = (self.candidate_numeric, self.candidate_categorical);
        // The part of the head that depends only on the state, once for all the candidates.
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
            // The target: the piece the candidate refers to, if it exists in the position.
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
    }

    /// Each piece's vectors after the rounds of messages (`_encode_graph`), in `sc.emb`.
    #[inline(always)]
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
            src_used,
            dst_used,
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

        // The valid edges: what Python does with `safe_gather` (an endpoint outside the position does not count).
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
            // The edge vector (the same in all the rounds): one row if the type has no columns.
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
                for k in 0..nk {
                    let n = pos.tokens[k].rows;
                    src_used[k].clear();
                    src_used[k].resize(n, false);
                    dst_used[k].clear();
                    dst_used[k].resize(n, false);
                }
                for e in list {
                    from |= 1 << e.source_kind;
                    to |= 1 << e.target_kind;
                    src_used[e.source_kind as usize][e.source as usize] = true;
                    dst_used[e.target_kind as usize][e.target as usize] = true;
                }
                for k in 0..nk {
                    let n = pos.tokens[k].rows;
                    if (from >> k) & 1 == 1 {
                        src_part[k].resize(n * tw, 0.0);
                        gemm_used(&mut src_part[k], &emb[k], tw, &msg.w_src, tw, &src_used[k]);
                    }
                    if (to >> k) & 1 == 1 {
                        dst_part[k].resize(n * tw, 0.0);
                        gemm_used(&mut dst_part[k], &emb[k], tw, &msg.w_dst, tw, &dst_used[k]);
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
                // The message's second layer, once per destination: the sum of each
                // edge's outputs = `W2 · sum(first layer) + count × bias`.
                for k in 0..nk {
                    if (to >> k) & 1 == 0 {
                        continue;
                    }
                    for (node, &c) in rel_counts[k].iter().enumerate() {
                        if c > 0 {
                            let row = &mut totals[k][node * tw..(node + 1) * tw];
                            let sum = &acc[k][node * tw..(node + 1) * tw];
                            for (&xi, w) in sum.iter().zip(msg.second.wt.chunks_exact(tw)) {
                                if xi != 0.0 {
                                    axpy(row, xi, w);
                                }
                            }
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

    /// The state vector (`_encode_state`): the mean of each piece type plus the context, two
    /// layers with ReLU. It stays in `sc.state`.
    #[inline(always)]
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
