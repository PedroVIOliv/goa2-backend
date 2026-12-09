//! Uma posição traduzida como a linha do `.npz` (`native_npz.batch_arrays`): as mesmas chaves, na
//! mesma ordem, com os mesmos tipos e formas de uma linha cortada por `record::split_rows`. É o que
//! o teste de conferência compara com o que o Python gravou, tensor por tensor; a rede não passa
//! por aqui (lê `Translated::position`).

use super::decision::{Head, Translator};
use super::translate::{RefTable, Translated};
use crate::net::{Edges, Table};
use crate::npz::{Array, Data, NpzError};
use crate::record::Row;

/// As larguras (numérica, categórica, de referências) de um tipo.
type Widths = (usize, usize, usize);

fn i64s(v: &[u32]) -> Vec<i64> {
    v.iter().map(|&x| i64::from(x)).collect()
}

fn push_table(
    row: &mut Row,
    prefix: &str,
    t: &Table,
    refs: &RefTable,
    (wn, wc, wr): Widths,
) -> Result<(), NpzError> {
    let n = t.rows;
    let mut put = |name: &str, shape: Vec<usize>, data: Data| -> Result<(), NpzError> {
        row.push((format!("{prefix}/{name}"), Array::new(shape, data)?));
        Ok(())
    };
    put("numeric", vec![1, n, wn], Data::F32(t.numeric.clone()))?;
    put("numeric_valid", vec![1, n, wn], Data::Bool(t.valid.clone()))?;
    put(
        "categorical",
        vec![1, n, wc],
        Data::I64(t.categorical.iter().map(|&x| i64::from(x)).collect()),
    )?;
    put("references", vec![1, n, wr], Data::I64(refs.index.clone()))?;
    put(
        "reference_valid",
        vec![1, n, wr],
        Data::Bool(refs.index.iter().map(|&i| i >= 0).collect()),
    )?;
    put(
        "reference_kind_indices",
        vec![1, n, wr],
        Data::I64(refs.kind.clone()),
    )?;
    put("mask", vec![1, n], Data::Bool(vec![true; n]))
}

fn push_edges(
    row: &mut Row,
    prefix: &str,
    e: &Edges,
    refs: &RefTable,
    w: Widths,
) -> Result<(), NpzError> {
    push_table(row, prefix, &e.table, refs, w)?;
    let n = e.table.rows;
    let mut put = |name: &str, data: Vec<i64>| -> Result<(), NpzError> {
        row.push((
            format!("{prefix}/{name}"),
            Array::new(vec![1, n], Data::I64(data))?,
        ));
        Ok(())
    };
    put("source_indices", i64s(&e.source))?;
    put("target_indices", i64s(&e.target))?;
    put(
        "source_kind_indices",
        e.source_kind.iter().map(|&k| i64::from(k)).collect(),
    )?;
    put(
        "target_kind_indices",
        e.target_kind.iter().map(|&k| i64::from(k)).collect(),
    )
}

impl Translator {
    /// A linha do `.npz` de uma posição da cabeça `head`, sem o alvo (`policy_targets`) nem o `red`.
    pub fn to_row(&self, head: Head, x: &Translated) -> Result<Row, NpzError> {
        let g = &self.graphs[head as usize];
        let mut row = Row::new();
        for (k, plan) in g.tokens.plans.iter().enumerate() {
            let w = (
                plan.numeric_width,
                plan.categorical_width(),
                plan.reference_width(),
            );
            let prefix = format!("t/{}", plan.kind);
            push_table(
                &mut row,
                &prefix,
                &x.position.tokens[k],
                &x.token_refs[k],
                w,
            )?;
        }
        for (k, plan) in g.edges.plans.iter().enumerate() {
            let w = (
                plan.numeric_width,
                plan.categorical_width(),
                plan.reference_width(),
            );
            let prefix = format!("r/{}", plan.kind);
            push_edges(&mut row, &prefix, &x.position.edges[k], &x.edge_refs[k], w)?;
        }
        let (ctx, prefix) = match head {
            Head::Policy => (&self.decision_ctx.plan, "d"),
            Head::Value => (&self.value_ctx.plan, "v"),
        };
        let w = (
            ctx.numeric_width,
            ctx.categorical_width(),
            ctx.reference_width(),
        );
        push_table(&mut row, prefix, &x.position.context, &x.context_refs, w)?;
        if head == Head::Policy {
            let c = &x.position.candidates;
            let w = self.candidate_widths();
            push_table(&mut row, "c", &c.table, &x.candidate_refs, w)?;
            let n = c.table.rows;
            let mut put = |name: &str, data: Data| -> Result<(), NpzError> {
                row.push((format!("c/{name}"), Array::new(vec![1, n], data)?));
                Ok(())
            };
            put(
                "kind_indices",
                Data::I64(c.kind.iter().map(|&k| i64::from(k)).collect()),
            )?;
            let at = |f: fn((u8, u32)) -> i64| -> Vec<i64> {
                c.target.iter().map(|t| t.map_or(-1, f)).collect()
            };
            put("target_indices", Data::I64(at(|(_, r)| i64::from(r))))?;
            put("target_kind_indices", Data::I64(at(|(k, _)| i64::from(k))))?;
            put(
                "target_valid",
                Data::Bool(c.target.iter().map(Option::is_some).collect()),
            )?;
        }
        Ok(row)
    }
}
